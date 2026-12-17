package eu.shaffe.tomi.ui.feed

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import androidx.annotation.StringRes
import eu.shaffe.tomi.AppContainer
import eu.shaffe.tomi.core.Contact
import eu.shaffe.tomi.core.ContactFailure
import eu.shaffe.tomi.core.RelayRevocation
import eu.shaffe.tomi.core.TomiItem
import eu.shaffe.tomi.core.ReadPolicy
import eu.shaffe.tomi.core.attachmentUriOrNull
import eu.shaffe.tomi.core.safeCore
import eu.shaffe.tomi.core.safeCoreOrNull
import eu.shaffe.tomi.core.shouldMarkReadWhenOpened
import eu.shaffe.tomi.core.Attachment
import eu.shaffe.tomi.core.AttachmentRemoval
import eu.shaffe.tomi.core.findBySlot
import eu.shaffe.tomi.core.slotOf
import eu.shaffe.tomi.security.AuthOutcome
import eu.shaffe.tomi.share.FileDownloadResult
import eu.shaffe.tomi.share.FileDownloads
import eu.shaffe.tomi.share.FileShareOutcome
import eu.shaffe.tomi.share.FileSharing
import eu.shaffe.tomi.share.ImageActionResult
import eu.shaffe.tomi.share.ImageActions
import eu.shaffe.tomi.share.ItemSharing
import eu.shaffe.tomi.share.ShareOutcome
import eu.shaffe.tomi.share.SharePayload
import eu.shaffe.tomi.share.SharedFile
import eu.shaffe.tomi.ui.contacts.ContactMessages
import eu.shaffe.tomi.ui.render.RenderMode
import eu.shaffe.tomi.ui.render.RenderModes
import eu.shaffe.tomi.ui.send.selectable
import eu.shaffe.tomi.ui.viewer.ViewerActions
import kotlinx.coroutines.CancellationException
import eu.shaffe.tomi.send.SendCoordinator
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

data class FeedUiState(
    /** Items matching the filter and the search, newest first. */
    val items: List<TomiItem> = emptyList(),
    /** The same items split into the "Pinned" section and the rest. */
    val sections: FeedSections = FeedSections(emptyList(), emptyList()),
    val allItems: List<TomiItem> = emptyList(),
    val filter: FeedFilter = FeedFilter.All,
    val query: String = "",
    val revealedIds: Set<String> = emptySet(),
    val localDeviceId: String = "",
    val isOnline: Boolean = true,
    val preferredRenderMode: RenderMode? = null,
    /** Line wrap of the code file screen (persisted preference). */
    val codeWrapEnabled: Boolean = false,
    val loaded: Boolean = false,
)

sealed interface FeedEvent {
    data object Copied : FeedEvent
    data object CopiedSecret : FeedEvent
    data object BiometricUnavailable : FeedEvent
    data object DeletedLocal : FeedEvent
    data object DeletedEverywhere : FeedEvent
    data object PinFailed : FeedEvent

    /** [action] was done on [itemId] by the swipe to the right. The banner says so and offers "Undo" ([FeedViewModel.undoPin]). */
    data class PinDone(val action: PinAction, val itemId: String) : FeedEvent

    /**
     * "Send to a contact" was tapped: nothing has left yet. The banner says so and offers "Undo" ([FeedViewModel.undoItemSend]) for
     * [SendCoordinator.UNDO_WINDOW_MS], the same window as a send from the compose screen.
     */
    data object OfferPending : FeedEvent

    /** The files of an item were handed to a contact ("Send to a contact"): the offer waits for their answer, in "Sent to contacts". */
    data object OfferSent : FeedEvent

    /** A sent offer was taken back: the recipient had not answered. */
    data object OfferWithdrawn : FeedEvent

    /** A finished sent offer was cleared from this device's list. */
    data object OfferCleared : FeedEvent

    /** A call about a contact's offer failed ([message] is one of [ContactMessages], never a name). Nothing happened. */
    data class OfferFailed(@StringRes val message: Int) : FeedEvent

    /** A call on the core failed (network, storage...). The action did not happen; nothing is fatal. */
    data object ActionFailed : FeedEvent

    /** [action] was done on [itemId] (as it was: [wasPinned]). The banner says so and offers "Undo" ([FeedViewModel.undoArchive]). */
    data class ArchiveDone(val action: ArchiveAction, val itemId: String, val wasPinned: Boolean) : FeedEvent
    data object ArchiveFailed : FeedEvent
    data object NothingToShare : FeedEvent
    data object ImageSaved : FeedEvent
    data object ImageUnavailable : FeedEvent
    data object ImageActionFailed : FeedEvent

    /** A file could not be handed to the system viewer: not downloaded yet, or no app on the phone opens that type. */
    data object FileUnavailable : FeedEvent

    /** One file was saved to `Downloads/Tomi` ("Télécharger" of a file row). */
    data object FileDownloaded : FeedEvent

    /** The file was found but could not be written to `Downloads/Tomi`. */
    data object FileDownloadFailed : FeedEvent

    /**
     * ONE attachment of an item was removed (the item stays): an [image] or another file, from this device only or [everywhere].
     * When it was the last thing in the item, the core deleted the item and the event is [DeletedLocal] / [DeletedEverywhere] instead.
     */
    data class AttachmentDeleted(val image: Boolean, val everywhere: Boolean) : FeedEvent
}

class FeedViewModel(private val container: AppContainer) : ViewModel() {
    private val core = container.core

    /** The core runs its demo space: the feed shows [DemoBanner] and its way out. */
    val isDemo: StateFlow<Boolean> = core.isDemo

    /**
     * "Quitter la démo": on the container's scope, so that a restart of the activity does not cut it. No navigation here: the device is
     * then unpaired, and TomiRoot starts again from the welcome screen.
     */
    fun leaveDemo() {
        container.scope.launch { safeCore { core.leaveDemo() } }
    }

    /** The relay offers contacts (never in the demo): only then does the menu of a card offer "Send to a contact". */
    val contactsAvailable: StateFlow<Boolean> = core.contacts.available

    /** The contacts the picker of "Send to a contact" lists: none while the relay does not offer contacts. */
    val contactChoices: StateFlow<List<Contact>> = core.contacts.selectable()
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(STOP_TIMEOUT_MS), emptyList())

    /** The files sent to contacts, newest first, for the "Sent to contacts" section: none while the relay does not offer contacts. */
    val sentOffers: StateFlow<List<SentOfferRow>> =
        combine(core.contacts.available, core.contacts.outgoingOffers, core.contacts.contacts) { available, offers, contacts ->
            SentOffersLogic.rows(available, offers, contacts)
        }.stateIn(viewModelScope, SharingStarted.WhileSubscribed(STOP_TIMEOUT_MS), emptyList())

    /**
     * Sends that the background job could not hand to the core ([eu.shaffe.tomi.send.ContactSendOutcomes]). Collected only while the screen is
     * started, and [sendFailureShown] says one was shown, so that it is not shown again.
     */
    val sendFailures: Flow<ContactFailure> = container.contactSendOutcomes.failures

    fun sendFailureShown() = container.contactSendOutcomes.shown()

    private val filter = MutableStateFlow(FeedFilter.All)
    private val query = MutableStateFlow("")
    private val preferredMode = MutableStateFlow(container.prefs.preferredRenderMode)
    private val codeWrap = MutableStateFlow(container.prefs.codeWrapEnabled)

    /** Secrets currently shown in clear, with the item as it was when revealed (it may vanish from the core, see below). */
    private val revealed = MutableStateFlow<Map<String, TomiItem>>(emptyMap())
    private val hideJobs = mutableMapOf<String, Job>()

    /** True while at least one secret is currently shown in clear (drives root `FLAG_SECURE` without collecting [uiState]). */
    val hasRevealedSecrets: StateFlow<Boolean> = revealed
        .map { it.isNotEmpty() }
        .distinctUntilChanged()
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(STOP_TIMEOUT_MS), false)

    private val eventChannel = Channel<FeedEvent>(Channel.BUFFERED)
    val events = eventChannel.receiveAsFlow()

    /** The removal of a device is not finished (the key rotation keeps failing): the feed header shows [RotationStalledBanner]. */
    val rotationStalled: StateFlow<Boolean> = core.rotationStalled

    /**
     * Devices the relay alone removed: said once, as a plain notice. The core hands each one over a single time and keeps it until
     * somebody collects, so this is collected only while the screen is started (see [FeedEventsEffect]), never by the view model
     * itself, which outlives a stopped activity.
     */
    val relayRevocations: Flow<RelayRevocation> = core.relayRevocations

    val uiState: StateFlow<FeedUiState> = combine(
        core.items,
        filter,
        query,
        revealed,
        combine(container.networkMonitor.isOnline, preferredMode, codeWrap) { o, m, w -> Triple(o, m, w) },
    ) { coreItems, f, q, rev, (online, mode, wrap) ->
        // An "after first read" secret leaves the core as soon as it is read; keep it on screen until it is hidden.
        val items = if (rev.isEmpty()) {
            coreItems
        } else {
            val presentIds = HashSet<String>(coreItems.size)
            coreItems.forEach { presentIds.add(it.id) }
            val missing = rev.values.filter { it.id !in presentIds }
            if (missing.isEmpty()) coreItems else (coreItems + missing).sortedByDescending { it.createdAt }
        }
        val visible = FeedFiltering.apply(items, f, q)
        FeedUiState(
            items = visible,
            sections = FeedSections.split(visible),
            allItems = items,
            filter = f,
            query = q,
            revealedIds = rev.keys,
            localDeviceId = core.localDevice.value.id,
            isOnline = online,
            preferredRenderMode = mode,
            codeWrapEnabled = wrap,
            loaded = true,
        )
    }.stateIn(viewModelScope, SharingStarted.WhileSubscribed(STOP_TIMEOUT_MS), FeedUiState())

    fun setFilter(value: FeedFilter) {
        filter.value = value
    }

    fun setQuery(value: String) {
        query.value = value.take(MAX_QUERY)
    }

    fun setRenderMode(mode: RenderMode) {
        container.prefs.preferredRenderMode = mode
        preferredMode.value = mode
    }

    /** Turns the line wrap of the code file screen on or off, for every file and every later session. */
    fun setCodeWrap(enabled: Boolean) {
        container.prefs.codeWrapEnabled = enabled
        codeWrap.value = enabled
    }

    /**
     * Runs a user action that calls the core: any failure (network, storage, Keystore...) except a cancellation is reported by
     * [FeedEvent.ActionFailed] and ends the action, instead of ending the app. True when it went through.
     */
    private suspend fun attempt(block: suspend () -> Unit): Boolean =
        safeCore(onFailure = { eventChannel.send(FeedEvent.ActionFailed) }, block = block)

    /**
     * "Read" is bookkeeping done after an action that already succeeded for the user (a card opened, a text copied): when it fails,
     * the item stays unread and the next read tries again; no message, the user did nothing wrong.
     */
    private suspend fun markReadQuietly(itemId: String) {
        safeCore { core.markRead(itemId) }
    }

    /**
     * The content was used (copied, shared, saved): the item is read, and one "after first read" is consumed (`TomiCore.consume`).
     * Quiet like [markReadQuietly].
     */
    private suspend fun consumeQuietly(itemId: String) {
        safeCore { core.consume(itemId) }
    }

    /** Called when the user opens/taps a card. Secrets are only marked read once actually revealed or copied. */
    fun onCardOpened(item: TomiItem) {
        if (!item.shouldMarkReadWhenOpened()) return
        viewModelScope.launch { markReadQuietly(item.id) }
    }

    /**
     * Cards that stayed on screen (see [SeenTracker]) are read, in one decision. Never a hidden item (revealing it is the read) or an
     * unreadable one, and the core leaves unread an item the person marked unread (`TomiCore.markSeen`).
     */
    fun onItemsSeen(items: List<TomiItem>) {
        val unread = items.filter { it.shouldMarkReadWhenOpened() }.map { it.id }
        if (unread.isEmpty()) return
        viewModelScope.launch { safeCore { core.markSeen(unread) } }
    }

    /** "Mark as unread" / "Mark as read" of the menu of a card: on every device. Any failure is reported, never fatal. */
    fun toggleRead(item: TomiItem) {
        viewModelScope.launch { attempt { if (item.read) core.markUnread(item.id) else core.markRead(item.id) } }
    }

    fun reveal(item: TomiItem, authenticate: suspend () -> AuthOutcome) {
        viewModelScope.launch {
            when (authenticate()) {
                AuthOutcome.Success -> {
                    revealed.update { it + (item.id to item) }
                    scheduleHide(item.id)
                    // An "after first read" secret is consumed here: a failure is told, the secret is on screen anyway.
                    if (!item.read || item.readPolicy == ReadPolicy.AfterFirstRead) attempt { core.consume(item.id) }
                }
                AuthOutcome.Unavailable -> eventChannel.send(FeedEvent.BiometricUnavailable)
                AuthOutcome.Cancelled, AuthOutcome.Failed -> Unit
            }
        }
    }

    fun hide(itemId: String) {
        hideJobs.remove(itemId)?.cancel()
        revealed.update { it - itemId }
    }

    fun hideAll() {
        hideJobs.values.forEach { it.cancel() }
        hideJobs.clear()
        revealed.value = emptyMap()
    }

    /** Copies exactly what the card shows. A hidden secret needs authentication first. */
    fun copy(item: TomiItem, mode: RenderMode?, authenticate: suspend () -> AuthOutcome) {
        viewModelScope.launch {
            if (item.secret && item.id !in revealed.value) {
                when (authenticate()) {
                    AuthOutcome.Success -> Unit
                    AuthOutcome.Unavailable -> {
                        eventChannel.send(FeedEvent.BiometricUnavailable)
                        return@launch
                    }
                    AuthOutcome.Cancelled, AuthOutcome.Failed -> return@launch
                }
            }
            val text = item.text
            val plain: String
            var html: String? = null
            if (text != null) {
                val content = RenderModes.copyContent(text, mode ?: RenderModes.resolve(text, preferredMode.value))
                plain = content.plain
                html = content.html
            } else {
                plain = item.url ?: return@launch
            }
            container.clipboard.copy(plain, html, sensitive = item.secret)
            if (!item.read || item.readPolicy == ReadPolicy.AfterFirstRead) consumeQuietly(item.id)
            eventChannel.send(if (item.secret) FeedEvent.CopiedSecret else FeedEvent.Copied)
        }
    }

    /** Pins an unpinned item, unpins a pinned one. Idempotent in the core; any failure is reported, never fatal. */
    fun togglePin(item: TomiItem) {
        viewModelScope.launch {
            safeCore(onFailure = { eventChannel.send(FeedEvent.PinFailed) }) {
                if (item.pinned) core.unpin(item.id) else core.pin(item.id)
            }
        }
    }

    /**
     * Archives or un-archives [item] through the core contract (swipe and menu), then offers "Undo" in the feedback banner.
     * Never marks the item read. The core makes archive and pin exclusive (archiving unpins). A storage error is reported,
     * never fatal.
     */
    fun applyArchiveAction(item: TomiItem, action: ArchiveAction = ArchiveSwipe.menuAction(item)) {
        if (action == ArchiveAction.Archive) hide(item.id)
        viewModelScope.launch {
            val done = safeCore(onFailure = { eventChannel.send(FeedEvent.ArchiveFailed) }) {
                ArchiveSwipe.perform(core, action, item.id)
            }
            if (done) eventChannel.send(FeedEvent.ArchiveDone(action, item.id, wasPinned = item.pinned))
        }
    }

    /** Pins or unpins [item] (the swipe to the right), then offers "Undo" in the feedback banner. Never marks the item read. */
    fun applyPinAction(item: TomiItem, action: PinAction) {
        viewModelScope.launch {
            val done = safeCore(onFailure = { eventChannel.send(FeedEvent.PinFailed) }) {
                if (action == PinAction.Pin) core.pin(item.id) else core.unpin(item.id)
            }
            if (done) eventChannel.send(FeedEvent.PinDone(action, item.id))
        }
    }

    /** "Undo" of the pin banner: the inverse call on the core. */
    fun undoPin(done: FeedEvent.PinDone) {
        viewModelScope.launch {
            safeCore(onFailure = { eventChannel.send(FeedEvent.PinFailed) }) {
                if (done.action.inverse == PinAction.Pin) core.pin(done.itemId) else core.unpin(done.itemId)
            }
        }
    }

    /** "Undo" of the banner: the inverse call on the core, restoring the pin that an archive removed. */
    fun undoArchive(done: FeedEvent.ArchiveDone) {
        viewModelScope.launch {
            safeCore(onFailure = { eventChannel.send(FeedEvent.ArchiveFailed) }) {
                ArchiveSwipe.undo(core, done.action, done.itemId, done.wasPinned)
            }
        }
    }

    /**
     * Shares the item to another app (Android `ACTION_SEND`). [launch] opens the share sheet and returns false when no
     * app can handle it. A hidden item first goes through [authenticate]; its content is only read into a payload once
     * the authentication succeeded ([ItemSharing]). The payload is passed to [launch] and dropped, never stored.
     */
    fun share(item: TomiItem, authenticate: suspend () -> AuthOutcome, launch: (SharePayload) -> Boolean) {
        viewModelScope.launch {
            when (val outcome = ItemSharing.prepare(item, authenticate)) {
                is ShareOutcome.Ready -> {
                    val opened = launch(outcome.payload)
                    // Like a copy, sharing is a read: "after first read" items are consumed, others are marked read.
                    if (opened && (!item.read || item.readPolicy == ReadPolicy.AfterFirstRead)) consumeQuietly(item.id)
                }
                ShareOutcome.NothingToShare -> eventChannel.send(FeedEvent.NothingToShare)
                ShareOutcome.BiometricUnavailable -> eventChannel.send(FeedEvent.BiometricUnavailable)
                ShareOutcome.NotAuthenticated -> Unit
            }
        }
    }

    /**
     * "Partager" of an item that has files ([FileSharing.canShare]): the attachments go to [launch] (share sheet), with the
     * description of the item as a caption when it has one, decrypted on demand and only after [authenticate] for a hidden item. A read like the text share: marks the item read once opened.
     */
    fun shareFiles(item: TomiItem, authenticate: suspend () -> AuthOutcome, launch: (files: List<SharedFile>, text: String?) -> Boolean) {
        viewModelScope.launch {
            when (val outcome = FileSharing.prepare(item, authenticate, core::attachmentUriOrNull)) {
                is FileShareOutcome.Ready -> {
                    val opened = launch(outcome.files, outcome.text)
                    if (opened && (!item.read || item.readPolicy == ReadPolicy.AfterFirstRead)) consumeQuietly(item.id)
                }
                FileShareOutcome.NothingToShare -> eventChannel.send(FeedEvent.NothingToShare)
                FileShareOutcome.BiometricUnavailable -> eventChannel.send(FeedEvent.BiometricUnavailable)
                FileShareOutcome.NotAuthenticated -> Unit
            }
        }
    }

    /**
     * "Partager" of ONE file of [item] (the "⋮" of a file row, by its [slot]): the file alone goes to [launch] (share sheet), without the
     * description of the item. Same gate as [shareFiles] for a hidden item; the file is decrypted on demand, handed over and dropped.
     * A file that is not available on this device is reported as [FeedEvent.FileUnavailable].
     */
    fun shareFile(item: TomiItem, slot: Int, authenticate: suspend () -> AuthOutcome, launch: (files: List<SharedFile>) -> Boolean) {
        viewModelScope.launch {
            when (val outcome = FileSharing.prepareFile(item, slot, authenticate, core::attachmentUriOrNull)) {
                is FileShareOutcome.Ready -> {
                    val opened = launch(outcome.files)
                    if (opened && (!item.read || item.readPolicy == ReadPolicy.AfterFirstRead)) consumeQuietly(item.id)
                }
                FileShareOutcome.NothingToShare -> eventChannel.send(FeedEvent.FileUnavailable)
                FileShareOutcome.BiometricUnavailable -> eventChannel.send(FeedEvent.BiometricUnavailable)
                FileShareOutcome.NotAuthenticated -> Unit
            }
        }
    }

    /**
     * "Télécharger" of ONE file of [item] (by its [slot]) to `Downloads/Tomi`: [write] copies the file behind the URI and returns true on
     * success. Never for a hidden item ([FileDownloads]: no permanent clear copy; the menu does not offer it and nothing is decrypted if it
     * is called anyway). A file not downloaded on this device yet is [FeedEvent.FileUnavailable], a write error [FeedEvent.FileDownloadFailed].
     */
    fun downloadFile(item: TomiItem, slot: Int, write: suspend (uri: String, attachment: Attachment) -> Boolean) {
        if (!FileDownloads.canDownload(item)) return
        viewModelScope.launch {
            when (FileDownloads.download(item, slot, core::attachmentUriOrNull, write)) {
                FileDownloadResult.Done -> {
                    eventChannel.send(FeedEvent.FileDownloaded)
                    if (!item.read) consumeQuietly(item.id)
                }
                FileDownloadResult.Unavailable -> eventChannel.send(FeedEvent.FileUnavailable)
                FileDownloadResult.Failed -> eventChannel.send(FeedEvent.FileDownloadFailed)
                FileDownloadResult.Forbidden -> Unit
            }
        }
    }

    /**
     * "Send to a contact": [item] goes to [peer], who accepts first. The core checks everything again (a contact that cannot receive...): a refusal
     * is a message that never names the contact, and nothing was sent. [ContactsCore.sendItem] marks the contact as used itself.
     * A hidden item goes hidden, and only when [hiddenConfirmed]: the person confirmed it with the name of the contact and authenticated
     * ([eu.shaffe.tomi.ui.send.ConfirmHiddenSend]). Without it nothing happens.
     */
    fun sendItemToContact(item: TomiItem, peer: String, hiddenConfirmed: Boolean = false) {
        if (item.secret && !hiddenConfirmed) return
        // One at a time: a second tap while a send waits for its window does nothing (a double tap must not send twice).
        if (pendingItemSend != null) return
        val pending = PendingItemSend()
        pendingItemSend = pending
        // On the container's scope: leaving the feed within the window does not lose a send the person asked for.
        pending.job = container.scope.launch {
            try {
                delay(SendCoordinator.UNDO_WINDOW_MS)
                // From here on Undo is too late. Exactly one of this and `undoItemSend` wins the swap (they run on two threads).
                if (!pending.state.compareAndSet(PendingItemSend.WAITING, PendingItemSend.LEFT)) return@launch
                core.contacts.sendItem(peer, item.id, hidden = item.secret)
                eventChannel.send(FeedEvent.OfferSent)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                eventChannel.send(FeedEvent.OfferFailed(ContactMessages.of(e)))
            } finally {
                if (pendingItemSend === pending) pendingItemSend = null
            }
        }
        eventChannel.trySend(FeedEvent.OfferPending)
    }

    /** "Undo" of the banner of [sendItemToContact]: true when the send was stopped, false when it had already left (nothing is undone). */
    fun undoItemSend(): Boolean {
        val pending = pendingItemSend ?: return false
        if (!pending.state.compareAndSet(PendingItemSend.WAITING, PendingItemSend.UNDONE)) return false
        pending.job?.cancel()
        pendingItemSend = null
        return true
    }

    /** The send of an item that waits for the end of its undo window: WAITING, then either LEFT (sent) or UNDONE. */
    private class PendingItemSend {
        @Volatile var job: Job? = null
        val state = AtomicInteger(WAITING)

        companion object {
            const val WAITING = 0
            const val LEFT = 1
            const val UNDONE = 2
        }
    }

    @Volatile
    private var pendingItemSend: PendingItemSend? = null

    private fun launchOfferAction(successEvent: FeedEvent, block: suspend () -> Unit) {
        viewModelScope.launch {
            try {
                block()
                eventChannel.send(successEvent)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                eventChannel.send(FeedEvent.OfferFailed(ContactMessages.of(e)))
            }
        }
    }

    /** "Withdraw" on a sent offer (the recipient has not answered): the files leave the relay. Confirmed by the card. */
    fun withdrawOffer(offerId: String) = launchOfferAction(FeedEvent.OfferWithdrawn) { core.contacts.withdraw(offerId) }

    /** "Clear" on a finished sent offer: removed from this device's list only, the recipient's copy is never touched. Confirmed by the card. */
    fun dismissOffer(offerId: String) = launchOfferAction(FeedEvent.OfferCleared) { core.contacts.dismissOffer(offerId) }

    /** Copies only the link of a composite item (text + url). Refused for a hidden item: its link goes through the gate of [copy]. */
    fun copyLink(item: TomiItem) {
        if (item.secret) return
        val url = item.url ?: return
        viewModelScope.launch {
            container.clipboard.copy(url, null, sensitive = false)
            eventChannel.send(FeedEvent.Copied)
        }
    }

    /**
     * Opens the one attachment of [item] with the system viewer ([launch] gets the `content://` URI and the MIME type
     * and returns false when no app can open it). Anything else (several attachments, URI not available, no viewer):
     * [onUnavailable], which the screen maps to the detail. Both callbacks run on the main thread.
     */
    fun openAttachment(item: TomiItem, launch: (uri: String, mime: String) -> Boolean, onUnavailable: () -> Unit) {
        val attachment = item.attachments.singleOrNull()
        if (attachment == null || item.secret) {
            onUnavailable()
            return
        }
        viewModelScope.launch {
            // The slot of the one attachment left: it is not 0 once the others were removed.
            val uri = core.attachmentUriOrNull(item.id, item.attachments.slotOf(0))
            if (uri == null || !launch(uri, attachment.mime)) onUnavailable()
        }
    }

    /**
     * Opens ONE file of [item] (by its [slot]) with the system viewer: a row of the detail, or of a card, that is neither an image nor
     * code. A hidden item goes through [authenticate] first (same gate and window as "Afficher"): the file is not decrypted before.
     * [launch] gets the `content://` URI and the MIME type and returns false when no app can open it; that, or a file that is not
     * available, is reported as [FeedEvent.FileUnavailable].
     */
    fun openFile(
        item: TomiItem,
        slot: Int,
        authenticate: suspend () -> AuthOutcome,
        launch: (uri: String, mime: String) -> Boolean,
    ) {
        val attachment = item.attachments.findBySlot(slot) ?: return
        if (!item.isReadable) return
        viewModelScope.launch {
            if (item.secret) {
                when (authenticate()) {
                    AuthOutcome.Success -> Unit
                    AuthOutcome.Unavailable -> {
                        eventChannel.send(FeedEvent.BiometricUnavailable)
                        return@launch
                    }
                    AuthOutcome.Cancelled, AuthOutcome.Failed -> return@launch
                }
            }
            val uri = core.attachmentUriOrNull(item.id, slot)
            if (uri == null || !launch(uri, attachment.mime)) eventChannel.send(FeedEvent.FileUnavailable)
        }
    }

    private val imageActions = ImageActions(core::attachmentUriOrNull)

    /**
     * Authentication to open the image viewer on [item] (hidden item only, same gate and 2-minute window as "Afficher").
     * Returns true when the viewer may display the images. Failures are reported once; a cancelled prompt is silent.
     */
    suspend fun authorizeImageViewer(item: TomiItem, authenticate: suspend () -> AuthOutcome): Boolean {
        val result = imageActions.authorizeView(item, authenticate)
        reportImageResult(result)
        return result == ImageActionResult.Done
    }

    /**
     * File (`content://`, decrypted by the core into its cache on demand) of one page of the viewer. For a hidden item this
     * ENFORCES the gate: it returns null, without asking the core to decrypt anything, unless the biometric window opened by
     * [authorizeImageViewer] (the same 2 minutes as "Afficher") is still valid. A page that loads after the window closed
     * (screen off, 2 minutes elapsed) therefore shows "unavailable" instead of a clear file.
     */
    suspend fun imageFile(itemId: String, slot: Int): String? = gatedFile(itemId, slot)

    /**
     * Authentication to open the code screen on [item] (hidden item only, same gate and 2-minute window as "Afficher", through
     * the same [ImageActions] rule as the image viewer). Returns true when the screen may read and display the files: nothing is
     * read or decoded before that. A missing screen lock is reported once; a cancelled prompt is silent.
     */
    suspend fun authorizeCodeScreen(item: TomiItem, authenticate: suspend () -> AuthOutcome): Boolean {
        val result = imageActions.authorizeView(item, authenticate)
        if (result == ImageActionResult.BiometricUnavailable) eventChannel.send(FeedEvent.BiometricUnavailable)
        return result == ImageActionResult.Done
    }

    /**
     * File (`content://`, decrypted by the core into its cache on demand) of one code file. Same enforcement as [imageFile]: for a
     * hidden item, null unless the biometric window opened by [authorizeCodeScreen] is still valid.
     */
    suspend fun codeFile(itemId: String, slot: Int): String? = gatedFile(itemId, slot)

    /** The item as the feed knows it now (including a revealed secret that left the core); null when unknown. */
    private fun knownItem(itemId: String): TomiItem? = uiState.value.allItems.firstOrNull { it.id == itemId }

    private suspend fun gatedFile(itemId: String, slot: Int): String? =
        imageActions.fileForView(knownItem(itemId), slot) { container.biometricGate.isWindowOpen() }

    /**
     * "Copier le fichier" of the code screen: puts [text] on the clipboard. A hidden item goes through the sensitive clipboard
     * (flagged, cleared after 30 s); the screen only calls this once the gate has passed.
     */
    fun copyCode(item: TomiItem, text: String) {
        viewModelScope.launch {
            container.clipboard.copy(text, null, sensitive = item.secret)
            if (!item.read || item.readPolicy == ReadPolicy.AfterFirstRead) consumeQuietly(item.id)
            eventChannel.send(if (item.secret) FeedEvent.CopiedSecret else FeedEvent.Copied)
        }
    }

    /**
     * "Enregistrer dans la galerie". A hidden item first goes through [authenticate]; the file is neither decrypted nor
     * written before it succeeded. [write] copies the file behind the URI into the gallery and returns true on success.
     */
    fun saveImage(
        item: TomiItem,
        slot: Int,
        authenticate: suspend () -> AuthOutcome,
        write: suspend (uri: String, attachment: Attachment) -> Boolean,
    ) {
        // Defence in depth: the menu does not offer it for a hidden item (ViewerActions), and nothing is decrypted if it is called anyway.
        if (!ViewerActions.canSaveToGallery(item)) return
        viewModelScope.launch {
            val result = imageActions.save(item, slot, authenticate, write)
            if (result == ImageActionResult.Done) eventChannel.send(FeedEvent.ImageSaved) else reportImageResult(result)
        }
    }

    /** "Partager" an image to another app. Same gate as [saveImage]; [launch] opens the share sheet. */
    fun shareImage(
        item: TomiItem,
        slot: Int,
        authenticate: suspend () -> AuthOutcome,
        launch: (uri: String, attachment: Attachment) -> Boolean,
    ) {
        viewModelScope.launch {
            val result = imageActions.share(item, slot, authenticate, launch)
            reportImageResult(result)
        }
    }

    private suspend fun reportImageResult(result: ImageActionResult) {
        when (result) {
            ImageActionResult.Done -> Unit
            ImageActionResult.Unavailable -> eventChannel.send(FeedEvent.ImageUnavailable)
            ImageActionResult.Failed -> eventChannel.send(FeedEvent.ImageActionFailed)
            ImageActionResult.BiometricUnavailable -> eventChannel.send(FeedEvent.BiometricUnavailable)
            ImageActionResult.NotAuthenticated -> Unit
        }
    }

    fun onOpened(item: TomiItem) {
        viewModelScope.launch { if (!item.read && !item.secret) markReadQuietly(item.id) }
    }

    /** "Supprimé" is only announced when the core did it; a failure says so instead, and the item stays. */
    fun deleteLocal(itemId: String) {
        hide(itemId)
        viewModelScope.launch {
            if (attempt { core.deleteLocal(itemId) }) eventChannel.send(FeedEvent.DeletedLocal)
        }
    }

    fun deleteEverywhere(itemId: String) {
        hide(itemId)
        viewModelScope.launch {
            if (attempt { core.deleteEverywhere(itemId) }) eventChannel.send(FeedEvent.DeletedEverywhere)
        }
    }

    private val removalEverywhere = MutableStateFlow(false)

    /**
     * True when the relay accepts "remove this file everywhere" ([TomiCore.supportsAttachmentRemoval]); the screens offer that scope
     * only then. False until [refreshAttachmentRemovalSupport] heard the core.
     */
    val attachmentRemovalEverywhere: StateFlow<Boolean> = removalEverywhere

    /** Re-reads the capability (a field of the core, not the network). Called when a screen that offers the removal opens. */
    fun refreshAttachmentRemovalSupport() {
        viewModelScope.launch {
            removalEverywhere.value = safeCoreOrNull { core.supportsAttachmentRemoval() } == true
        }
    }

    /**
     * Removes the attachment of [slot] (its [Attachment.slot], never its position) from [item], from this device only or
     * [everywhere]. The others stay; the core deletes the whole item, with the same scope, when nothing else is left in it
     * ([AttachmentRemovals.feedback] says which message). A failure is reported and nothing is announced.
     */
    fun deleteAttachment(item: TomiItem, slot: Int, everywhere: Boolean) {
        val attachment = item.attachments.findBySlot(slot) ?: return
        viewModelScope.launch {
            var removal: AttachmentRemoval? = null
            if (attempt { removal = core.deleteAttachment(item.id, slot, everywhere) }) {
                val result = removal ?: return@launch
                if (result == AttachmentRemoval.ItemDeleted) hide(item.id)
                eventChannel.send(AttachmentRemovals.feedback(result, attachment.isImage, everywhere))
            }
        }
    }

    private fun scheduleHide(itemId: String) {
        hideJobs.remove(itemId)?.cancel()
        hideJobs[itemId] = viewModelScope.launch {
            delay(AUTO_HIDE_MS)
            hide(itemId)
        }
    }

    override fun onCleared() {
        hideAll()
    }

    private companion object {
        const val AUTO_HIDE_MS = 30_000L
        const val STOP_TIMEOUT_MS = 5_000L
        const val MAX_QUERY = 200
    }
}
