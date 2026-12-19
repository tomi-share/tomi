import Foundation
import Observation
import TomiKit

/// State and actions of the feed, the detail and (later) the viewers. Port of `FeedViewModel.kt`.
@MainActor
@Observable
final class FeedViewModel {
    /// What a hidden item shows is masked again by itself after this long. Shorter on the Mac, where the window stays
    /// on a desk screen (the value of the Windows app; docs/macos-app.md, A8).
    #if os(macOS)
    static let autoHideSeconds: Double = 15
    #else
    static let autoHideSeconds: Double = 30
    #endif
    static let maxQuery = 200

    let core: any TomiCore
    private let prefs: UserPrefs
    let gate: BiometricGate
    private let network: NetworkMonitor
    let feedback: FeedbackCenter

    var filter = FeedFilter.all
    private(set) var query = ""
    private(set) var preferredRenderMode: RenderMode?
    /// Hidden items currently shown in clear, with the item as it was when revealed: an "after first read" item leaves
    /// the core as soon as it is read, and stays on screen until it is hidden.
    private(set) var revealed: [String: TomiItem] = [:]
    private var hideTasks: [String: Task<Void, Never>] = [:]
    /// The one card whose archive pill is open (opening another, or scrolling, closes it).
    var openSwipeItemId: String?
    /// File to preview with Quick Look (attachments, until the viewers of PR-9).
    /// The file viewer (documents, audio, video, files Tomi cannot draw), over everything.
    var fileRequest: ViewerRequest?
    /// The image viewer over the stack, and the code screen to push (a tap on an image or a code file).
    var viewerRequest: ViewerRequest?
    var codeRequest: ViewerRequest?
    /// The relay takes "remove this file everywhere" (`TomiCore.supportsAttachmentRemoval`); the screens offer that scope
    /// only then. False until `refreshAttachmentRemovalSupport` heard the core.
    var attachmentRemovalEverywhere = false
    /// The item whose files the person is sending to a contact: the picker of the contacts shows over the stack while it is set
    /// ("Send to a contact" of the menu of a card; Android `sendingItem`).
    var contactPickerItem: TomiItem?
    /// The contact a hidden item is about to go to: the confirmation is on screen (`hiddenSendConfirmation`).
    var hiddenSendRecipient: Recipient?
    /// A hidden item and the contact tapped for it: `pickedHidden` until the picker is closed, then `hiddenSend`, the one the confirmation
    /// is about.
    @ObservationIgnored private var pickedHidden: (item: TomiItem, recipient: Recipient)?
    @ObservationIgnored private var hiddenSend: (item: TomiItem, recipient: Recipient)?

    init(core: any TomiCore, prefs: UserPrefs, gate: BiometricGate, network: NetworkMonitor, feedback: FeedbackCenter) {
        self.core = core
        self.prefs = prefs
        self.gate = gate
        self.network = network
        self.feedback = feedback
        preferredRenderMode = prefs.preferredRenderMode
    }

    // MARK: State

    var localDeviceId: String { core.state.localDevice?.id ?? "" }
    var isOnline: Bool { network.isOnline }
    var loaded: Bool { core.state.loaded }
    var revealedIds: Set<String> { Set(revealed.keys) }

    /// Items of the core plus the revealed ones that already left it, newest first.
    var allItems: [TomiItem] {
        let items = core.state.items
        let missing: [TomiItem] = revealed.isEmpty
            ? []
            : revealed.values.filter { snapshot in !items.contains { $0.id == snapshot.id } }
        if missing.isEmpty {
            var alreadySorted = true
            if items.count > 1 {
                for index in 1..<items.count where items[index - 1].createdAt < items[index].createdAt {
                    alreadySorted = false
                    break
                }
            }
            if alreadySorted { return items }
            return items.sorted { $0.createdAt > $1.createdAt }
        }
        return (items + missing).sorted { $0.createdAt > $1.createdAt }
    }

    var visibleItems: [TomiItem] { FeedFiltering.apply(allItems, filter, query) }
    var sections: FeedSections { FeedSections.split(visibleItems) }

    /// The relay offers contacts (never in the demo): "Send to a contact" is offered, the "Sent to contacts" section may show.
    var contactsAvailable: Bool { !core.isDemo && core.contacts.state.available }

    /// The contacts of the picker of an item: the ones that can be chosen.
    var contactChoices: [Contact] { core.isDemo ? [] : core.contacts.selectable }

    /// The files sent to contacts, newest first, for the "Sent to contacts" section: none while the relay does not offer contacts.
    var sentOffers: [SentOfferRow] {
        guard !core.isDemo else { return [] }
        let contacts = core.contacts.state
        return SentOffersLogic.rows(available: contacts.available, offers: contacts.outgoingOffers, contacts: contacts.contacts)
    }

    /// A contact was tapped in the picker of `item`. An ordinary item is sent (`sendItemToContact`); a hidden one is confirmed first, with
    /// the name of the contact, then authenticated, once the picker is closed (two sheets cannot be up at once).
    func pickContact(_ recipient: Recipient, for item: TomiItem) {
        contactPickerItem = nil
        guard let peer = recipient.contactPeer else { return }
        if RecipientLogic.needsConfirmation(recipient, hidden: item.secret) {
            pickedHidden = (item, recipient)
        } else {
            sendItemToContact(item, peer: peer)
        }
    }

    /// The picker is off the screen: the confirmation takes its place when a contact was tapped for a hidden item.
    func contactPickerClosed() {
        hiddenSend = pickedHidden
        pickedHidden = nil
        hiddenSendRecipient = hiddenSend?.recipient
    }

    /// The person confirmed the send to `peer` and authenticated: the hidden item chosen with that contact goes.
    func confirmHiddenSend(to peer: String) {
        guard let (item, recipient) = hiddenSend, recipient.contactPeer == peer else { return }
        hiddenSend = nil
        sendItemToContact(item, peer: peer, hiddenConfirmed: true)
    }

    /// "Send to a contact": `item` goes to `peer`, who accepts first. **A tap starts the undo window** (`ItemSendWindow`, 3 s
    /// like a send from the compose screen): the banner says "Sending…" with "Undo", and the item leaves when the window is over. The
    /// picker closes on the tap, and a second tap while one send waits does nothing (no double offer). Afterwards the person takes the
    /// transfer back with "Withdraw" on its card while the contact has not answered. The core checks everything again (a contact that
    /// cannot receive...): a refusal is a message that never names the contact, and nothing was sent. `ContactsCore.sendItem` marks the
    /// contact as used itself.
    ///
    /// A hidden item goes hidden, and only when `hiddenConfirmed` (`confirmHiddenSend`). Without it nothing happens.
    func sendItemToContact(_ item: TomiItem, peer: String, hiddenConfirmed: Bool = false) {
        contactPickerItem = nil
        if item.secret && !hiddenConfirmed { return }
        let started = itemSendWindow.start { [weak self] in
            guard let self else { return }
            do {
                _ = try await core.contacts.sendItem(peer: peer, itemId: item.id, hidden: item.secret)
                feedback.show(L10n.text("snackbar_offer_sent"))
            } catch {
                feedback.show(L10n.text(ContactMessages.key(of: error)))
            }
        }
        guard started else { return }
        feedback.show(L10n.text("snackbar_offer_sending"), actionTitle: L10n.text("action_undo")) { [weak self] in
            self?.itemSendWindow.undo()
        }
    }

    private let itemSendWindow = ItemSendWindow()

    /// "Withdraw" on a sent offer (the recipient has not answered): the files leave the relay. Confirmed by the card.
    func withdrawOffer(_ offerId: String) {
        Task {
            do {
                try await core.contacts.withdraw(offerId: offerId)
                feedback.show(L10n.text("snackbar_offer_withdrawn"))
            } catch {
                feedback.show(L10n.text(ContactMessages.key(of: error)))
            }
        }
    }

    /// "Clear" on a finished sent offer: removed from this device's list only, the recipient's copy is never touched. Confirmed by the card.
    func dismissOffer(_ offerId: String) {
        Task {
            do {
                try await core.contacts.dismissOffer(offerId: offerId)
                feedback.show(L10n.text("snackbar_offer_cleared"))
            } catch {
                feedback.show(L10n.text(ContactMessages.key(of: error)))
            }
        }
    }

    /// "Hors ligne" shows only when it matters: offline with something still queued here.
    var showsOfflineChip: Bool {
        guard !isOnline else { return false }
        let localId = localDeviceId
        let isQueued: (TomiItem) -> Bool = { item in
            item.isOutgoing(localDeviceId: localId) && item.deliveries.contains { $0.state == .queued }
        }
        let items = core.state.items
        if items.contains(where: isQueued) { return true }
        return revealed.values.contains { snapshot in
            isQueued(snapshot) && !items.contains { $0.id == snapshot.id }
        }
    }

    /// The removal of a device is not finished (its key rotation keeps failing): a calm banner on the feed and on the
    /// devices screen, until the core clears it.
    var showsRotationStalled: Bool { core.state.rotationStalled }

    /// A history transfer waits for a network that is not metered (`FeedScreen` offers to continue on this connection).
    var showsMeteredTransfer: Bool { !core.state.transfersWaitingForUnmetered.isEmpty }

    /// "Continue on this connection": every transfer that waits goes on now. A failure is not shown: the banner stays, and the
    /// person can try again.
    func continueMeteredTransfers() {
        let ids = core.state.transfersWaitingForUnmetered
        let core = self.core
        Task {
            for id in ids { try? await core.allowTransferOnMetered(id: id) }
        }
    }

    /// Tells the user, once and without blocking, about the devices the relay alone removed (the core reported them).
    /// A notice taken is gone from the state, so a second call shows nothing.
    func showRelayRevocations() {
        let notices = core.state.takeRelayRevocations()
        guard !notices.isEmpty else { return }
        feedback.show(notices.map { L10n.text($0.messageKey, $0.name) }.joined(separator: "\n"))
    }

    /// The item of the core, else the revealed one that already left it (what `allItems` holds, without sorting the feed).
    func item(id: String) -> TomiItem? { core.state.items.first { $0.id == id } ?? revealed[id] }

    func setQuery(_ value: String) {
        query = String(value.prefix(Self.maxQuery))
    }

    func setRenderMode(_ mode: RenderMode) {
        prefs.preferredRenderMode = mode
        preferredRenderMode = mode
    }

    func isRevealed(_ item: TomiItem) -> Bool { revealed[item.id] != nil }

    // MARK: Reading

    /// The user opened or tapped a card. A hidden item is only marked read once revealed or copied.
    func onCardOpened(_ item: TomiItem) {
        guard item.shouldMarkReadWhenOpened() else { return }
        Task { try? await core.markRead(id: item.id) }
    }

    /// Cards that stayed on screen (see `SeenTracker`) are read, in one decision. Never a hidden item (revealing it is
    /// the read) or an unreadable one, and the core leaves unread an item the person marked unread (`markSeen`). A
    /// failure is silent, as for a tap.
    func onItemsSeen(_ items: [TomiItem]) {
        let unread = items.filter { $0.shouldMarkReadWhenOpened() }.map(\.id)
        if unread.isEmpty { return }
        Task { try? await core.markSeen(ids: unread) }
    }

    /// "Mark as unread" / "Mark as read" of the menu of a card: on every device.
    func toggleRead(_ item: TomiItem) {
        Task {
            do {
                if item.read { try await core.markUnread(id: item.id) } else { try await core.markRead(id: item.id) }
            } catch {
                feedback.show(L10n.text("snackbar_action_failed"))
            }
        }
    }

    func reveal(_ item: TomiItem) {
        Task {
            switch await gate.authenticate(reason: L10n.text("biometric_title_secret")) {
            case .success:
                revealed[item.id] = item
                scheduleHide(item.id)
                if !item.read || item.readPolicy == .afterFirstRead { try? await core.consume(id: item.id) }
            case .unavailable:
                feedback.show(L10n.text("toast_biometric_unavailable"))
            case .cancelled, .failed:
                break
            }
        }
    }

    func hide(_ itemId: String) {
        hideTasks.removeValue(forKey: itemId)?.cancel()
        revealed.removeValue(forKey: itemId)
    }

    /// Hides everything: the app leaves the screen.
    func hideAll() {
        hideTasks.values.forEach { $0.cancel() }
        hideTasks.removeAll()
        revealed.removeAll()
    }

    private func scheduleHide(_ itemId: String) {
        hideTasks[itemId]?.cancel()
        hideTasks[itemId] = Task { [weak self] in
            try? await Task.sleep(for: .seconds(Self.autoHideSeconds))
            guard !Task.isCancelled else { return }
            self?.hide(itemId)
        }
    }

    // MARK: Copy, share

    /// Copies exactly what the card shows. A hidden item needs authentication first (unless revealed).
    func copy(_ item: TomiItem, mode: RenderMode? = nil) {
        Task {
            if item.secret && !isRevealed(item) {
                switch await gate.authenticate(reason: L10n.text("biometric_title_copy_secret")) {
                case .success: break
                case .unavailable:
                    feedback.show(L10n.text("toast_biometric_unavailable"))
                    return
                case .cancelled, .failed: return
                }
            }
            let plain: String
            var html: String?
            if let text = item.text {
                let content = RenderModes.copyContent(text, mode: mode ?? RenderModes.resolve(text, preferred: preferredRenderMode))
                plain = content.plain
                html = content.html
            } else if let url = item.url {
                plain = url
            } else {
                return
            }
            SensitiveClipboard.copy(plain: plain, html: html, sensitive: item.secret)
            if !item.read || item.readPolicy == .afterFirstRead { try? await core.consume(id: item.id) }
            feedback.show(L10n.text(item.secret ? "snackbar_copied_secret" : "ios_snackbar_copied"))
        }
    }

    /// Copies only the link of a composite item.
    func copyLink(_ item: TomiItem) {
        // Never a hidden item's link in clear on a single tap (Android L2): "Copier" goes through the gate.
        guard !item.secret, let url = item.url else { return }
        SensitiveClipboard.copy(plain: url, sensitive: false)
        feedback.show(L10n.text("ios_snackbar_copied"))
    }

    func share(_ item: TomiItem) {
        // Like its files: a hidden item's text is not handed to the share sheet (which shows it above every cover of the
        // app) while the screen is shared or recorded.
        guard mayShareNow(item) else { return }
        Task {
            let outcome = await ItemSharing.prepare(item) {
                await self.gate.authenticate(reason: L10n.text("biometric_title_share"))
            }
            switch outcome {
            case let .ready(payload):
                // Again after the prompt: the capture may have started meanwhile.
                guard mayShareNow(item) else { return }
                let opened = SystemShare.present(text: payload.text, subject: payload.subject, sensitive: item.secret)
                if opened && (!item.read || item.readPolicy == .afterFirstRead) { try? await core.consume(id: item.id) }
            case .nothingToShare:
                feedback.show(L10n.text("snackbar_nothing_to_share"))
            case .biometricUnavailable:
                feedback.show(L10n.text("toast_biometric_unavailable"))
            case .notAuthenticated:
                break
            }
        }
    }

    // MARK: Pin, archive, delete

    func togglePin(_ item: TomiItem) {
        Task {
            do {
                if item.pinned { try await core.unpin(id: item.id) } else { try await core.pin(id: item.id) }
            } catch {
                feedback.show(L10n.text("snackbar_pin_failed"))
            }
        }
    }

    /// Pins or unpins (the swipe to the right), then offers "Annuler": the card changed section, so the banner tells where
    /// it went. Never marks the item read.
    func applyPinAction(_ item: TomiItem, _ action: PinAction) {
        if openSwipeItemId == item.id { openSwipeItemId = nil }
        Task {
            do {
                try await ArchiveSwipe.perform(core, action, itemId: item.id)
                feedback.show(
                    L10n.text(action == .pin ? "snackbar_pinned" : "snackbar_unpinned"),
                    actionTitle: L10n.text("action_undo")
                ) { self.undoPin(action, itemId: item.id) }
            } catch {
                feedback.show(L10n.text("snackbar_pin_failed"))
            }
        }
    }

    /// "Annuler" of the pin banner: the inverse call on the core.
    private func undoPin(_ action: PinAction, itemId: String) {
        Task {
            do {
                try await ArchiveSwipe.perform(core, action.inverse, itemId: itemId)
            } catch {
                feedback.show(L10n.text("snackbar_pin_failed"))
            }
        }
    }

    /// Archives or brings back (swipe and menu), then offers "Annuler". Never marks the item read.
    func applyArchiveAction(_ item: TomiItem, _ action: ArchiveAction? = nil) {
        let action = action ?? ArchiveSwipe.menuAction(item)
        if action == .archive { hide(item.id) }
        if openSwipeItemId == item.id { openSwipeItemId = nil }
        Task {
            do {
                try await ArchiveSwipe.perform(core, action, itemId: item.id)
                let wasPinned = item.pinned
                feedback.show(
                    L10n.text(action == .archive ? "snackbar_archived" : "snackbar_unarchived"),
                    actionTitle: L10n.text("action_undo")
                ) { self.undoArchive(action, itemId: item.id, wasPinned: wasPinned) }
            } catch {
                feedback.show(L10n.text("snackbar_archive_failed"))
            }
        }
    }

    private func undoArchive(_ action: ArchiveAction, itemId: String, wasPinned: Bool) {
        Task {
            do {
                try await ArchiveSwipe.undo(core, action, itemId: itemId, wasPinned: wasPinned)
            } catch {
                feedback.show(L10n.text("snackbar_archive_failed"))
            }
        }
    }

    func deleteLocal(_ item: TomiItem) {
        hide(item.id)
        Task {
            // "Supprimé" only once it is (Android `FeedEvent.ActionFailed`).
            do {
                try await core.deleteLocal(id: item.id)
                feedback.show(L10n.text("snackbar_deleted_local"))
            } catch {
                feedback.show(L10n.text("snackbar_action_failed"))
            }
        }
    }

    func deleteEverywhere(_ item: TomiItem) {
        hide(item.id)
        Task {
            do {
                try await core.deleteEverywhere(id: item.id)
                feedback.show(L10n.text("snackbar_deleted_everywhere"))
            } catch {
                feedback.show(L10n.text("snackbar_action_failed"))
            }
        }
    }

    // MARK: Attachments

    /// Opens attachment `index` of `item` in the file viewer (files other than images and code). A hidden item's file
    /// is never drawn there (Quick Look and the player draw out of reach of the capture shield): the viewer offers to
    /// share it behind the gate.
    func openAttachment(_ item: TomiItem, index: Int) {
        guard item.attachments.indices.contains(index) else { return }
        if !item.secret { onCardOpened(item) }
        viewerRequest = nil
        fileRequest = ViewerRequest(itemId: item.id, attachmentIndex: index)
    }

    // MARK: Demo

    func simulateIncoming(_ kind: SimulatedIncoming) {
        Task { try? await core.simulateIncoming(kind) }
    }
}
