package eu.shaffe.tomi.ui.contacts

import androidx.annotation.StringRes
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import eu.shaffe.tomi.core.Contact
import eu.shaffe.tomi.core.ContactsCore
import eu.shaffe.tomi.core.OutgoingOffer
import eu.shaffe.tomi.core.safeCore
import eu.shaffe.tomi.ui.send.RecipientLogic
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch

/** What the sheet of one contact shows. */
data class ContactSheetState(
    /** False until the core has answered once. */
    val loaded: Boolean = false,
    /** The contact; null once it is gone (removed here or on another device of this person). */
    val contact: Contact? = null,
    /** The offers sent to this contact, newest first. */
    val offers: List<OutgoingOffer> = emptyList(),
    /** An action that talks to the relay is running: the buttons wait. */
    val busy: Boolean = false,
    /** The contact was there and is not any more: the sheet has nothing left to show. A contact that never was there is not "gone". */
    val gone: Boolean = false,
    /**
     * The "Send" button is shown: the picker of the send screen would let this contact be chosen right now (the relay offers contacts and the
     * link works, [RecipientLogic.canChoose]).
     */
    val canSend: Boolean = false,
)

/** What the sheet tells the person after an action that did not go through. */
data class ContactSheetFailure(@StringRes val message: Int)

/**
 * The sheet of one contact ([peer] is its space id: an identifier, never printed). It reads the contact and the offers sent to it from the
 * core, and runs every action of the sheet. A failed action is a message ([ContactMessages]), never a crash. Nothing here logs a name.
 */
class ContactSheetViewModel(private val core: ContactsCore, private val peer: String) : ViewModel() {
    private val busy = MutableStateFlow(false)

    /** Whether the contact was listed at least once: only then does its absence mean that it was removed. */
    private var wasPresent = false

    val uiState: StateFlow<ContactSheetState> = combine(core.contacts, core.available, core.outgoingOffers, busy) { contacts, offered, offers, busy ->
        val contact = contacts.firstOrNull { it.peerSpaceId == peer }
        if (contact != null) wasPresent = true
        ContactSheetState(
            loaded = true,
            contact = contact,
            offers = offers.filter { it.peerSpaceId == peer },
            busy = busy,
            gone = wasPresent && contact == null,
            canSend = contact != null && RecipientLogic.canChoose(contact, offered),
        )
    }.stateIn(viewModelScope, SharingStarted.WhileSubscribed(STOP_TIMEOUT_MS), ContactSheetState())

    private val failureChannel = Channel<ContactSheetFailure>(Channel.BUFFERED)
    val failures = failureChannel.receiveAsFlow()

    init {
        // The device set of this contact may have changed (it decides who can receive files): read it again. Silent, like the list.
        viewModelScope.launch { safeCore { core.refreshDevices(peer) } }
    }

    fun rename(name: String) {
        val petname = PetnameInput.submitted(name) ?: return
        act { core.rename(peer, petname) }
    }

    fun setFavourite(favourite: Boolean) = act { core.setFavourite(peer, favourite) }

    /** Closes the link at the relay (needs the network). The sheet goes away by itself when the core no longer lists the contact. */
    fun remove() = act { core.remove(peer) }

    /**
     * Removes the contact and refuses any new exchange with it. The core flags the contact first: a block that cannot reach the relay fails and leaves it
     * listed as blocked, and blocking again is the retry. There is no unblock here: from this screen it could only undo a block that is half done.
     */
    fun block() = act { core.block(peer) }

    /** Takes a sent offer back, while the recipient has not answered. */
    fun withdraw(offerId: String) = act { core.withdraw(offerId) }

    /** Clears a finished sent offer from this device's list. The recipient's copy is never touched. */
    fun dismissOffer(offerId: String) = act { core.dismissOffer(offerId) }

    /** One action at a time: a second tap while the first talks to the relay does nothing. */
    private fun act(block: suspend () -> Unit) {
        if (!busy.compareAndSet(expect = false, update = true)) return
        viewModelScope.launch {
            try {
                block()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                failureChannel.send(ContactSheetFailure(ContactMessages.of(e)))
            } finally {
                busy.value = false
            }
        }
    }

    private companion object {
        const val STOP_TIMEOUT_MS = 5_000L
    }
}
