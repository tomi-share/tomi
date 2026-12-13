package eu.shaffe.tomi.core

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.onStart
import kotlinx.coroutines.flow.shareIn
import kotlinx.coroutines.plus
import uniffi.tomi_core.ContactThumbnailer
import uniffi.tomi_core.FfiContactExchange
import uniffi.tomi_core.FfiOfferDraft
import uniffi.tomi_core.FfiOfferFile
import uniffi.tomi_core.FfiThumbnail
import uniffi.tomi_core.RustTomiCoreInterface
import uniffi.tomi_core.TomiException
import java.time.Duration
import java.util.concurrent.atomic.AtomicReference

/**
 * [ContactsCore] over the Rust core, through the UniFFI bindings (crates/core/src/ffi/contacts.rs). Like [RealTomiCore], it only turns the
 * blocking calls of the core into suspending ones (on the bridge's dispatcher), its records into the app's model ([ContactsMapping]) and its
 * errors into [ContactException] ([ContactErrors]). It contains no cryptography and no protocol.
 *
 * Threading: the reads and the short writes go through [BlockingBridge.quick]; what creates something at the relay or moves files
 * ([startInvite], [join], [remove], [block], [sendOffer], [sendItem], [accept]) goes through [BlockingBridge.toTheEnd], so that it runs to
 * its end when the caller goes away and its result reaches the cleanup instead of being dropped. The waits of an exchange are the session's
 * ([RealContactExchange]).
 *
 * @param changes one tick per change the core announces (shared with the feed); the flows below re-read what they show.
 * @param notify announces a change to every collector: called after each write, whatever its outcome (an offer that failed may have left a
 * row behind).
 */
internal class RealContacts(
    private val native: RustTomiCoreInterface,
    private val bridge: BlockingBridge,
    changes: Flow<Unit>,
    private val notify: () -> Unit = {},
    private val retryDelaysMs: List<Long> = PairingErrors.DEFAULT_RETRY_DELAYS_MS,
    /** The thumbnail of a received image, from its MIME type and its decrypted bytes (blocking, in memory); null for none. */
    private val makeThumbnail: (mime: String, data: ByteArray) -> DraftThumbnail? = { _, _ -> null },
) : ContactsCore {
    private val availableState = MutableStateFlow(false)
    override val available: StateFlow<Boolean> = availableState.asStateFlow()

    /**
     * Reads whether the relay offers contacts (no network, answers at once). A failed read keeps what was known. Called when the core
     * announces a change and before every list is read, so that a list never shows what the relay no longer offers.
     */
    fun refreshAvailable(): Boolean {
        try {
            availableState.value = native.contactsAvailable()
        } catch (_: Exception) {
            // Kept as it was.
        }
        return availableState.value
    }

    /** A list that is read only while contacts are available; a failed read, whatever its cause, keeps the last list instead of an empty one. */
    private inner class KeptList<T>(private val read: () -> List<T>) {
        @Volatile
        private var last: List<T> = emptyList()

        fun get(): List<T> = try {
            (if (refreshAvailable()) read() else emptyList()).also { last = it }
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            last
        }
    }

    private val contactList = KeptList { native.listContacts().map { it.toDomain() } }
    private val requestList = KeptList { native.listRequests().map { it.toDomain() } }
    private val outgoingList = KeptList { native.listOutgoingOffers(null).map { it.toDomain() } }

    private val sharingScope = bridge.scope + Dispatchers.Unconfined
    private val sharing = SharingStarted.WhileSubscribed(stopTimeoutMillis = 0, replayExpirationMillis = 0)

    override val contacts: Flow<List<Contact>> = changes.onStart { emit(Unit) }.conflate()
        .map { bridge.quick { contactList.get() } }
        .distinctUntilChanged()
        .shareIn(sharingScope, sharing, replay = 1)

    override val requests: Flow<List<ContactRequest>> = changes.onStart { emit(Unit) }.conflate()
        .map { bridge.quick { requestList.get() } }
        .distinctUntilChanged()
        .shareIn(sharingScope, sharing, replay = 1)

    override val outgoingOffers: Flow<List<OutgoingOffer>> = changes.onStart { emit(Unit) }.conflate()
        .map { bridge.quick { outgoingList.get() } }
        .distinctUntilChanged()
        .shareIn(sharingScope, sharing, replay = 1)

    // --- Reads and short writes ------------------------------------------------------------------------------------------------

    override suspend fun presentedName(): String? = try {
        bridge.quick { native.presentedName() }
    } catch (e: TomiException) {
        if (e is TomiException.Crypto && e.code == CODE_PRESENTED_NAME_REQUIRED) null else throw ContactErrors.exception(e)
    }

    override suspend fun setPresentedName(name: String) = quickWrite { native.setPresentedName(name) }

    override suspend fun contact(peer: String): Contact = quick { native.contact(peer).toDomain() }

    override suspend fun recent(limit: Int): List<Contact> = quick { native.recentContacts(limit.coerceAtLeast(0).toUInt()).map { it.toDomain() } }

    override suspend fun rename(peer: String, petname: String): Contact = quickWrite { native.renameContact(peer, petname).toDomain() }

    override suspend fun setFavourite(peer: String, favourite: Boolean): Contact =
        quickWrite { native.setFavourite(peer, favourite).toDomain() }

    override suspend fun refreshAll() = quickWrite { native.refreshContacts() }

    override suspend fun refreshDevices(peer: String): Contact = quickWrite { native.refreshContactDevices(peer).toDomain() }

    override suspend fun withdraw(offerId: String) = quickWrite { native.withdrawOffer(offerId) }

    override suspend fun dismissOffer(offerId: String) = quickWrite { native.dismissOutgoingOffer(offerId) }

    override suspend fun syncInbox(): InboxReport = quickWrite { native.syncInbox().toDomain() }

    override suspend fun refuse(offerId: String) = quickWrite { native.refuseOffer(offerId) }

    override suspend fun dismiss(offerId: String) = quickWrite { native.dismissRequest(offerId) }

    // --- What runs to its end --------------------------------------------------------------------------------------------------

    override suspend fun remove(peer: String) = toTheEnd { native.removeContact(peer) }

    override suspend fun block(peer: String) = toTheEnd { native.blockContact(peer) }

    override suspend fun unblock(peer: String) = quickWrite { native.unblockContact(peer) }

    override suspend fun sendOffer(peer: String, files: List<OfferFile>, keep: Duration?, message: OfferMessage): String = toTheEnd {
        val draft = FfiOfferDraft(
            files = files.map { FfiOfferFile(path = it.path, name = it.name) },
            keepSecs = keep?.seconds?.coerceAtLeast(0L)?.toULong(),
            // An empty field is no field: the core reads an empty title as one, and the recipient would be shown nothing.
            title = message.title?.takeIf { it.isNotEmpty() },
            text = message.text?.takeIf { it.isNotEmpty() },
            markdown = message.markdown && !message.text.isNullOrEmpty(),
            url = message.url?.takeIf { it.isNotEmpty() },
        )
        native.sendOffer(peer, draft)
    }

    override suspend fun sendItem(peer: String, itemId: String): String = toTheEnd { native.sendItemToContact(peer, itemId) }

    override suspend fun accept(offerId: String, keep: Boolean): String =
        toTheEnd { native.acceptOfferWithThumbnails(offerId, keep, thumbnailer) }

    /**
     * The thumbnails of the images of an accepted offer, made by [makeThumbnail] from the decrypted bytes the core hands over, in memory: nothing
     * is written to disk here. Called on the thread of the acceptance. A failure of the maker is no thumbnail, never a failed acceptance.
     */
    private val thumbnailer = object : ContactThumbnailer {
        override fun thumbnail(mime: String, data: ByteArray): FfiThumbnail? = try {
            makeThumbnail(mime, data)?.let { FfiThumbnail(mime = it.mime, data = it.bytes) }
        } catch (_: Throwable) {
            null
        }
    }

    // --- Exchanges -------------------------------------------------------------------------------------------------------------

    override suspend fun startInvite(mode: VerificationLevel): ContactExchangeSession =
        openExchange(invalidInput = ContactFailure.Unexpected) { native.startContactInvite(mode.toFfi()) }

    /** The claim is one short request. It is not interrupted: an exchange that came back after a cancellation would leak otherwise. */
    override suspend fun join(codeOrLink: SensitiveText, mode: VerificationLevel): ContactExchangeSession =
        // After the checks of the core, the InvalidInput of a join is an unreadable code or link (nothing consumed).
        openExchange(invalidInput = ContactFailure.InvalidCode) { native.joinContact(codeOrLink.reveal(), mode.toFfi()) }

    /**
     * Opens an exchange at the relay and wraps it. The call runs to its end whatever the caller does; an exchange that the caller will
     * never see (cancelled meanwhile, in the call or right after it) is closed at the relay, because the channel is open there and the
     * device would refuse another exchange (`exchange_busy`) until it is. The exchange is kept outside the call: a cancelled caller may be
     * given a CancellationException instead of the result.
     */
    private suspend fun openExchange(invalidInput: ContactFailure, create: () -> FfiContactExchange): ContactExchangeSession {
        val made = AtomicReference<RealContactExchange?>()
        try {
            bridge.toTheEnd { made.set(wrap(create())) }
            currentCoroutineContext().ensureActive()
        } catch (e: TomiException) {
            throw ContactErrors.exception(e, invalidInput)
        } catch (e: CancellationException) {
            made.get()?.let { session -> bridge.inBackground { session.abort() } }
            throw e
        }
        return checkNotNull(made.get())
    }

    /**
     * The adapter of an exchange the core just opened. If it cannot be built (the handle refuses its first reads) nobody will ever hold it:
     * it is closed here, at the relay too, and the failure goes on.
     */
    private fun wrap(raw: FfiContactExchange): RealContactExchange = try {
        RealContactExchange(raw, bridge, retryDelaysMs)
    } catch (e: Throwable) {
        runCatching { raw.cancel() }
        runCatching { raw.close() }
        throw e
    }

    // --- Calls -----------------------------------------------------------------------------------------------------------------

    private suspend fun <T> quick(block: () -> T): T = try {
        bridge.quick(block)
    } catch (e: TomiException) {
        throw ContactErrors.exception(e)
    }

    /** A write: the collectors are told afterwards, also when it failed (a failed upload leaves its offer behind). */
    private suspend fun <T> quickWrite(block: () -> T): T = try {
        bridge.quick(block)
    } catch (e: TomiException) {
        throw ContactErrors.exception(e)
    } finally {
        notify()
    }

    private suspend fun <T> toTheEnd(block: () -> T): T = try {
        bridge.toTheEnd(block)
    } catch (e: TomiException) {
        throw ContactErrors.exception(e)
    } finally {
        notify()
    }

    private companion object {
        const val CODE_PRESENTED_NAME_REQUIRED = "presented_name_required"
    }
}
