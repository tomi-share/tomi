package eu.shaffe.tomi.share

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import eu.shaffe.tomi.AppContainer
import eu.shaffe.tomi.core.Contact
import eu.shaffe.tomi.core.ContactException
import eu.shaffe.tomi.core.ContactFailure
import eu.shaffe.tomi.core.SendErrors
import eu.shaffe.tomi.core.TomiCore
import eu.shaffe.tomi.send.CancelOutcome
import eu.shaffe.tomi.send.ContactOfferCoordinator
import eu.shaffe.tomi.send.ContactSubmission
import eu.shaffe.tomi.send.SendCoordinator
import eu.shaffe.tomi.send.Submission
import eu.shaffe.tomi.ui.send.Recipient
import eu.shaffe.tomi.ui.send.RecipientLogic
import eu.shaffe.tomi.ui.send.RecipientRules
import eu.shaffe.tomi.ui.send.selectable
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch

sealed interface ShareUiState {
    data object Loading : ShareUiState

    /** This device has no space yet: nothing can be sent. */
    data object NotPaired : ShareUiState

    /** The undo came too late: the item already left, nothing was deleted. */
    data object TooLate : ShareUiState

    /** The undo of a send to a contact came too late: the transfer already left, and its card in Tomi withdraws it. */
    data object TooLateContact : ShareUiState

    /** The intent carried nothing usable. */
    data object NothingToShare : ShareUiState

    /**
     * Confirmation for content that looks like a secret (instead of the immediate send). It has no recipient: this path only ever goes to the
     * person's own devices. A contact is chosen in [Options].
     */
    data class Confirm(val parsed: ParsedShare, val secret: Boolean, val secretLocked: Boolean, val expiry: ExpiryChoice) : ShareUiState

    /**
     * Queued; the item really leaves after the undo window. [secretLocked]: the sending app flagged the content as sensitive, so the switch of the
     * options sheet cannot be turned off (it came from the confirmation, which had it locked).
     */
    data class Sent(val submission: Submission, val secretLocked: Boolean = false) : ShareUiState

    /** What was offered to a contact, staged; it is handed to the core after the undo window. [secret] and [secretLocked]: as in [Options]. */
    data class SentToContact(
        val submission: ContactSubmission,
        val parsed: ParsedShare,
        val expiry: ExpiryChoice,
        val recipient: Recipient.Contact,
        val secret: Boolean = false,
        val secretLocked: Boolean = false,
    ) : ShareUiState

    /**
     * Options sheet opened from the "Sent" banner. The previous send has been cancelled. The only state with a [recipient]: the quick path above
     * is "My devices", and this sheet is where a contact can be chosen. [secretLocked]: the sending app flagged the content as sensitive; as in the
     * confirmation the switch stays on. So it does while a contact is chosen when the content looks like a secret ([switchLocked]): neither ever
     * goes to a contact from here without being hidden.
     */
    data class Options(
        val parsed: ParsedShare,
        val secret: Boolean,
        val expiry: ExpiryChoice,
        val recipient: Recipient = Recipient.MyDevices,
        val secretLocked: Boolean = false,
    ) : ShareUiState {
        /** The "Hide content" switch cannot be turned off. */
        val switchLocked: Boolean get() = secretLocked || (recipient is Recipient.Contact && parsed.looksSecret)

        /** A contact would get this content hidden, whatever the switch says now: what the section goes by to say who can receive it. */
        val hiddenForContact: Boolean get() = secret || secretLocked || parsed.looksSecret
    }

    data object Failed : ShareUiState

    /** The files do not fit what the relay takes (it may be set lower than what the app offers): sending again would not help. */
    data object TooLargeForRelay : ShareUiState

    /** A send to a contact was refused before anything was staged (too large...): [failure] says why, without any name. */
    data class ContactFailed(val failure: ContactFailure) : ShareUiState
}

class ShareViewModel(
    private val core: TomiCore,
    private val ownAuthorities: OwnAuthorityCheck,
    private val sendCoordinator: SendCoordinator,
    private val contactOffers: ContactOfferCoordinator,
) : ViewModel() {

    constructor(container: AppContainer) : this(container.core, container.ownAuthorities, container.sendCoordinator, container.contactOffers)

    private val mutableState = MutableStateFlow<ShareUiState>(ShareUiState.Loading)
    val state: StateFlow<ShareUiState> = mutableState.asStateFlow()

    /** The contacts the options sheet offers: none (the section is hidden) while the relay does not offer contacts. */
    val contactChoices: StateFlow<List<Contact>> = core.contacts.selectable()
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(STOP_TIMEOUT_MS), emptyList())

    /** Names of the other devices of the space (the caption of "My devices" in the picker). */
    val deviceNames: StateFlow<List<String>> = core.devices
        .map { devices -> devices.filterNot { it.isThisDevice }.map { it.name } }
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(STOP_TIMEOUT_MS), emptyList())

    private val busyState = MutableStateFlow(false)

    /** A send is being staged or queued: "Send" does nothing (a second tap never makes a second send) and the sheets disable their button. */
    val busy: StateFlow<Boolean> = busyState.asStateFlow()

    private var started = false

    /** True once [start] ran: lets the activity detect a process-death restore, which must not send again. */
    val hasStarted: Boolean get() = started

    /**
     * [loadInput] gathers the share, including the content provider queries: it is run in the view model's scope,
     * and is expected to move blocking work off the main thread (see [ShareIntentReader.resolve]).
     */
    fun start(loadInput: suspend () -> ShareInput) {
        if (started) return
        started = true
        if (!core.isPaired.value) {
            mutableState.value = ShareUiState.NotPaired
            return
        }
        viewModelScope.launch {
            val input = try {
                loadInput()
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                mutableState.value = ShareUiState.Failed
                return@launch
            }
            val parsed = SharePayloadParser.parse(input, ownAuthorities)
            when {
                parsed.isEmpty -> mutableState.value = ShareUiState.NothingToShare
                // Secret-looking content never goes out on a single tap: ask first.
                parsed.looksSecret -> mutableState.value = ShareUiState.Confirm(
                    parsed = parsed,
                    secret = true,
                    secretLocked = input.markedSensitive,
                    expiry = ExpiryPolicy.DEFAULT,
                )
                // Immediate send with the default settings (the person's own devices, never a contact); the banner offers Undo / Options.
                else -> submit(parsed, secret = false, expiry = ExpiryPolicy.DEFAULT)
            }
        }
    }

    /**
     * What the options sheet does for its recipient and its content (null in the other states). A contact gets the whole share, as the person's
     * own devices do: the subject, the text, the link and the files. Hidden content, what the sending app flagged as sensitive and what looks like
     * a secret go to a contact hidden, or not at all. Files that were left out before this screen saw them (too many, not readable) make the
     * offer incomplete (all or nothing). The message has the size limit of an item, as for the person's own devices.
     */
    fun rulesOf(state: ShareUiState): RecipientRules? = (state as? ShareUiState.Options)?.let { options ->
        val parsed = options.parsed
        RecipientLogic.rules(
            options.recipient,
            hasText = parsed.title != null || parsed.text != null || parsed.url != null,
            hasFiles = parsed.streams.isNotEmpty(),
            secret = if (options.recipient is Recipient.Contact) options.hiddenForContact else options.secret,
            receivesHidden = RecipientLogic.receivesHidden(options.recipient, contactChoices.value),
            filesIncomplete = parsed.droppedStreams > 0,
        )
    }

    fun onSecretChange(value: Boolean) {
        when (val current = mutableState.value) {
            is ShareUiState.Confirm -> if (!current.secretLocked || value) {
                mutableState.value = current.copy(
                    secret = value,
                    expiry = ExpiryPolicy.onContentChanged(current.expiry, value, current.parsed.streams.isNotEmpty()),
                )
            }
            is ShareUiState.Options ->
                if (!current.switchLocked || value) {
                    mutableState.value = current.copy(
                        secret = value,
                        expiry = ExpiryPolicy.onContentChanged(current.expiry, value, current.parsed.streams.isNotEmpty()),
                    )
                }
            else -> Unit
        }
    }

    fun onExpiryChange(choice: ExpiryChoice) {
        when (val current = mutableState.value) {
            is ShareUiState.Confirm ->
                if (ExpiryPolicy.isAllowed(choice, current.secret, current.parsed.streams.isNotEmpty())) mutableState.value = current.copy(expiry = choice)
            is ShareUiState.Options ->
                if (choice in rulesOf(current)!!.expiryOptions) mutableState.value = current.copy(expiry = choice)
            else -> Unit
        }
    }

    /** The person chose a recipient in the options sheet. For a contact, content that looks like a secret is hidden again if it was not any more. */
    fun onRecipientChange(value: Recipient) {
        val current = mutableState.value as? ShareUiState.Options ?: return
        mutableState.value = current.copy(
            recipient = value,
            secret = if (value is Recipient.Contact) current.hiddenForContact else current.secret,
            expiry = if (value is Recipient.Contact) {
                ExpiryPolicy.onRecipientIsContact(current.expiry)
            } else {
                ExpiryPolicy.onContentChanged(current.expiry, current.secret, current.parsed.streams.isNotEmpty())
            },
        )
    }

    /** The contact "Send" has to be confirmed for first, with an authentication ([eu.shaffe.tomi.ui.send.ConfirmHiddenSend]); null when nothing is asked. */
    fun contactToConfirm(state: ShareUiState): Recipient.Contact? = (state as? ShareUiState.Options)?.let { options ->
        (options.recipient as? Recipient.Contact)?.takeIf { RecipientLogic.needsConfirmation(it, options.hiddenForContact) }
    }

    /**
     * "Send" in the confirmation or options sheet. [confirmedPeer]: the contact the person just confirmed a hidden send to, authentication included.
     * Hidden content for a contact ([contactToConfirm]) does nothing without it.
     */
    fun confirm(confirmedPeer: String? = null) {
        // A second tap while the first is still staging: one send.
        if (busyState.value) return
        when (val current = mutableState.value) {
            is ShareUiState.Confirm -> submit(current.parsed, current.secret, current.expiry, current.secretLocked)
            is ShareUiState.Options -> when (val target = current.recipient) {
                Recipient.MyDevices -> submit(current.parsed, current.secret, current.expiry, current.secretLocked)
                is Recipient.Contact -> {
                    val toConfirm = contactToConfirm(current)
                    if (rulesOf(current)!!.canSend && (toConfirm == null || toConfirm.peer == confirmedPeer)) submitToContact(current, target)
                }
            }
            else -> Unit
        }
    }

    /** Undo from the banner, or cancel from a sheet. Returns through [onDone] when the activity can close. */
    fun undo(onDone: () -> Unit) {
        val current = mutableState.value
        viewModelScope.launch {
            if (current is ShareUiState.Sent && !cancelPending(ShareUiState.TooLate) { sendCoordinator.cancel(current.submission) }) return@launch
            if (current is ShareUiState.SentToContact && !cancelPending(ShareUiState.TooLateContact) { contactOffers.cancel(current.submission) }) return@launch
            onDone()
        }
    }

    /** "Options" in the banner: cancel the queued send and edit its settings. */
    fun openOptions() {
        val current = mutableState.value
        viewModelScope.launch {
            when (current) {
                is ShareUiState.Sent -> {
                    if (!cancelPending(ShareUiState.TooLate) { sendCoordinator.cancel(current.submission) }) return@launch
                    val sub = current.submission
                    mutableState.value = ShareUiState.Options(sub.parsed, sub.secret, sub.expiry, secretLocked = current.secretLocked)
                }
                is ShareUiState.SentToContact -> {
                    if (!cancelPending(ShareUiState.TooLateContact) { contactOffers.cancel(current.submission) }) return@launch
                    mutableState.value = ShareUiState.Options(
                        current.parsed,
                        secret = current.secret,
                        expiry = current.expiry,
                        recipient = current.recipient,
                        secretLocked = current.secretLocked,
                    )
                }
                else -> Unit
            }
        }
    }

    /** Cancels a queued send; if it already left (or failed), updates state to [tooLate] / [ShareUiState.Failed]. */
    private suspend fun cancelPending(tooLate: ShareUiState, cancel: suspend () -> CancelOutcome): Boolean {
        val outcome = try {
            cancel()
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            mutableState.value = ShareUiState.Failed
            return false
        }
        if (outcome == CancelOutcome.TooLate) {
            mutableState.value = tooLate
            return false
        }
        return true
    }

    private fun submit(parsed: ParsedShare, secret: Boolean, expiry: ExpiryChoice, secretLocked: Boolean = false) {
        busyState.value = true
        viewModelScope.launch {
            try {
                mutableState.value = try {
                    ShareUiState.Sent(sendCoordinator.submit(parsed, secret, expiry), secretLocked)
                } catch (e: CancellationException) {
                    throw e
                } catch (e: Exception) {
                    // Any failure of staging or of the core (TomiCoreException, I/O, ...) ends in the "failed" card, never a crash.
                    if (SendErrors.isTooLargeForRelay(e)) ShareUiState.TooLargeForRelay else ShareUiState.Failed
                }
            } finally {
                busyState.value = false
            }
        }
    }

    /**
     * To a contact: the contact is looked up again (one removed, blocked or suspended meanwhile is never sent to: the sheet stays open on
     * "My devices"; one who cannot read hidden content any more is not sent any), then the message and the files are staged for the job that hands
     * them to the core after the undo window.
     */
    private fun submitToContact(options: ShareUiState.Options, target: Recipient.Contact) {
        busyState.value = true
        viewModelScope.launch {
            try {
                val contacts = core.contacts.selectable().first()
                val fresh = RecipientLogic.resolve(target, contacts)
                if (fresh !is Recipient.Contact) {
                    mutableState.value = options.copy(recipient = Recipient.MyDevices)
                    return@launch
                }
                val secret = options.hiddenForContact
                if (secret && !RecipientLogic.receivesHidden(fresh, contacts)) {
                    mutableState.value = ShareUiState.ContactFailed(ContactFailure.HiddenNotSupported)
                    return@launch
                }
                val sent = contactOffers.submit(
                    fresh.peer,
                    options.parsed.streams,
                    RecipientLogic.keepSecs(fresh, options.expiry),
                    message = options.parsed.contactMessage(),
                    secret = secret,
                )
                mutableState.value = ShareUiState.SentToContact(sent, options.parsed, options.expiry, fresh, secret, options.secretLocked)
            } catch (e: CancellationException) {
                throw e
            } catch (e: ContactException) {
                mutableState.value = ShareUiState.ContactFailed(e.reason)
            } catch (_: Exception) {
                mutableState.value = ShareUiState.Failed
            } finally {
                busyState.value = false
            }
        }
    }

    private companion object {
        const val STOP_TIMEOUT_MS = 5_000L
    }
}

