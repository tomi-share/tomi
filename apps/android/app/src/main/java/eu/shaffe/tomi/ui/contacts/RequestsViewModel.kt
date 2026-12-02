package eu.shaffe.tomi.ui.contacts

import androidx.annotation.StringRes
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import eu.shaffe.tomi.core.ContactLinkState
import eu.shaffe.tomi.core.ContactRequest
import eu.shaffe.tomi.core.ContactsCore
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** One open request, with what the card needs to draw it and to enable its buttons. Printing it prints no name (the request is redacted). */
data class RequestCardState(
    val request: ContactRequest,
    /** The card is expanded: it shows the files, the warnings and the buttons. */
    val expanded: Boolean,
    /** The box "Keep them for ... only" is ticked. Never true for a request without a suggestion. */
    val keep: Boolean,
    /** A call of this screen is running for it. */
    val working: Boolean,
    /** The link with the sender is suspended: nothing is accepted from them. */
    val contactSuspended: Boolean,
) {
    val warnings: List<RequestWarning> get() = RequestLogic.warnings(request)
    val canAccept: Boolean get() = RequestLogic.canAccept(request, contactSuspended, working)
    val canRefuse: Boolean get() = RequestLogic.canRefuse(request, working)
    val canBlock: Boolean get() = RequestLogic.canBlock(request, working)
}

/** What the Requests screen shows. [loaded] is false until the core has answered once. */
data class RequestsUiState(
    val loaded: Boolean = false,
    /** The requests that wait for an answer or are being accepted, newest first. */
    val open: List<RequestCardState> = emptyList(),
    /** The answered ones, newest first, each with its "Dismiss". */
    val answered: List<ContactRequest> = emptyList(),
    /** The requests waiting for an answer (the chip of the title). */
    val pendingCount: Int = 0,
)

/** What the screen tells the person after an action that did not go through. */
data class RequestFailure(@StringRes val message: Int)

/**
 * The Requests screen: what the core holds, and the person's answers. The recipient accepts or refuses EVERY transfer: there is no "accept
 * all" and no auto-accept, and nothing is shown of the content before consent (the names, sizes and count come from the capped envelope).
 *
 * A failed call is a message ([RequestLogic.failureMessage]), never a crash, and leaves the request where the core left it: a request that
 * another device is accepting ([eu.shaffe.tomi.core.ContactFailure.Claimed]) stays, and one whose import failed on the network is pending
 * again (nothing is left behind). Nothing here logs a name (golden rule 3).
 */
class RequestsViewModel(private val core: ContactsCore) : ViewModel() {
    private val chosen = MutableStateFlow<String?>(null)
    private val kept = MutableStateFlow<Set<String>>(emptySet())
    private val working = MutableStateFlow<Set<String>>(emptySet())

    /** The open cards as the screen last got them: what [accept] and [block] read the request, the keep box and the rules from. */
    @Volatile
    private var latestOpen: List<RequestCardState> = emptyList()

    val uiState: StateFlow<RequestsUiState> = combine(core.requests, core.contacts, chosen, kept, working) { requests, contacts, chosen, kept, working ->
        val suspended = contacts.filter { it.state == ContactLinkState.Suspended }.mapTo(HashSet()) { it.peerSpaceId }
        val open = RequestLogic.open(requests)
        val expanded = RequestLogic.expandedId(open, chosen)
        val cards = open.map {
            RequestCardState(
                request = it,
                expanded = it.offerId == expanded,
                keep = RequestLogic.keepApplies(it, it.offerId in kept),
                working = it.offerId in working,
                contactSuspended = it.from?.peerSpaceId in suspended,
            )
        }
        latestOpen = cards
        RequestsUiState(
            loaded = true,
            open = cards,
            answered = RequestLogic.answered(requests),
            pendingCount = RequestLogic.pendingCount(requests),
        )
    }.stateIn(viewModelScope, SharingStarted.WhileSubscribed(STOP_TIMEOUT_MS), RequestsUiState())

    private val failureChannel = Channel<RequestFailure>(Channel.BUFFERED)
    val failures = failureChannel.receiveAsFlow()

    /** The person opened a collapsed card: it expands and the one that was open collapses. */
    fun expand(offerId: String) {
        chosen.value = offerId
    }

    /** The box "Keep them for ... only" of a card. Ticking has an effect only for a request whose sender suggested a keep time. */
    fun setKeep(offerId: String, keep: Boolean) {
        kept.update { if (keep) it + offerId else it - offerId }
    }

    /**
     * Accepts: the files become an ordinary item of this person's space. With [keep] false, which is the default, the item never expires; the
     * sender's suggestion is applied only when the box was ticked and the sender suggested one.
     */
    fun accept(offerId: String) {
        val card = latestOpen.firstOrNull { it.request.offerId == offerId } ?: return
        if (!card.canAccept) return
        // Already false for a request with no suggestion, and for one the person did not tick: the default is no expiry.
        act(offerId) { core.accept(offerId, card.keep) }
    }

    /** Refuses: the sender reads "not accepted" and nothing else. */
    fun refuse(offerId: String) = act(offerId) { core.refuse(offerId) }

    /**
     * Refuses the request, then blocks its sender (removes the contact and refuses any new exchange with it). The refusal comes first so that the
     * sender reads "not accepted" even if the block cannot reach the relay; a refusal that fails is not a reason to keep the block from going
     * through, because removing the link closes the request all the same. A block that fails is the message of the failure, and the contact is
     * then listed as blocked (the core sets the flag first): blocking again, from its page, retries.
     */
    fun block(offerId: String) {
        val card = latestOpen.firstOrNull { it.request.offerId == offerId } ?: return
        if (!card.canBlock) return
        val peer = card.request.from?.peerSpaceId ?: return
        act(offerId) {
            try {
                core.refuse(offerId)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                // Closed with the link below.
            }
            core.block(peer)
        }
    }

    /** Forgets an answered request. */
    fun dismiss(offerId: String) = act(offerId) { core.dismiss(offerId) }

    /** One call at a time per request: a second tap while the first runs does nothing. Other requests stay answerable meanwhile. */
    private fun act(offerId: String, block: suspend () -> Unit) {
        var started = false
        working.update {
            started = offerId !in it
            if (started) it + offerId else it
        }
        if (!started) return
        viewModelScope.launch {
            try {
                block()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                failureChannel.send(RequestFailure(RequestLogic.failureMessage(e)))
            } finally {
                working.update { it - offerId }
            }
        }
    }

    private companion object {
        const val STOP_TIMEOUT_MS = 5_000L
    }
}
