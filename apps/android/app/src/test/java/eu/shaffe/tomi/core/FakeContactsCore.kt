package eu.shaffe.tomi.core

import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import java.time.Duration
import java.time.Instant
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger

/**
 * [ContactsCore] in memory, for the tests of the screens to come (handed to [FakeTomiCore] as `contacts`): the lists are plain states a test
 * sets or reads, every call is recorded in [calls] (names only, never a name of a contact or of a file), and [nextFailure] makes the next call
 * fail once with the reason a test wants, the way the real core refuses ([ContactException]).
 *
 * It is not a model of the core: it applies the few rules a screen can see (an unknown contact is [ContactFailure.ContactNotFound], a
 * withdrawn offer is no longer withdrawable...), nothing about the relay or the codes.
 */
class FakeContactsCore(
    initiallyAvailable: Boolean = true,
    private val clock: java.time.Clock = java.time.Clock.systemUTC(),
) : ContactsCore {
    private val availableState = MutableStateFlow(initiallyAvailable)
    val contactsState = MutableStateFlow<List<Contact>>(emptyList())
    val requestsState = MutableStateFlow<List<ContactRequest>>(emptyList())
    val outgoingState = MutableStateFlow<List<OutgoingOffer>>(emptyList())

    /** What each call did, in order, as `name` or `name:argument` (an id, never a name or a path). */
    val calls = CopyOnWriteArrayList<String>()

    /** The exchanges that were started or joined, in order. */
    val exchanges = CopyOnWriteArrayList<FakeExchange>()

    /** The files each [sendOffer] was given, in order, to check what a screen hands over. */
    val sentFiles = CopyOnWriteArrayList<List<OfferFile>>()

    /** The keep time each [sendOffer] was given, in order (null: none suggested). */
    val sentKeeps = CopyOnWriteArrayList<Duration?>()

    /** The peer each [sendOffer] was for, in order (an identifier, never a name). */
    val sentPeers = CopyOnWriteArrayList<String>()

    /** The message (title, text, link) each [sendOffer] was given, in order. */
    val sentMessages = CopyOnWriteArrayList<OfferMessage>()

    /** Whether each [sendOffer] was said to be hidden, in order. */
    val sentSecrets = CopyOnWriteArrayList<Boolean>()

    /** While set, [sendOffer] waits for it: the upload is running (a test completes it to end the send). */
    @Volatile
    var sendGate: kotlinx.coroutines.CompletableDeferred<Unit>? = null

    /** The next call (any) fails once with this reason. */
    @Volatile
    var nextFailure: ContactFailure? = null

    @Volatile
    var presented: String? = null

    /** While set, [FakeExchange.awaitPeer] waits for it: the other person has not said hello yet (a test completes it to let the comparison start). */
    @Volatile
    var peerGate: kotlinx.coroutines.CompletableDeferred<Unit>? = null

    /** While set, [FakeExchange.awaitDone] waits for it: the other person has not confirmed yet. */
    @Volatile
    var doneGate: kotlinx.coroutines.CompletableDeferred<Unit>? = null

    /** What the next exchange shows when the other person said hello. */
    @Volatile
    var nextPrompt: ContactExchangePrompt = DEFAULT_PROMPT

    /** What the next exchange ends with: the contact that is then in the list. */
    @Volatile
    var nextContact: Contact = fakeContact()

    private val offerCounter = AtomicInteger()

    override val available: StateFlow<Boolean> = availableState.asStateFlow()
    override val contacts: Flow<List<Contact>> = contactsState
    override val requests: Flow<List<ContactRequest>> = requestsState
    override val outgoingOffers: Flow<List<OutgoingOffer>> = outgoingState

    fun setAvailable(value: Boolean) {
        availableState.value = value
    }

    private fun enter(call: String) {
        calls += call
        failIfAsked()
    }

    private fun failIfAsked() {
        val failure = nextFailure
        if (failure != null) {
            nextFailure = null
            throw ContactException(failure)
        }
    }

    private fun known(peer: String): Contact =
        contactsState.value.firstOrNull { it.peerSpaceId == peer } ?: throw ContactException(ContactFailure.ContactNotFound)

    private fun replace(updated: Contact): Contact {
        contactsState.value = contactsState.value.map { if (it.peerSpaceId == updated.peerSpaceId) updated else it }
        return updated
    }

    override suspend fun presentedName(): String? {
        enter("presentedName")
        return presented
    }

    override suspend fun setPresentedName(name: String) {
        enter("setPresentedName")
        presented = name
    }

    override suspend fun startInvite(mode: VerificationLevel): ContactExchangeSession {
        enter("startInvite:$mode")
        if (presented == null) throw ContactException(ContactFailure.PresentedNameRequired)
        return FakeExchange(this, mode, inviter = true).also { exchanges += it }
    }

    override suspend fun join(codeOrLink: SensitiveText, mode: VerificationLevel): ContactExchangeSession {
        enter("join:$mode")
        if (presented == null) throw ContactException(ContactFailure.PresentedNameRequired)
        if (codeOrLink.isBlank) throw ContactException(ContactFailure.InvalidCode)
        return FakeExchange(this, mode, inviter = false).also { exchanges += it }
    }

    override suspend fun contact(peer: String): Contact {
        enter("contact:$peer")
        return known(peer)
    }

    override suspend fun recent(limit: Int): List<Contact> {
        enter("recent:$limit")
        return contactsState.value.filter { it.lastUsed != null }.sortedByDescending { it.lastUsed }.take(limit.coerceAtLeast(0))
    }

    override suspend fun rename(peer: String, petname: String): Contact {
        enter("rename:$peer")
        return replace(known(peer).copy(petname = petname))
    }

    override suspend fun setFavourite(peer: String, favourite: Boolean): Contact {
        enter("setFavourite:$peer:$favourite")
        return replace(known(peer).copy(favourite = favourite))
    }

    override suspend fun refreshAll() {
        enter("refresh")
    }

    override suspend fun refreshDevices(peer: String): Contact {
        enter("refresh:$peer")
        return known(peer)
    }

    override suspend fun remove(peer: String) {
        enter("remove:$peer")
        known(peer)
        contactsState.value = contactsState.value.filterNot { it.peerSpaceId == peer }
        outgoingState.value = outgoingState.value.map {
            if (it.peerSpaceId == peer && it.withdrawable) it.copy(state = OfferState.Withdrawn, withdrawable = false, dismissable = true) else it
        }
    }

    /**
     * Like the core: the flag is set first, so it holds when the relay cannot be reached. A failed block (see [nextFailure]) therefore leaves the contact
     * listed with `blocked = true`; only a block that went through removes it.
     */
    override suspend fun block(peer: String) {
        calls += "block:$peer"
        val contact = known(peer)
        replace(contact.copy(blocked = true))
        failIfAsked()
        contactsState.value = contactsState.value.filterNot { it.peerSpaceId == peer }
    }

    override suspend fun unblock(peer: String) {
        enter("unblock:$peer")
    }

    override suspend fun sendOffer(peer: String, files: List<OfferFile>, keep: Duration?, message: OfferMessage, secret: Boolean): String {
        enter("sendOffer:$peer")
        sentSecrets += secret
        // As the core: before anything is read.
        if (secret && !known(peer).canSendHidden) throw ContactException(ContactFailure.HiddenNotSupported)
        sentFiles += files
        sentKeeps += keep
        sentPeers += peer
        sentMessages += message
        sendGate?.await()
        return post(known(peer), files.map { it.name }, message, secret)
    }

    override suspend fun sendItem(peer: String, itemId: String, hidden: Boolean): String {
        enter("sendItem:$peer:$itemId" + if (hidden) ":hidden" else "")
        return post(known(peer), listOf("item"), hidden = hidden)
    }

    private fun post(contact: Contact, names: List<String>, message: OfferMessage = OfferMessage.NONE, hidden: Boolean = false): String {
        if (!contact.canSend) throw ContactException(if (contact.state == ContactLinkState.Active) ContactFailure.NoConfirmedRecipient else ContactFailure.Suspended)
        if (hidden && !contact.canSendHidden) throw ContactException(ContactFailure.HiddenNotSupported)
        val now = clock.instant()
        val id = "offer-${offerCounter.incrementAndGet()}"
        val offer = OutgoingOffer(
            id, contact.peerSpaceId, OfferState.Pending, now, now, now.plus(Duration.ofDays(7)), names.size, 0L, names,
            withdrawable = true, dismissable = false, message = message, hasMessage = !message.isEmpty, sizes = names.map { 0L },
        )
        // As the core: of hidden content only the number of files and their size.
        val shown = if (hidden) offer.copy(names = names.map { "" }, message = OfferMessage.NONE, hasMessage = false, sizes = emptyList(), hidden = true) else offer
        outgoingState.value = listOf(shown) + outgoingState.value
        replace(contact.copy(lastUsed = now))
        return id
    }

    override suspend fun withdraw(offerId: String) {
        enter("withdraw:$offerId")
        val offer = outgoingState.value.firstOrNull { it.offerId == offerId } ?: throw ContactException(ContactFailure.OfferNotFound)
        if (!offer.withdrawable) throw ContactException(ContactFailure.Closed)
        outgoingState.value = outgoingState.value.map { if (it.offerId == offerId) it.copy(state = OfferState.Withdrawn, withdrawable = false, dismissable = true) else it }
    }

    /** Mirrors the core: a [OutgoingOffer.dismissable] offer goes from the list, any other is [ContactFailure.NotFinished], an unknown one [ContactFailure.OfferNotFound]. */
    override suspend fun dismissOffer(offerId: String) {
        enter("dismissOffer:$offerId")
        val offer = outgoingState.value.firstOrNull { it.offerId == offerId } ?: throw ContactException(ContactFailure.OfferNotFound)
        if (!offer.dismissable) throw ContactException(ContactFailure.NotFinished)
        outgoingState.value = outgoingState.value.filterNot { it.offerId == offerId }
    }

    override suspend fun syncInbox(): InboxReport {
        enter("syncInbox")
        return InboxReport(newRequests = 0, rejected = 0, replayed = 0, closed = 0, offline = false, failed = 0)
    }

    private fun pending(offerId: String): ContactRequest {
        val request = requestsState.value.firstOrNull { it.offerId == offerId } ?: throw ContactException(ContactFailure.OfferNotFound)
        if (request.status != RequestStatus.Pending) throw ContactException(ContactFailure.Closed)
        return request
    }

    private fun answer(offerId: String, to: RequestStatus, itemId: String? = null) {
        requestsState.value = requestsState.value.map {
            if (it.offerId == offerId) it.copy(status = to, itemId = itemId ?: it.itemId, preview = null) else it
        }
    }

    override suspend fun accept(offerId: String, keep: Boolean): String {
        enter("accept:$offerId:$keep")
        pending(offerId)
        val item = "item-of-$offerId"
        answer(offerId, RequestStatus.Accepted, item)
        return item
    }

    override suspend fun refuse(offerId: String) {
        enter("refuse:$offerId")
        pending(offerId)
        answer(offerId, RequestStatus.Refused)
    }

    override suspend fun dismiss(offerId: String) {
        enter("dismiss:$offerId")
        requestsState.value = requestsState.value.filterNot { it.offerId == offerId }
    }

    /** One exchange that the test drives: [awaitPeer] gives [FakeContactsCore.nextPrompt], [awaitDone] adds [FakeContactsCore.nextContact]. */
    class FakeExchange(private val core: FakeContactsCore, override val mode: VerificationLevel, private val inviter: Boolean) : ContactExchangeSession {
        override val channelId: String = "fake-channel"

        @Volatile
        private var phase = ExchangePhase.AwaitPeer

        /** What [confirm] was given, in order: (petname given, full code compared). Names only count, never printed. */
        val confirmations = CopyOnWriteArrayList<Pair<Boolean, Boolean>>()

        /** The names [confirm] was given, in order (null: the name they present). For a test to compare; never printed. */
        val petnames = CopyOnWriteArrayList<String?>()

        @Volatile
        var cancelled = false
            private set

        override fun code(): SensitiveText? = if (inviter && !cancelled) SensitiveText("4821-crayon-renard") else null

        override fun qr(): SensitiveText? =
            if (inviter && mode == VerificationLevel.InPerson && !cancelled) SensitiveText("https://relay.example.org/l/contact#4821-crayon-renard") else null

        override fun expiresInMs(): Long = if (cancelled) 0L else 120_000L

        override fun phase(): ExchangePhase = phase

        override suspend fun awaitPeer(): ContactExchangePrompt {
            core.peerGate?.await()
            core.enter("awaitPeer")
            phase = ExchangePhase.Verify
            return core.nextPrompt
        }

        override suspend fun confirm(petname: String?, fullCodeCompared: Boolean) {
            core.enter("confirm")
            if (core.nextPrompt.fullCodeRequired && !fullCodeCompared) throw ContactException(ContactFailure.FullCodeRequired)
            confirmations += (petname != null) to fullCodeCompared
            petnames += petname
            phase = ExchangePhase.AwaitConfirmation
        }

        override suspend fun awaitDone(): Contact {
            core.doneGate?.await()
            core.enter("awaitDone")
            val contact = core.nextContact
            core.contactsState.value = core.contactsState.value.filterNot { it.peerSpaceId == contact.peerSpaceId } + contact
            phase = ExchangePhase.Done
            return contact
        }

        override suspend fun cancel() {
            core.calls += "cancel"
            if (phase != ExchangePhase.Done) phase = ExchangePhase.Cancelled
            cancelled = true
        }
    }

    companion object {
        const val PEER_A = "11111111-2222-4333-8444-555555555555"

        val DEFAULT_PROMPT = ContactExchangePrompt(
            verificationCode = VerificationCode("482 913"),
            safetyCode = SafetyCode("9257 6426 4818 1552 7200"),
            displayName = "Léa",
            level = VerificationLevel.InPerson,
            reverify = false,
            fullCodeRequired = false,
            peerSpaceId = PEER_A,
            peerDeviceCount = 1,
        )

        fun fakeContact(
            peer: String = PEER_A,
            petname: String = "Léa",
            state: ContactLinkState = ContactLinkState.Active,
            devices: List<ContactDevice> = listOf(ContactDevice(ByteArray(32) { 7 }, "AAAA BBBB CCCC DDDD", capable = true, confirmed = true)),
            lastUsed: Instant? = null,
        ) = Contact(
            peerSpaceId = peer,
            petname = petname,
            presentedName = petname,
            state = state,
            level = VerificationLevel.InPerson,
            favourite = false,
            blocked = false,
            lastUsed = lastUsed,
            safetyCode = SafetyCode("9257 6426 4818 1552 7200"),
            devices = devices,
            needsVerification = false,
            canSend = state == ContactLinkState.Active && devices.any { it.confirmed && it.capable },
            canSendHidden = state == ContactLinkState.Active && devices.any { it.confirmed && it.capable },
        )
    }
}
