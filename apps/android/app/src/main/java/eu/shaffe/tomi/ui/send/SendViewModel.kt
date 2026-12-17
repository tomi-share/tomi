package eu.shaffe.tomi.ui.send

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import eu.shaffe.tomi.AppContainer
import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.Contact
import eu.shaffe.tomi.core.ContactException
import eu.shaffe.tomi.core.ContactFailure
import eu.shaffe.tomi.core.SendErrors
import eu.shaffe.tomi.core.TomiCore
import eu.shaffe.tomi.deeplink.DeepLink
import eu.shaffe.tomi.send.CancelOutcome
import eu.shaffe.tomi.send.ContactOfferCoordinator
import eu.shaffe.tomi.send.ContactSubmission
import eu.shaffe.tomi.send.NothingLeftToSend
import eu.shaffe.tomi.send.SendCoordinator
import eu.shaffe.tomi.send.Submission
import eu.shaffe.tomi.share.ExpiryChoice
import eu.shaffe.tomi.share.ExpiryPolicy
import eu.shaffe.tomi.share.OwnAuthorityCheck
import eu.shaffe.tomi.share.ParsedShare
import eu.shaffe.tomi.share.SecretDetector
import eu.shaffe.tomi.share.SharePayloadParser
import eu.shaffe.tomi.share.ShareInput
import eu.shaffe.tomi.share.SharedStream
import eu.shaffe.tomi.share.StreamPolicy
import eu.shaffe.tomi.ui.contacts.ContactMessages
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

/** Why the "secret" switch is on, shown under it. */
enum class SecretHint { None, SourceSensitive, Heuristic }

/**
 * State of the compose screen. The clipboard is read only by [onPasted], which the screen calls from the
 * click handler of the "Paste" button.
 *
 * The recipient is the person's own devices until they choose a contact, and it is never restored from anywhere: a new draft always starts on
 * [Recipient.MyDevices]. A contact gets what the person's devices get (title, text, link, files). Hidden content goes to one hidden, after a
 * confirmation and an authentication, or not at all ([RecipientLogic], [send]); the core checks the same.
 */
class SendViewModel(
    private val core: TomiCore,
    private val ownAuthorities: OwnAuthorityCheck,
    private val sendCoordinator: SendCoordinator,
    private val contactOffers: ContactOfferCoordinator,
) : ViewModel() {

    constructor(container: AppContainer) : this(container.core, container.ownAuthorities, container.sendCoordinator, container.contactOffers)

    var title by mutableStateOf("")
        private set
    var text by mutableStateOf("")
        private set
    var secret by mutableStateOf(false)
        private set
    var secretLocked by mutableStateOf(false)
        private set
    var secretHint by mutableStateOf(SecretHint.None)
        private set
    var expiry by mutableStateOf(ExpiryPolicy.DEFAULT)
        private set
    var submission by mutableStateOf<Submission?>(null)
        private set

    /**
     * One-shot: an item was just sent, the compose screen hands over to the feed (where the item shows up, with the
     * "Sent / Undo" banner). Consumed by the screen with [consumeLeaveAfterSend].
     */
    var leaveAfterSend by mutableStateOf(false)
        private set

    /** Files chosen with "Attach"; copied to private storage only when the item is sent. */
    var attachments by mutableStateOf<List<SharedStream>>(emptyList())
        private set

    /** Who the draft goes to. [Recipient.MyDevices] on every start; changed only by the person ([onRecipientChange]). */
    var recipient by mutableStateOf<Recipient>(Recipient.MyDevices)
        private set

    /** What the form does for the recipient and the draft (the section's hint, the switch, the expiry chips, Send). */
    val recipientRules: RecipientRules
        get() = RecipientLogic.rules(
            recipient,
            hasText = title.isNotBlank() || text.isNotBlank(),
            hasFiles = attachments.isNotEmpty(),
            secret = secret,
            receivesHidden = RecipientLogic.receivesHidden(recipient, contactChoices.value),
        )

    /** The contact "Send" has to be confirmed for first, with an authentication ([ConfirmHiddenSend]); null when nothing is asked. */
    val contactToConfirm: Recipient.Contact?
        get() = (recipient as? Recipient.Contact)?.takeIf { RecipientLogic.needsConfirmation(it, secret) }

    /** The contacts the "Recipient" section offers: none (the section is hidden) while the relay does not offer contacts. */
    val contactChoices: StateFlow<List<Contact>> = core.contacts.selectable()
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(STOP_TIMEOUT_MS), emptyList())

    /** Names of the other devices of the space ("To PC-Bureau and PC-Maison"). */
    val recipients: StateFlow<List<String>> = core.devices
        .map { devices -> devices.filterNot { it.isThisDevice }.map { it.name } }
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(STOP_TIMEOUT_MS), emptyList())

    /** Transient message (string resource id), consumed by the screen. */
    var notice by mutableStateOf<Int?>(null)
        private set

    private var pastedHtml: String? = null

    /** Observed: [canSend] reads it, and the button must show that a send is being prepared (files are copied first). */
    private var sending by mutableStateOf(false)

    /**
     * Files that could not be kept (their number), told once by the screen: when nothing else was left to send, or when more
     * files were attached than one item holds.
     */
    var skippedNotice by mutableStateOf<Int?>(null)
        private set

    /** What was just sent to a contact, while its undo window runs (null for a send to the person's own devices). */
    private var contactSubmission: ContactSubmission? = null

    /** What was just sent, for "Undo": dropped by itself at the end of the undo window, whatever the screen does. */
    private val undoCopy = UndoCopy<Snapshot>(viewModelScope)

    private class Snapshot(
        val title: String,
        val text: String,
        val html: String?,
        val streams: List<SharedStream>,
        val secret: Boolean,
        val locked: Boolean,
        val hint: SecretHint,
        val expiry: ExpiryChoice,
        val recipient: Recipient,
    )

    /**
     * `tomi-share://send` pre-fill: only fills the fields, never sends. A draft in progress is kept: the link is appended to it
     * ([DeepLinkPrefill]), and the draft stays as it is (secret switch, attachments, expiry included).
     */
    fun prefill(link: DeepLink.Send) {
        val merged = DeepLinkPrefill.apply(title, text, attachments.isNotEmpty(), link)
        if (merged.keepsDraft) {
            // A draft in progress is never reset: not even when the link adds nothing (secret switch, attachments and expiry stay).
            if (merged.appended) {
                title = merged.title
                text = merged.text
                pastedHtml = null
                notice = R.string.notice_link_appended_to_draft
            }
            return
        }
        submission = null
        contactSubmission = null
        undoCopy.clear()
        title = merged.title
        attachments = emptyList()
        text = merged.text
        pastedHtml = null
        // A new draft starts on the person's own devices, whoever the previous one was for.
        recipient = Recipient.MyDevices
        resetSecret()
        notice = if (link.droppedParameters) R.string.notice_params_dropped else null
    }

    fun onTitleChange(value: String) {
        title = value.take(SharePayloadParser.MAX_TITLE)
    }

    fun onTextChange(value: String) {
        text = value.take(SharePayloadParser.MAX_TEXT)
        pastedHtml = null
        // An emptied field takes back what a paste decided (the lock of a sensitive copy, the "looks like a secret" hint). Not a
        // choice of the user: "Hide content" switched on by hand must survive a typo erased, or the value typed again would be
        // shown and sent in clear.
        if (text.isEmpty() && (secretLocked || secretHint != SecretHint.None)) resetSecret()
    }

    fun onSecretChange(value: Boolean) {
        if (secretLocked && !value) return
        secret = value
        expiry = ExpiryPolicy.onContentChanged(expiry, value, attachments.isNotEmpty())
        if (!value) secretHint = SecretHint.None
    }

    fun onExpiryChange(choice: ExpiryChoice) {
        if (choice in recipientRules.expiryOptions) expiry = choice
    }

    /**
     * The person chose a recipient in the section. The expiry that a contact is never offered ("After reading") falls back to "Never". Whether the
     * contact can receive (hidden content included) is checked again when sending.
     */
    fun onRecipientChange(value: Recipient) {
        recipient = value
        expiry = if (value is Recipient.Contact) ExpiryPolicy.onRecipientIsContact(expiry) else ExpiryPolicy.onContentChanged(expiry, secret, attachments.isNotEmpty())
    }

    /**
     * "Send" on a contact's sheet: [contact] is chosen as if the person had picked it in the section, and a draft in progress is kept as it is
     * (only the recipient changes, with the expiry rules of [onRecipientChange]). When the draft is hidden and the contact's Tomi cannot read it, the
     * section says so and nothing can be sent.
     */
    fun chooseContact(contact: Recipient.Contact) = onRecipientChange(contact)

    /**
     * Receives what the user just pasted by tapping "Paste".
     * [sensitive] is the clip's EXTRA_IS_SENSITIVE flag: the content is then a secret, and the switch is locked on.
     * The recipient never changes here: a contact already chosen stays, and sending then asks to confirm the hidden send ([send]).
     */
    fun onPasted(plain: String?, html: String?, sensitive: Boolean) {
        val clean = plain?.take(SharePayloadParser.MAX_TEXT)
        if (clean.isNullOrEmpty()) {
            notice = R.string.notice_paste_empty
            return
        }
        val wasEmpty = text.isBlank()
        text = if (wasEmpty) clean else (text + "\n" + clean).take(SharePayloadParser.MAX_TEXT)
        pastedHtml = if (wasEmpty) html else null
        when {
            sensitive -> {
                secret = true
                secretLocked = true
                secretHint = SecretHint.SourceSensitive
                expiry = ExpiryPolicy.onContentChanged(expiry, true, attachments.isNotEmpty())
            }
            SecretDetector.looksLikeSecret(clean) && !secret -> {
                secret = true
                secretHint = SecretHint.Heuristic
                expiry = ExpiryPolicy.onContentChanged(expiry, true, attachments.isNotEmpty())
            }
        }
    }

    fun onAttach(streams: List<SharedStream>) {
        val wanted = (attachments + streams).distinctBy { it.uri }
        attachments = wanted.take(StreamPolicy.MAX_STREAMS)
        // Said at once: files that silently do not appear in the list look like a bug of the picker.
        if (wanted.size > attachments.size) skippedNotice = wanted.size - attachments.size
        // "After first read" would destroy the attached file as soon as it is consulted: it is not offered with a file.
        expiry = ExpiryPolicy.onContentChanged(expiry, secret, attachments.isNotEmpty())
    }

    fun onRemoveAttachment(index: Int) {
        attachments = attachments.filterIndexed { i, _ -> i != index }
    }

    fun consumeNotice() {
        notice = null
    }

    fun consumeSkippedNotice() {
        skippedNotice = null
    }

    fun consumeLeaveAfterSend() {
        leaveAfterSend = false
    }

    /** Something to send, and the recipient can have it as it is (a contact: see [RecipientRules.canSend]). */
    val canSend: Boolean
        get() = (title.isNotBlank() || text.isNotBlank() || attachments.isNotEmpty()) && !sending && recipientRules.canSend

    /**
     * [confirmedPeer]: the contact the person just confirmed a hidden send to, authentication included ([ConfirmHiddenSend]). Hidden content for a
     * contact ([contactToConfirm]) does nothing without it, or when the recipient is another one.
     */
    fun send(confirmedPeer: String? = null) {
        if (!canSend) return
        contactToConfirm?.let { if (it.peer != confirmedPeer) return }
        sending = true
        val target = recipient as? Recipient.Contact
        if (target != null) {
            sendToContact(target)
            return
        }
        val input = ShareInput(
            subject = title,
            text = text,
            htmlText = pastedHtml,
            streams = attachments,
            markedSensitive = secretLocked,
        )
        val parsed = SharePayloadParser.parse(input, ownAuthorities)
        if (parsed.isEmpty) {
            sending = false
            return
        }
        val current = Snapshot(title, text, pastedHtml, attachments, secret, secretLocked, secretHint, expiry, recipient)
        viewModelScope.launch {
            try {
                val sent = sendCoordinator.submit(parsed, secret, expiry)
                // `submission` first: a deadline already over expires on the spot and must be the last word on it.
                submission = sent
                // The banner is this item's now: an offer to a contact sent a moment before keeps its job, but "Undo" is no longer about it.
                contactSubmission = null
                undoCopy.keep(current, sent.deadline) { submission = null }
                title = ""
                text = ""
                pastedHtml = null
                attachments = emptyList()
                resetSecret()
                leaveAfterSend = true
            } catch (e: CancellationException) {
                throw e
            } catch (e: NothingLeftToSend) {
                // Not a failure to try again: the files are over the limit. Say which limit, keep what the user prepared.
                skippedNotice = e.skipped
            } catch (e: Exception) {
                // Any failure of staging or of the core (TomiCoreException, I/O, ...): keep what the user typed. Files the relay does not
                // take (it may be set lower than what the app offers) are told as such: trying again would not help.
                notice = if (SendErrors.isTooLargeForRelay(e)) R.string.notice_send_too_large_for_relay else R.string.notice_send_failed
            } finally {
                sending = false
            }
        }
    }

    /**
     * Sends the draft to [target]: its title, text and link as the person's own devices would get them (the same parsing: a pasted HTML flavour
     * goes as its plain text, a Markdown text as Markdown), and its files. Staged now, handed to the core by a background job after the undo
     * window ([ContactOfferCoordinator]). The
     * contact is looked up again first: one that was removed, blocked or suspended meanwhile is never sent to, and nothing goes to the person's own
     * devices instead without them knowing (the recipient goes back to "My devices" and the draft stays as it is). Hidden content for a contact who
     * cannot read it any more is not sent either, and never unhidden instead.
     */
    private fun sendToContact(target: Recipient.Contact) {
        // The same filter as the path of the person's own devices (SharePayloadParser): never a file of Tomi itself, nor a scheme that is not
        // a shared file. An offer is all or nothing: if one is refused none is sent, and the person is told.
        val streams = attachments.filter { StreamPolicy.isAcceptableUri(it.uri, ownAuthorities) }
        if (streams.size != attachments.size) {
            sending = false
            notice = ContactMessages.of(ContactFailure.FileInvalid)
            return
        }
        val parsed = SharePayloadParser.parse(
            ShareInput(subject = title, text = text, htmlText = pastedHtml, streams = streams, markedSensitive = secretLocked),
            ownAuthorities,
        )
        val message = parsed.contactMessage()
        val current = Snapshot(title, text, pastedHtml, attachments, secret, secretLocked, secretHint, expiry, target)
        val keepSecs = RecipientLogic.keepSecs(target, expiry)
        val chosen = expiry
        viewModelScope.launch {
            try {
                val contacts = core.contacts.selectable().first()
                val fresh = RecipientLogic.resolve(target, contacts)
                if (fresh !is Recipient.Contact) {
                    recipient = Recipient.MyDevices
                    notice = R.string.notice_recipient_gone
                    return@launch
                }
                if (current.secret && !RecipientLogic.receivesHidden(fresh, contacts)) {
                    notice = ContactMessages.of(ContactFailure.HiddenNotSupported)
                    return@launch
                }
                val sent = contactOffers.submit(fresh.peer, streams, keepSecs, message = message, secret = current.secret)
                contactSubmission = sent
                // `submission` first: a deadline already over expires on the spot and must be the last word on it.
                submission = Submission(sent.id, ParsedShare(parsed.title, parsed.text, parsed.url, streams, false), current.secret, chosen, 0, sent.deadline)
                undoCopy.keep(current, sent.deadline) {
                    submission = null
                    contactSubmission = null
                }
                title = ""
                text = ""
                pastedHtml = null
                attachments = emptyList()
                recipient = Recipient.MyDevices
                resetSecret()
                leaveAfterSend = true
            } catch (e: CancellationException) {
                throw e
            } catch (e: ContactException) {
                // Too large, the contact cannot receive any more...: nothing was staged, and the draft stays as it is.
                notice = ContactMessages.of(e.reason)
            } catch (_: Exception) {
                notice = R.string.notice_send_failed
            } finally {
                sending = false
            }
        }
    }

    /**
     * Cancels the pending send and gives the text back for editing, or says "too late" if the item already left
     * (the core decides, see [eu.shaffe.tomi.send.SendCoordinator.cancel]). Nothing is deleted in that case. A send to a contact is undone
     * until the end of its window only ([ContactOfferCoordinator.cancel]); after it, "Withdraw" on its card takes it back while they have not answered.
     */
    fun undo() {
        val sent = submission ?: return
        val toContact = contactSubmission
        val saved = undoCopy.value
        // At once: a second tap on "Undo" must not ask the core again (it would answer "too late" for the item the first tap
        // just cancelled, right after its text came back).
        submission = null
        viewModelScope.launch {
            val outcome = try {
                if (toContact != null) contactOffers.cancel(toContact) else sendCoordinator.cancel(sent)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                null
            }
            submission = null
            contactSubmission = null
            undoCopy.clear()
            when (outcome) {
                CancelOutcome.Cancelled -> if (saved != null) restore(saved)
                CancelOutcome.TooLate -> notice = if (toContact != null) R.string.notice_too_late_contact else R.string.notice_too_late
                null -> notice = R.string.notice_undo_failed
            }
        }
    }

    /**
     * The undo window is over: the item is on its way, and the copy of the text kept for "Undo" (a secret, maybe) is dropped.
     * The view model does this itself at the deadline ([UndoCopy]); the banner calls it too, which changes nothing the second time.
     */
    fun onBannerTimeout() {
        submission = null
        contactSubmission = null
        undoCopy.clear()
    }

    override fun onCleared() {
        undoCopy.clear()
    }

    private fun restore(saved: Snapshot) {
        title = saved.title
        text = saved.text
        pastedHtml = saved.html
        attachments = saved.streams
        secret = saved.secret
        secretLocked = saved.locked
        secretHint = saved.hint
        expiry = saved.expiry
        // The draft as it was, the contact included: chosen a moment ago by the person, in this same session, and visible on the screen.
        recipient = saved.recipient
    }

    private fun resetSecret() {
        secret = false
        secretLocked = false
        secretHint = SecretHint.None
        expiry = ExpiryPolicy.DEFAULT
    }

    private companion object {
        const val STOP_TIMEOUT_MS = 5_000L
    }
}
