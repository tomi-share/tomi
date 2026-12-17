import Foundation
import Observation
import TomiKit
import TomiRuntime

/// Why the "Masquer le contenu" switch is on, told under it.
enum SecretHint: Equatable {
    case none
    /// The copying app marked the content as concealed (password managers): the switch is locked on.
    case sourceSensitive
    /// It looks like a password or a code (`SecretDetector`).
    case heuristic
}

/// A file chosen with "Joindre", already copied into the app (`CorePaths.picked`): the system only lends a picked file
/// for the moment of the choice.
struct PickedFile: Identifiable, Hashable {
    let id = UUID()
    let file: SharedFile
}

/// State of the send screen (Android `SendViewModel`). The clipboard is read only by the "Coller" button, which hands
/// what it got to `onPasted`. Lives as long as the app: a draft left on the screen is still there when coming back.
@MainActor
@Observable
final class SendViewModel {
    static let maxAttachments = ShareLimits.maxFiles

    private(set) var title = ""
    private(set) var text = ""
    private(set) var secret = false
    private(set) var secretLocked = false
    private(set) var secretHint = SecretHint.none
    private(set) var expiry = ExpiryPolicy.defaultChoice
    private(set) var attachments: [PickedFile] = []
    private(set) var submission: Submission?
    /// Transient message (a text key), shown by the screen then consumed.
    private(set) var notice: String?
    private(set) var sending = false
    /// "Annuler" is running: the banner's buttons are off and its end waits.
    private(set) var undoing = false
    /// One-shot: an item was just sent, the screen hands over to the feed (where the item shows up, with the
    /// "Envoyé / Annuler" banner). Consumed by the screen with `consumeLeaveAfterSend`.
    private(set) var leaveAfterSend = false
    /// What was just copied, offered in the place of the content without being typed (`ClipboardSuggestion`). Gone as
    /// soon as the draft holds something.
    private(set) var suggestion: ClipboardSuggestion?

    /// Who the draft goes to: the person's own devices until they choose a contact, and **never restored from anywhere**: a new draft
    /// always starts on `myDevices`. Hidden content goes to a contact hidden, after a confirmation and an authentication, or not at all
    /// (`RecipientLogic`, `send`); the core checks the same.
    private(set) var recipient = Recipient.myDevices

    private let core: any TomiCore
    private let coordinator: SendCoordinator
    private let contactOffers: ContactOfferCoordinator
    private let picked: PickedFiles
    private var pastedHTML: String?
    /// What was just sent to a contact, while its undo window runs (nil for a send to the person's own devices).
    private var contactSubmission: ContactSubmission?
    private var snapshot: Snapshot?
    /// Ends the undo window on the deadline, whatever the screen shows (the banner only draws it).
    private var timeout: Task<Void, Never>?

    private struct Snapshot {
        let title: String
        let text: String
        let html: String?
        let attachments: [PickedFile]
        let secret: Bool
        let locked: Bool
        let hint: SecretHint
        let expiry: ExpiryChoice
        let recipient: Recipient
    }

    init(core: any TomiCore, coordinator: SendCoordinator, contactOffers: ContactOfferCoordinator, picked: PickedFiles) {
        self.core = core
        self.coordinator = coordinator
        self.contactOffers = contactOffers
        self.picked = picked
    }

    /// The contacts the "Recipient" section offers: none (the section is hidden) while the relay does not offer contacts, and never in
    /// the demo.
    var contactChoices: [Contact] { core.isDemo ? [] : core.contacts.selectable }

    /// What the form does for the recipient and the draft (the section's hint, the expiry chips, Send).
    var recipientRules: RecipientRules {
        RecipientLogic.rules(
            recipient, hasText: !title.isBlank || !text.isBlank, hasFiles: !attachments.isEmpty, secret: secret,
            receivesHidden: RecipientLogic.receivesHidden(recipient, contacts: contactChoices)
        )
    }

    /// The contact "Send" has to be confirmed for first, with an authentication (`hiddenSendConfirmation`); nil when nothing is asked.
    var contactToConfirm: Recipient? {
        RecipientLogic.needsConfirmation(recipient, hidden: secret) ? recipient : nil
    }

    /// Names of the other devices of the space ("Vers PC-Bureau, PC-Maison").
    var recipients: [String] {
        core.state.devices.filter { !$0.isThisDevice }.map(\.name)
    }

    var hasAttachment: Bool { !attachments.isEmpty }

    /// Something to send, and the recipient can have it as it is (see `RecipientRules.canSend`).
    var canSend: Bool {
        (!title.isBlank || !text.isBlank || !attachments.isEmpty) && !sending && recipientRules.canSend
    }

    /// The form can be changed: not while the draft is being copied and handed to the core.
    var editable: Bool { !sending }

    var expiryOptions: [ExpiryChoice] { recipientRules.expiryOptions }

    /// Offers what was just copied, on an empty draft only (nil: nothing to offer).
    func offer(_ suggestion: ClipboardSuggestion?) {
        let empty = ClipboardSuggestions.canOffer(
            title: title, text: text, attachments: attachments.count, sending: sending, justSent: submission != nil
        )
        self.suggestion = empty ? suggestion : nil
    }

    func dismissSuggestion() {
        suggestion = nil
    }

    /// `tomi-share://send` pre-fill: only fills the fields, never sends. A draft in progress is kept: the link is appended
    /// to it (`DeepLinkPrefill`), and the draft stays as it is (secret switch, attachments, expiry and recipient included).
    func prefill(title: String?, url: String?, text: String?, droppedParameters: Bool) {
        suggestion = nil
        let merged = DeepLinkPrefill.apply(
            currentTitle: self.title, currentText: self.text, hasAttachments: !attachments.isEmpty, title: title, url: url, text: text
        )
        if merged.keepsDraft {
            // Never reset, not even when the link adds nothing. Not changed while it is being handed to the core either.
            guard merged.appended, editable else { return }
            self.title = merged.title
            self.text = merged.text
            pastedHTML = nil
            notice = "notice_link_appended_to_draft"
            return
        }
        dropSnapshot()
        submission = nil
        contactSubmission = nil
        // A new draft starts on the person's own devices, whoever the previous one was for.
        recipient = .myDevices
        self.title = merged.title
        removeAllAttachments()
        self.text = merged.text
        pastedHTML = nil
        resetSecret()
        notice = droppedParameters ? "notice_params_dropped" : nil
    }

    func onTitleChange(_ value: String) {
        guard editable else { return }
        // A draft is being written: what shows in the place of the content would look like part of it.
        if !value.isBlank { suggestion = nil }
        title = String(value.prefix(SharePayloadParser.maxTitle))
    }

    func onTextChange(_ value: String) {
        // Something else is written: the suggestion steps aside.
        if !value.isEmpty { suggestion = nil }
        guard editable else { return }
        text = String(value.prefix(SharePayloadParser.maxText))
        pastedHTML = nil
        // An emptied field takes back what a paste decided (the lock of a sensitive copy, the "looks like a secret" hint).
        // Not a choice of the user: "Hide content" switched on by hand must survive a typo erased, or the value typed again
        // would be shown and sent in clear. Same rule as Android (`SendViewModel.onTextChange`).
        if text.isEmpty && (secretLocked || secretHint != SecretHint.none) { resetSecret() }
    }

    func onSecretChange(_ value: Bool) {
        if secretLocked && !value { return }
        secret = value
        expiry = ExpiryPolicy.onContentChanged(current: expiry, secret: value, hasAttachment: hasAttachment)
        if !value { secretHint = .none }
    }

    func onExpiryChange(_ choice: ExpiryChoice) {
        if recipientRules.expiryOptions.contains(choice) { expiry = choice }
    }

    /// The person chose a recipient in the section. The expiry that a contact is never offered ("After reading") falls back to "Never".
    /// Whether the contact can receive (hidden content included) is checked again when sending.
    func onRecipientChange(_ value: Recipient) {
        guard editable else { return }
        recipient = value
        if case .contact = value {
            expiry = ExpiryPolicy.onRecipientIsContact(expiry)
        } else {
            expiry = ExpiryPolicy.onContentChanged(current: expiry, secret: secret, hasAttachment: hasAttachment)
        }
    }

    /// "Send" on a contact's page: `contact` is chosen as if the person had picked it in the section, and a draft in progress is kept as
    /// it is (only the recipient changes, with the expiry rules of `onRecipientChange`). When the draft is hidden and the contact's Tomi
    /// cannot read it, the section says so and nothing can be sent (Android `SendViewModel.chooseContact`).
    func chooseContact(_ contact: Recipient) {
        onRecipientChange(contact)
    }

    /// What the user just pasted with "Coller". `concealed`: the copying app marked it as such (password managers):
    /// the content is then hidden, and the switch locked on. The recipient never changes here: a contact already chosen stays, and
    /// sending then asks to confirm the hidden send (`send`).
    func onPasted(plain: String?, html: String?, concealed: Bool) {
        guard editable else { return }
        suggestion = nil
        guard let clean = plain.map({ String($0.prefix(SharePayloadParser.maxText)) }), !clean.isEmpty else {
            notice = "notice_paste_empty"
            return
        }
        let wasEmpty = text.isBlank
        text = wasEmpty ? clean : String((text + "\n" + clean).prefix(SharePayloadParser.maxText))
        pastedHTML = wasEmpty ? html : nil
        if concealed {
            secret = true
            secretLocked = true
            secretHint = .sourceSensitive
            expiry = ExpiryPolicy.onContentChanged(current: expiry, secret: true, hasAttachment: hasAttachment)
        } else if SecretDetector.looksLikeSecret(clean) && !secret {
            secret = true
            secretHint = .heuristic
            expiry = ExpiryPolicy.onContentChanged(current: expiry, secret: true, hasAttachment: hasAttachment)
        }
    }

    func onAttach(_ files: [SharedFile], skipped: Int = 0) {
        guard editable else {
            files.forEach { picked.delete($0) }
            return
        }
        suggestion = nil
        let room = Self.maxAttachments - attachments.count
        let added = files.prefix(max(room, 0)).map { PickedFile(file: $0) }
        files.dropFirst(max(room, 0)).forEach { picked.delete($0) }
        attachments += added
        // "Après lecture" would destroy the attached file as soon as it is opened: not offered with a file.
        expiry = ExpiryPolicy.onContentChanged(current: expiry, secret: secret, hasAttachment: hasAttachment)
        if skipped > 0 || files.count > added.count { notice = "ios_notice_files_skipped" }
    }

    func onRemoveAttachment(_ id: PickedFile.ID) {
        guard editable, let index = attachments.firstIndex(where: { $0.id == id }) else { return }
        picked.delete(attachments.remove(at: index).file)
    }

    func consumeNotice() {
        notice = nil
    }

    func consumeLeaveAfterSend() {
        leaveAfterSend = false
    }

    /// The screen shows: a send that ended while it was not on screen does not close it.
    func screenAppeared() {
        leaveAfterSend = false
    }

    /// `confirmedPeer`: the contact the person just confirmed a hidden send to, authentication included (`hiddenSendConfirmation`).
    /// Hidden content for a contact (`contactToConfirm`) does nothing without it, or when the recipient is another one.
    func send(confirmedPeer: String? = nil) async {
        guard canSend else { return }
        if let asked = contactToConfirm, asked.contactPeer != confirmedPeer { return }
        sending = true
        defer { sending = false }
        if case let .contact(peer, _) = recipient {
            await sendToContact(peer: peer)
            return
        }
        let input = ShareInput(
            subject: title, text: text, htmlText: pastedHTML,
            files: attachments.map(\.file), markedSensitive: secretLocked
        )
        let parsed = SharePayloadParser.parse(input)
        guard !parsed.isEmpty else { return }
        let current = Snapshot(
            title: title, text: text, html: pastedHTML, attachments: attachments,
            secret: secret, locked: secretLocked, hint: secretHint, expiry: expiry, recipient: recipient
        )
        do {
            let sent = try await coordinator.submit(parsed, secret: secret, expiry: expiry)
            dropSnapshot()
            snapshot = current
            submission = sent
            // The banner is this item's now: an offer to a contact sent a moment before keeps its job, but "Undo" is no longer about it.
            contactSubmission = nil
            startTimeout(sent)
            title = ""
            text = ""
            pastedHTML = nil
            attachments = []
            resetSecret()
            leaveAfterSend = true
        } catch {
            // Any failure of the copy or of the core: what the user typed stays. Files the relay does not take (it may be set lower than
            // what the app offers) are told as such: sending again would not help.
            notice = TomiCoreError.isTooLargeForRelay(error) ? "notice_send_too_large_for_relay" : "notice_send_failed"
        }
    }

    /// Sends the draft to a contact (its title, its text, its link and its files, parsed as for the person's own devices; an HTML flavour
    /// goes as its plain text): staged now, handed to the core by a job after the undo window (`ContactOfferCoordinator`). The
    /// contact is looked up again first: one that was removed, blocked or suspended meanwhile is never sent to, and nothing goes to the
    /// person's own devices instead without them knowing (the recipient goes back to "My devices" and the draft stays as it is). Hidden
    /// content for a contact who cannot read it any more is not sent either, and never unhidden instead. An offer is all or nothing: a
    /// failure leaves nothing staged and the draft as it was.
    ///
    /// Every file of the draft is a copy inside the app (`PickedFiles`): there is no content URI of another app to refuse here (Android's
    /// `StreamPolicy.isAcceptableUri`); a file that cannot be read is `ContactFailure.fileInvalid`.
    private func sendToContact(peer: String) async {
        let files = attachments.map(\.file)
        let parsed = SharePayloadParser.parse(
            ShareInput(subject: title, text: text, htmlText: pastedHTML, files: files, markedSensitive: secretLocked)
        )
        let message = parsed.contactMessage
        let current = Snapshot(
            title: title, text: text, html: pastedHTML, attachments: attachments,
            secret: secret, locked: secretLocked, hint: secretHint, expiry: expiry, recipient: recipient
        )
        let keepSecs = RecipientLogic.keepSecs(recipient, expiry: expiry)
        let chosen = expiry
        let contacts = core.contacts.selectable
        let fresh = RecipientLogic.resolve(recipient, contacts: contacts)
        guard case let .contact(freshPeer, _) = fresh, freshPeer == peer else {
            recipient = .myDevices
            notice = "notice_recipient_gone"
            return
        }
        guard !current.secret || RecipientLogic.receivesHidden(fresh, contacts: contacts) else {
            notice = ContactMessages.key(of: ContactFailure.hiddenNotSupported)
            return
        }
        do {
            let sent = try await contactOffers.submit(peer: freshPeer, files: files, keepSecs: keepSecs, message: message, secret: current.secret)
            dropSnapshot()
            snapshot = current
            contactSubmission = sent
            // The banner and the job share the deadline: what the banner draws is what the job waits for.
            let banner = Submission(
                id: sent.id,
                parsed: ParsedShare(title: parsed.title, text: parsed.text, url: parsed.url, files: files, looksSecret: false),
                secret: current.secret, expiry: chosen, skippedFiles: 0, deadline: sent.deadline
            )
            submission = banner
            startTimeout(banner)
            title = ""
            text = ""
            pastedHTML = nil
            attachments = []
            recipient = .myDevices
            resetSecret()
            leaveAfterSend = true
        } catch let failure as ContactFailure {
            // Too large, a file that cannot be read...: nothing was staged, and the draft stays as it is.
            notice = ContactMessages.key(of: failure)
        } catch {
            notice = "notice_send_failed"
        }
    }

    /// "Annuler" (and "Options"): cancels the send and gives the draft back, or says it is too late if the item already
    /// left (the core decides). Nothing is deleted then. Runs once: a second touch, or the end of the window meanwhile,
    /// does nothing. A send to a contact is undone until the end of its window only (`ContactOfferCoordinator.cancel`); after it,
    /// "Withdraw" on its card takes it back while they have not answered.
    func undo() async {
        guard !undoing, let sent = submission else { return }
        undoing = true
        timeout?.cancel()
        let saved = snapshot
        snapshot = nil
        let toContact = contactSubmission
        let outcome: CancelOutcome?
        if let toContact {
            outcome = contactOffers.cancel(toContact) == .cancelled ? .cancelled : .tooLate
        } else {
            outcome = try? await coordinator.cancel(sent)
        }
        submission = nil
        contactSubmission = nil
        undoing = false
        switch outcome {
        case .cancelled:
            if let saved { restore(saved) }
        case .tooLate:
            saved.map(deleteFiles)
            notice = toContact != nil ? "notice_too_late_contact" : "notice_too_late"
        case nil:
            saved.map(deleteFiles)
            notice = "notice_undo_failed"
        }
    }

    /// The undo window is over: the item is on its way, and the copy kept for "Annuler" (a secret, maybe) is dropped.
    func onBannerTimeout() {
        guard !undoing else { return }
        timeout?.cancel()
        submission = nil
        contactSubmission = nil
        dropSnapshot()
    }

    private func startTimeout(_ sent: Submission) {
        timeout?.cancel()
        timeout = Task { [weak self] in
            let remaining = sent.deadline.remainingMs(MonotonicClock.nowMs())
            try? await Task.sleep(for: .milliseconds(remaining))
            guard !Task.isCancelled, let self, self.submission?.id == sent.id else { return }
            self.onBannerTimeout()
        }
    }

    /// The draft comes back in place of whatever was started meanwhile (its chosen files are dropped).
    private func restore(_ saved: Snapshot) {
        let kept = Set(saved.attachments.map(\.id))
        attachments.filter { !kept.contains($0.id) }.forEach { picked.delete($0.file) }
        title = saved.title
        text = saved.text
        pastedHTML = saved.html
        attachments = saved.attachments
        secret = saved.secret
        secretLocked = saved.locked
        secretHint = saved.hint
        expiry = saved.expiry
        // The draft as it was, the contact included: chosen a moment ago by the person, in this same session, and visible on the screen.
        recipient = saved.recipient
    }

    private func resetSecret() {
        secret = false
        secretLocked = false
        secretHint = .none
        expiry = ExpiryPolicy.defaultChoice
    }

    private func removeAllAttachments() {
        attachments.forEach { picked.delete($0.file) }
        attachments = []
    }

    private func dropSnapshot() {
        snapshot.map(deleteFiles)
        snapshot = nil
    }

    private func deleteFiles(_ saved: Snapshot) {
        saved.attachments.forEach { picked.delete($0.file) }
    }
}
