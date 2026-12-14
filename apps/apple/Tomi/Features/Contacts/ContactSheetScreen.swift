import SwiftUI
import TomiDesign
import TomiKit

/// What the person asked to confirm before it is done: both end the link.
private enum PendingConfirmation: Hashable {
    case remove
    case block
}

/// The page of one contact (Android `ContactSheetScreen`): who they are and how the link was verified, the safety code behind "Show",
/// favourite, rename, the files sent to them, and the two ways to end the link (remove, block). The contact's devices are not listed: they
/// are not this person's business. The same screen on iPhone, iPad and the Mac.
///
/// `onBack` leaves the page once the core no longer lists the contact (removed or blocked here, or removed on another device of this
/// person). `onVerifyAgain` opens the exchange that verifies the contact again; the "Verify again" button is shown only for a suspended
/// contact or one that needs verifying, and not at all while it is nil. `onSend` opens the send screen with this contact chosen; the "Send"
/// button is shown only when the picker of the send screen would let the contact be chosen (`ContactSheetState.canSend`), and not at all
/// while it is nil.
@MainActor
struct ContactSheetScreen: View {
    @State private var model: ContactSheetViewModel
    let feedback: FeedbackCenter
    let onBack: () -> Void
    var onVerifyAgain: (() -> Void)?
    var onSend: ((Recipient) -> Void)?

    @State private var codeShown = false
    @State private var renaming = false
    @State private var newName = ""
    @State private var pending: PendingConfirmation?
    @State private var openSwipe: String?
    @Environment(\.scenePhase) private var scenePhase

    init(
        contacts: any ContactsCore, peer: String, feedback: FeedbackCenter, onBack: @escaping () -> Void,
        onVerifyAgain: (() -> Void)? = nil, onSend: ((Recipient) -> Void)? = nil
    ) {
        _model = State(initialValue: ContactSheetViewModel(core: contacts, peer: peer))
        self.feedback = feedback
        self.onBack = onBack
        self.onVerifyAgain = onVerifyAgain
        self.onSend = onSend
    }

    var body: some View {
        let ui = model.ui
        ZStack(alignment: .bottom) {
            TomiColor.bg.ignoresSafeArea()
            VStack(spacing: 0) {
                if ui.busy { TomiLinearProgress().padding(.horizontal, TomiSpace.screen) }
                if let contact = ui.contact {
                    content(contact, ui)
                } else {
                    Spacer(minLength: 0)
                }
            }
            FeedbackHost(center: feedback, bottomPadding: TomiSpace.s4)
        }
        .navigationTitle(Text(verbatim: ui.contact?.petname ?? ""))
        .inlineNavigationTitle()
        .toolbar {
            if let contact = ui.contact {
                ToolbarItemGroup(placement: .tomiTrailing) {
                    Button { Task { await model.setFavourite(!contact.favourite) } } label: {
                        Image(systemName: contact.favourite ? "star.fill" : "star")
                    }
                    .barControl()
                    .disabled(ui.busy)
                    .accessibilityLabel(Text(L10n.text(contact.favourite ? "contact_favourite_remove" : "contact_favourite_add")))
                    Button {
                        newName = contact.petname
                        renaming = true
                    } label: {
                        Image(systemName: "pencil")
                    }
                    .barControl()
                    .disabled(ui.busy)
                    .accessibilityLabel(Text("contact_rename"))
                }
            }
        }
        // No capture while the 20 digits are on screen (the capture shield of every screen that shows a secret), and they are
        // hidden again as soon as the app is no longer active.
        .sensitiveScreen(codeShown)
        .onChange(of: scenePhase) { _, phase in
            if phase != .active { codeShown = false }
        }
        // The device set of this contact may have changed (it decides who can receive files): read it again, silently.
        .task { await model.refresh() }
        .onChange(of: model.failure) { _, failure in
            if let failure { feedback.show(L10n.text(failure.messageKey)) }
        }
        // The contact is gone (removed or blocked here, or removed on another device of this person): nothing left to show.
        .onChange(of: ui.gone) { _, gone in
            if gone { onBack() }
        }
        .alert(L10n.text("contact_rename"), isPresented: $renaming) {
            TextField(L10n.text("contact_name_label"), text: Binding(get: { newName }, set: { newName = PetnameInput.clamp($0) }))
            Button(L10n.text("action_cancel"), role: .cancel) {}
            Button(L10n.text("action_save")) {
                let name = newName
                Task { await model.rename(name) }
            }
            .disabled(PetnameInput.submitted(newName) == nil)
        }
        .alert(
            confirmationTitle(ui.contact?.petname ?? ""),
            isPresented: Binding(get: { pending != nil && ui.contact != nil }, set: { if !$0 { pending = nil } })
        ) {
            Button(L10n.text("action_cancel"), role: .cancel) { pending = nil }
            if let request = pending {
                Button(confirmationAction(request), role: .destructive) {
                    pending = nil
                    run(request)
                }
            }
        } message: {
            Text(verbatim: confirmationBody(ui.contact?.petname ?? ""))
        }
    }

    // MARK: Content

    private func content(_ contact: Contact, _ ui: ContactSheetState) -> some View {
        let suspended = contact.state == .suspended
        return ScrollView {
            VStack(alignment: .leading, spacing: TomiSpace.s4) {
                identity(contact)
                if let onSend, ui.canSend {
                    // The send screen, with this contact chosen as if it had been picked there (a draft in progress is kept).
                    Button {
                        onSend(.contact(peer: contact.peerSpaceId, petname: contact.petname))
                    } label: {
                        Label(L10n.text("action_send"), systemImage: TomiIcon.send.systemName)
                    }
                    .buttonStyle(.tomiPrimary)
                    .disabled(ui.busy)
                }
                if suspended || contact.needsVerification { attention(suspended: suspended) }
                safetyCode(contact)
                if !ui.offers.isEmpty {
                    sentHeader
                    ForEach(ui.offers) { offer in
                        // "Withdraw" asks first, in the card itself (the offer leaves the relay); a finished card is deleted from this device by
                        // its swipe, its context menu or its accessibility action.
                        SentOfferCard(
                            offer: offer, recipientName: contact.petname, showRecipient: false, busy: ui.busy,
                            onWithdraw: { id in Task { await model.withdraw(id) } },
                            onDismiss: { id in Task { await model.dismissOffer(id) } },
                            openSwipe: $openSwipe
                        )
                    }
                }
                endLink(contact, busy: ui.busy)
            }
            .padding(.horizontal, TomiSpace.screen)
            .padding(.top, TomiSpace.s2)
            .padding(.bottom, TomiSpace.s6)
            .frame(maxWidth: TomiLayout.readableWidth, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
    }

    private func identity(_ contact: Contact) -> some View {
        HStack(spacing: TomiSpace.s4) {
            ContactAvatar(name: contact.petname, size: 56)
            VStack(alignment: .leading, spacing: TomiSpace.s2) {
                // What the contact says they are called: nothing verifies it, so it is shown as a claim and only when it adds something.
                if ContactListLogic.fold(contact.presentedName.trimmingCharacters(in: .whitespacesAndNewlines))
                    != ContactListLogic.fold(contact.petname.trimmingCharacters(in: .whitespacesAndNewlines)),
                    !contact.presentedName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    Text(verbatim: L10n.text("contact_presents_as", contact.presentedName))
                        .tomiText(.body)
                        .foregroundStyle(TomiColor.textMuted)
                }
                if let level = contact.level { LevelBadge(level: level) }
            }
        }
        .accessibilityElement(children: .combine)
    }

    private func attention(suspended: Bool) -> some View {
        VStack(alignment: .leading, spacing: TomiSpace.s3) {
            HStack(spacing: TomiSpace.s3) {
                TomiIcon.error.image.foregroundStyle(TomiColor.error).accessibilityHidden(true)
                Text(L10n.text(suspended ? "contact_suspended_title" : "contact_needs_verification_title"))
                    .tomiText(.subtitle)
                    .foregroundStyle(TomiColor.error)
            }
            Text(L10n.text(suspended ? "contact_suspended_body" : "contact_needs_verification_body"))
                .tomiText(.body)
                .foregroundStyle(TomiColor.text)
            if let onVerifyAgain {
                Button(L10n.text("contact_verify_again"), action: onVerifyAgain).buttonStyle(.tomiPrimary)
            }
        }
        .padding(TomiSpace.s4)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(TomiColor.surface, in: RoundedRectangle(cornerRadius: TomiRadius.medium))
        .overlay(RoundedRectangle(cornerRadius: TomiRadius.medium).strokeBorder(TomiColor.error, lineWidth: 1))
        .accessibilityElement(children: .contain)
    }

    /// The 20 digits, behind "Show". Never copied, never selectable: they are compared by eye (or read aloud) with the other person.
    private func safetyCode(_ contact: Contact) -> some View {
        card {
            Text("contact_safety_code").tomiText(.subtitle).foregroundStyle(TomiColor.text)
            Text("contact_safety_code_hint").tomiText(.body).foregroundStyle(TomiColor.textMuted)
            if codeShown {
                // Five groups of four digits, two lines of at most three groups, as they are read aloud.
                Text(verbatim: SafetyCodeLayout.lines(contact.safetyCode.groups()).joined(separator: "\n"))
                    .font(.system(.title2, design: .monospaced))
                    .foregroundStyle(TomiColor.text)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            Button(L10n.text(codeShown ? "action_hide" : "action_reveal")) { codeShown.toggle() }
                .buttonStyle(.tomiSecondary)
        }
    }

    private var sentHeader: some View {
        VStack(alignment: .leading, spacing: TomiSpace.s1) {
            Text("contact_sent_title").tomiText(.subtitle).foregroundStyle(TomiColor.text)
            Text("contact_sent_hint").tomiText(.caption).foregroundStyle(TomiColor.textMuted)
        }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }

    private func endLink(_ contact: Contact, busy: Bool) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            if contact.blocked {
                // The block is set on this device but the link is not closed at the relay yet (it was out of reach): blocking again is
                // the retry. There is no "Unblock" here, which would only undo a block that is half done.
                Text("contact_blocked_pending")
                    .tomiText(.body)
                    .foregroundStyle(TomiColor.error)
                    .padding(.vertical, TomiSpace.s1)
            }
            Button(L10n.text("contact_block")) { pending = .block }
                .buttonStyle(TomiTextButtonStyle(color: TomiColor.error))
                .disabled(busy)
            Button(L10n.text("contact_remove")) { pending = .remove }
                .buttonStyle(TomiTextButtonStyle(color: TomiColor.error))
                .disabled(busy)
        }
    }

    private func card<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: TomiSpace.s3, content: content)
            .padding(TomiSpace.s4)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(TomiColor.surface, in: RoundedRectangle(cornerRadius: TomiRadius.medium))
            .overlay(RoundedRectangle(cornerRadius: TomiRadius.medium).strokeBorder(TomiColor.border, lineWidth: TomiBorder.width))
    }

    // MARK: Confirmations

    private func confirmationTitle(_ name: String) -> String {
        switch pending {
        case .remove?: L10n.text("contact_remove_title", name)
        case .block?: L10n.text("contact_block_title", name)
        case nil: ""
        }
    }

    private func confirmationBody(_ name: String) -> String {
        switch pending {
        case .remove?: L10n.text("contact_remove_body")
        case .block?: L10n.text("contact_block_body")
        case nil: ""
        }
    }

    private func confirmationAction(_ request: PendingConfirmation) -> String {
        switch request {
        case .remove: L10n.text("contact_remove")
        case .block: L10n.text("contact_block")
        }
    }

    private func run(_ request: PendingConfirmation) {
        Task {
            switch request {
            case .remove: await model.remove()
            case .block: await model.block()
            }
        }
    }
}
