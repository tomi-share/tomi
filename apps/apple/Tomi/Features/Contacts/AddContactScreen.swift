import SwiftUI
import TomiDesign
import TomiKit

/// "Add a contact", and "Verify again" when it is given a contact (Android `AddContactScreen`): the person picks how they meet the other
/// one (in person or on a live call), shows a code or enters theirs, compares the 6 digits (and, to verify a link again remotely, all 20
/// digits of the safety code) and decides. The same screen on iPhone, iPad and the Mac; native controls, Android's steps.
///
/// A secure screen from the first step to the last (`sensitiveScreen`: the app is covered in the app switcher and while it is captured, and
/// the codes themselves are left out of screenshots and recordings, `captureProtected`). Nothing here copies or shares a code, and no text
/// of it can be selected: a code is read aloud or scanned, never sent. In a remote exchange there is no QR code at all and no scan. The
/// camera scan is the shared scanner view of the pairing screen (`ScannerPreview`; iOS and Mac). Nothing typed is kept in a saved state (`@State`, never a saved scene state).
///
/// Back goes one step back (closing an open exchange); from the first step, or once the person confirmed, it leaves. Leaving the screen, by
/// any way, closes the exchange at the relay.
@MainActor
struct AddContactScreen: View {
    @State private var flow: ContactExchangeFlow
    let reverifyPeer: String?
    let onBack: () -> Void
    /// The exchange ended in a link: the space id of the contact.
    let onFinished: (String) -> Void
    /// The camera scanner is showing: back closes it before it goes one step back.
    @State private var scanning = false

    init(core: any TomiCore, reverifyPeer: String? = nil, onBack: @escaping () -> Void, onFinished: @escaping (String) -> Void) {
        _flow = State(initialValue: ContactExchangeFlow(
            core: core.contacts,
            relayAuthority: { await core.currentRelay().flatMap(RelayAddress.authority(of:)) },
            reverifyPeer: reverifyPeer
        ))
        self.reverifyPeer = reverifyPeer
        self.onBack = onBack
        self.onFinished = onFinished
    }

    var body: some View {
        let state = flow.state
        ZStack {
            TomiColor.bg.ignoresSafeArea()
            content(state)
        }
        .navigationTitle(Text(verbatim: title))
        .inlineNavigationTitle()
        .navigationBarBackButtonHidden(true)
        .toolbar {
            EntryBackButton(action: back)
            if let step = state.step {
                ToolbarItem(placement: .tomiTrailing) {
                    Text(verbatim: L10n.text("contact_add_step", step, AddContactState.totalSteps))
                        .tomiText(.caption)
                        .foregroundStyle(TomiColor.textMuted)
                }
            }
        }
        .sensitiveScreen()
        .onAppear { flow.start() }
        // Leaving the screen, by any way, closes the exchange at the relay.
        .onDisappear { flow.abort() }
        .animation(.easeOut(duration: TomiMotion.medium), value: state.step)
    }

    private var title: String {
        guard reverifyPeer != nil else { return L10n.text("contact_add_title") }
        return flow.targetName.map { L10n.text("contact_add_reverify_title", $0) } ?? L10n.text("contact_verify_again")
    }

    private func back() {
        if scanning {
            scanning = false
        } else if !flow.back() {
            leave()
        }
    }

    private func leave() {
        flow.abort()
        onBack()
    }

    @ViewBuilder
    private func content(_ state: AddContactState) -> some View {
        switch state {
        case let .chooseMode(selected, checking):
            ChooseModeContent(selected: selected, checking: checking, onSelect: { flow.selectMode($0) }, onContinue: { flow.continueFromMode() })
        case let .presentedName(_, invalid, saving, failure):
            PresentedNameContent(invalid: invalid, saving: saving, failure: failure, onSave: { flow.savePresentedName($0) })
        case .liveCall:
            LiveCallContent(onConfirm: { flow.confirmLiveCall() })
        case let .chooseRole(mode):
            ChooseRoleContent(mode: mode, onShow: { flow.showMyCode() }, onEnter: { flow.enterCode() })
        case let .enterCode(mode, invalid, joining):
            EnterCodeContent(
                mode: mode, invalid: invalid, joining: joining, scanning: $scanning, onSubmit: { flow.submitCode($0) }, onScanned: { flow.submitScanned($0) }
            )
        case .starting:
            WorkingContent(message: "contact_add_starting", title: nil, onCancel: { _ = flow.back() })
        case let .showCode(mode, code, qr, deadline):
            ShowCodeContent(mode: mode, code: code, qr: qr, deadline: deadline, onCancel: { _ = flow.back() })
        case .connecting:
            WorkingContent(message: "contact_add_connecting", title: nil, onCancel: { _ = flow.back() })
        case let .verify(verify):
            // A new comparison starts from its own name and tick (the state of the previous one is not carried over).
            VerifyContent(verify: verify, onConfirm: { flow.confirm(petname: $0, fullCodeCompared: $1) }, onDifferent: { flow.different() })
        case .confirming:
            WorkingContent(message: "contact_add_confirming", title: "contact_add_confirming_title", onCancel: { leave() })
        case let .done(contact, reverified):
            DoneContent(contact: contact, reverified: reverified, onFinished: { onFinished(contact.peerSpaceId) })
        case let .failed(reason, otherPerson):
            FailedContent(reason: reason, otherPerson: otherPerson, onRetry: { flow.retry() }, onClose: { leave() })
        }
    }
}

// MARK: Layout

/// A step: what scrolls, then the buttons at the bottom.
private struct StepLayout<Content: View, Actions: View>: View {
    @ViewBuilder let content: () -> Content
    @ViewBuilder let actions: () -> Actions

    var body: some View {
        VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: TomiSpace.s4, content: content)
                    .padding(.horizontal, TomiSpace.screen)
                    .padding(.vertical, TomiSpace.s2)
                    .frame(maxWidth: TomiLayout.readableWidth, alignment: .leading)
                    .frame(maxWidth: .infinity)
            }
            BottomActions(content: actions)
        }
    }
}

private struct StepTitle: View {
    let key: String

    var body: some View {
        Text(L10n.text(key)).tomiText(.title).foregroundStyle(TomiColor.text).accessibilityAddTraits(.isHeader)
    }
}

private struct Hint: View {
    let key: String

    var body: some View {
        Text(L10n.text(key)).tomiText(.body).foregroundStyle(TomiColor.textMuted)
    }
}

private struct ErrorText: View {
    let key: String

    var body: some View {
        Text(L10n.text(key)).tomiText(.body).foregroundStyle(TomiColor.error)
    }
}

/// A note in a tinted box with an icon.
private struct Note: View {
    let text: String
    var symbol = "info.circle"
    var emphasised = false

    var body: some View {
        HStack(spacing: TomiSpace.s3) {
            Image(systemName: symbol).font(.system(size: 20)).accessibilityHidden(true)
            Text(verbatim: text).tomiText(.body).fontWeight(emphasised ? .medium : .regular)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .foregroundStyle(emphasised ? TomiColor.brand : TomiColor.textMuted)
        .padding(TomiSpace.s3)
        .background(emphasised ? TomiColor.brandContainer : TomiColor.surfaceAlt, in: RoundedRectangle(cornerRadius: TomiRadius.small))
        .accessibilityElement(children: .combine)
    }
}

/// The reminder of a remote exchange: both people are on a live call.
private struct CallNote: View {
    let key: String

    var body: some View {
        Note(text: L10n.text(key), symbol: "phone", emphasised: true)
    }
}

private struct WorkingProgress: View {
    let working: Bool

    var body: some View {
        // Charter 6.3: progress is linear, never a spinner.
        if working { TomiLinearProgress().padding(.bottom, TomiSpace.s2) }
    }
}

// MARK: Step 1: how do you meet this person

private struct ChooseModeContent: View {
    let selected: VerificationLevel
    let checking: Bool
    let onSelect: (VerificationLevel) -> Void
    let onContinue: () -> Void

    var body: some View {
        StepLayout {
            StepTitle(key: "contact_add_mode_question")
            ModeCard(
                selected: selected == .inPerson, symbol: "person.2", title: "contact_add_mode_in_person",
                detail: "contact_add_mode_in_person_body", level: "contact_add_mode_in_person_level"
            ) { onSelect(.inPerson) }
            ModeCard(
                selected: selected == .remote, symbol: "phone", title: "contact_add_mode_remote",
                detail: "contact_add_mode_remote_body", level: "contact_add_mode_remote_level"
            ) { onSelect(.remote) }
            Note(text: L10n.text("contact_add_mode_note"))
        } actions: {
            WorkingProgress(working: checking)
            Button(L10n.text("action_continue"), action: onContinue).buttonStyle(.tomiPrimary).disabled(checking)
        }
    }
}

private struct ModeCard: View {
    let selected: Bool
    let symbol: String
    let title: String
    let detail: String
    let level: String
    let action: () -> Void

    private var card: some View {
        VStack(alignment: .leading, spacing: TomiSpace.s2) {
            HStack(spacing: TomiSpace.s3) {
                Image(systemName: symbol).font(.system(size: 20)).accessibilityHidden(true)
                Text(L10n.text(title)).tomiText(.subtitle).frame(maxWidth: .infinity, alignment: .leading)
                Image(systemName: selected ? "largecircle.fill.circle" : "circle")
                    .foregroundStyle(selected ? TomiColor.brand : TomiColor.textMuted)
                    .accessibilityHidden(true)
            }
            Text(L10n.text(detail)).tomiText(.body)
            Text(L10n.text(level)).tomiText(.caption).foregroundStyle(selected ? TomiColor.brand : TomiColor.textMuted)
        }
        .foregroundStyle(TomiColor.text)
        .padding(TomiSpace.s4)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(selected ? TomiColor.brandContainer : TomiColor.surface, in: RoundedRectangle(cornerRadius: TomiRadius.medium))
        .overlay(
            RoundedRectangle(cornerRadius: TomiRadius.medium)
                .strokeBorder(selected ? TomiColor.brand : TomiColor.border, lineWidth: selected ? 2 : TomiBorder.width)
        )
        .contentShape(Rectangle())
    }

    var body: some View {
        Button(action: action) { card }
            .buttonStyle(.plain)
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

// MARK: The name this person presents, the live call

private struct PresentedNameContent: View {
    let invalid: Bool
    let saving: Bool
    let failure: ContactFailure?
    let onSave: (String) -> Void
    // Typed here, kept nowhere else.
    @State private var name = ""
    @FocusState private var focused: Bool

    private var canSave: Bool { !saving && PresentedNameInput.submitted(name) != nil }

    var body: some View {
        StepLayout {
            StepTitle(key: "contact_add_name_title")
            Hint(key: "contact_add_name_body")
            VStack(alignment: .leading, spacing: TomiSpace.s1) {
                Text("contact_add_name_label").tomiText(.label).foregroundStyle(TomiColor.text)
                TextField("", text: Binding(get: { name }, set: { name = PresentedNameInput.clamp($0) }))
                    .tomiText(.body)
                    .autocorrectionDisabled()
                    .submitLabel(.done)
                    .focused($focused)
                    .disabled(saving)
                    .tomiFieldBox(focused: focused)
                    .onSubmit { if canSave { onSave(name) } }
                    .accessibilityLabel(Text("contact_add_name_label"))
                Text("contact_add_name_hint").tomiText(.caption).foregroundStyle(TomiColor.textMuted)
            }
            if invalid { ErrorText(key: "contact_add_name_invalid") }
            if let failure { ErrorText(key: ContactMessages.key(of: failure)) }
        } actions: {
            WorkingProgress(working: saving)
            Button(L10n.text("action_continue")) { onSave(name) }.buttonStyle(.tomiPrimary).disabled(!canSave)
        }
    }
}

/// Remote only, before any code is shown or typed: the two people must be on a live call, and the code is never sent by message.
private struct LiveCallContent: View {
    let onConfirm: () -> Void

    var body: some View {
        StepLayout {
            CallNote(key: "contact_add_call_banner")
            StepTitle(key: "contact_add_call_title")
            Hint(key: "contact_add_call_body")
        } actions: {
            Button(L10n.text("contact_add_call_confirm"), action: onConfirm).buttonStyle(.tomiPrimary)
        }
    }
}

// MARK: Step 2: show a code, or enter theirs

private struct ChooseRoleContent: View {
    let mode: VerificationLevel
    let onShow: () -> Void
    let onEnter: () -> Void

    var body: some View {
        let inPerson = mode == .inPerson
        StepLayout {
            if !inPerson { CallNote(key: "contact_add_call_banner") }
            StepTitle(key: "contact_add_role_title")
            Hint(key: "contact_add_role_body")
        } actions: {
            Button(L10n.text("contact_add_show_code"), action: onShow).buttonStyle(.tomiPrimary)
            Button(L10n.text(inPerson ? "contact_add_enter_or_scan" : "contact_add_enter_code"), action: onEnter).buttonStyle(.tomiSecondary)
        }
    }
}

private struct WorkingContent: View {
    let message: String
    let title: String?
    let onCancel: () -> Void

    var body: some View {
        StepLayout {
            if let title { StepTitle(key: title) }
            Text(L10n.text(message)).tomiText(.body).foregroundStyle(TomiColor.text)
            TomiLinearProgress()
        } actions: {
            Button(L10n.text("action_cancel"), action: onCancel).buttonStyle(.tomiText)
        }
    }
}

/// The code, and in person its QR code. There is no copy and no share here, on purpose, and nothing of it can be selected.
private struct ShowCodeContent: View {
    let mode: VerificationLevel
    let code: SensitiveText
    let qr: SensitiveText?
    let deadline: ContinuousClock.Instant
    let onCancel: () -> Void

    var body: some View {
        let remote = mode == .remote
        StepLayout {
            if remote { CallNote(key: "contact_add_call_banner") }
            StepTitle(key: "contact_add_show_title")
            Hint(key: remote ? "contact_add_show_body_remote" : "contact_add_show_body_in_person")
            // `qr` is nil in a remote exchange: the drawing below only exists in person.
            if let qr {
                QRCodeImage(content: qr.reveal())
                    .frame(maxWidth: 280)
                    .frame(maxWidth: .infinity)
                    .accessibilityLabel(Text("contact_add_qr_description"))
                    .captureProtected()
            }
            // `4821-crayon-renard`, large, monospace. Never selectable, never copied: it is read aloud or scanned.
            Text(verbatim: code.reveal())
                .tomiMono(size: 24)
                .fontWeight(.semibold)
                .foregroundStyle(TomiColor.text)
                .multilineTextAlignment(.center)
                .textSelection(.disabled)
                .frame(maxWidth: .infinity)
                .accessibilityLabel(Text(verbatim: code.reveal().replacingOccurrences(of: "-", with: " ")))
                .captureProtected()
            ValidityText(deadline: deadline)
            Text("contact_add_code_single_use")
                .tomiText(.caption)
                .foregroundStyle(TomiColor.textMuted)
                .multilineTextAlignment(.center)
                .frame(maxWidth: .infinity)
            Text("contact_add_waiting_peer").tomiText(.body).foregroundStyle(TomiColor.text)
            TomiLinearProgress()
        } actions: {
            Button(L10n.text("action_cancel"), action: onCancel).buttonStyle(.tomiText)
        }
    }
}

/// The code of the other person: scanned (iOS, in person only) or typed.
private struct EnterCodeContent: View {
    let mode: VerificationLevel
    let invalid: Bool
    let joining: Bool
    @Binding var scanning: Bool
    let onSubmit: (SensitiveText) -> Void
    let onScanned: (SensitiveText) -> Void
    // Typed here, kept nowhere else.
    @State private var code = ""
    @FocusState private var focused: Bool
    @State private var cameraAsked = false
    @State private var cameraDenied = false

    private var canConnect: Bool { !joining && !code.isBlank }

    var body: some View {
        let remote = mode == .remote
        StepLayout {
            if remote { CallNote(key: "contact_add_call_banner") }
            StepTitle(key: "contact_add_enter_title")
            Hint(key: remote ? "contact_add_enter_body_remote" : "contact_add_enter_body_in_person")
            if mode == .inPerson && scanning && !joining {
                ScannerPreview(height: 320, description: "pair_scan_preview_description") { value in
                    scanning = false
                    onScanned(SensitiveText(value))
                }
                Hint(key: "pair_scan_hint")
            }
            if cameraAsked {
                CameraProblem(denied: cameraDenied, deniedMessage: "contact_add_camera_denied", unavailableMessage: "ios_pair_camera_unavailable")
            }
            VStack(alignment: .leading, spacing: TomiSpace.s1) {
                Text("contact_add_code_label").tomiText(.label).foregroundStyle(TomiColor.text)
                // The code is a number and two words of a fixed list: no correction, no capital, no suggestion a keyboard would keep.
                TextField("", text: $code)
                    .tomiText(.mono)
                    .asciiKeyboard()
                    .noAutocapitalization()
                    .autocorrectionDisabled()
                    .textContentType(nil)
                    .submitLabel(.done)
                    .focused($focused)
                    .disabled(joining)
                    .tomiFieldBox(focused: focused)
                    .onSubmit { if canConnect { onSubmit(SensitiveText(code.trimmingCharacters(in: .whitespacesAndNewlines))) } }
                    .accessibilityLabel(Text("contact_add_code_label"))
                Text("pair_code_hint").tomiText(.caption).foregroundStyle(TomiColor.textMuted)
                // The core's reading of the code and the words that fit. A contact link is read elsewhere: not judged here.
                PairingCodeFeedback(code: $code, skipLinks: true, disabled: joining)
            }
            if invalid { ErrorText(key: ContactMessages.key(of: ContactFailure.invalidCode)) }
        } actions: {
            WorkingProgress(working: joining)
            Button(L10n.text("contact_add_join")) { onSubmit(SensitiveText(code.trimmingCharacters(in: .whitespacesAndNewlines))) }
                .buttonStyle(.tomiPrimary)
                .disabled(!canConnect)
            // The camera (the Mac's too) is asked from the tap on this button, never before.
            if mode == .inPerson && !scanning {
                Button(L10n.text("pair_scan_button")) {
                    Task {
                        let granted = await QRScanner.requestAccess()
                        cameraAsked = true
                        cameraDenied = !granted
                        scanning = granted
                    }
                }
                .buttonStyle(.tomiText)
                .disabled(joining || !QRScanner.isAvailable)
            }
        }
    }
}

// MARK: Step 3: compare

private struct VerifyContent: View {
    let verify: AddContactVerify
    let onConfirm: (String, Bool) -> Void
    let onDifferent: () -> Void
    // Typed or ticked here, kept nowhere else.
    @State private var petname: String
    @State private var compared = false
    @FocusState private var focused: Bool

    init(verify: AddContactVerify, onConfirm: @escaping (String, Bool) -> Void, onDifferent: @escaping () -> Void) {
        self.verify = verify
        self.onConfirm = onConfirm
        self.onDifferent = onDifferent
        _petname = State(initialValue: verify.petname)
    }

    private var canConfirm: Bool { PetnameInput.submitted(petname) != nil && (!verify.fullCodeRequired || compared) }

    var body: some View {
        let remote = verify.mode == .remote || verify.level == .remote
        StepLayout {
            if remote { CallNote(key: "contact_add_call_banner_compare") }
            StepTitle(key: "contact_add_verify_title")
            if verify.reverify { Hint(key: "contact_add_reverify_note") }
            // The level is the weaker of the two declarations: say so when the other person chose the live call.
            if verify.level != verify.mode && verify.level == .remote { Hint(key: "contact_add_level_lowered") }

            card {
                Text("contact_add_code_card").tomiText(.label).foregroundStyle(TomiColor.textMuted)
                VerificationDigits(code: verify.verificationCode.digits).captureProtected()
                Hint(key: remote ? "contact_add_verify_body_remote" : "contact_add_verify_body_in_person")
            }

            if verify.fullCodeRequired {
                card {
                    Text("contact_add_full_title").tomiText(.label).foregroundStyle(TomiColor.textMuted)
                    // The 20 digits of the safety code, as they are read aloud. Never selectable, never copied.
                    Text(verbatim: SafetyCodeLayout.lines(verify.safetyCode.groups(), perLine: Self.groupsPerLine).joined(separator: "\n"))
                        .tomiMono(size: 22)
                        .foregroundStyle(TomiColor.text)
                        .multilineTextAlignment(.center)
                        .textSelection(.disabled)
                        .frame(maxWidth: .infinity)
                        .accessibilityLabel(Text(verbatim: verify.safetyCode.groups().joined(separator: ", ")))
                        .captureProtected()
                    Text("contact_add_full_help").tomiText(.body).foregroundStyle(TomiColor.text)
                    Button { compared.toggle() } label: {
                        HStack(spacing: TomiSpace.s2) {
                            Image(systemName: compared ? "checkmark.square.fill" : "square")
                                .foregroundStyle(compared ? TomiColor.brand : TomiColor.textMuted)
                                .accessibilityHidden(true)
                            Text("contact_add_full_compared").tomiText(.body).foregroundStyle(TomiColor.text)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(compared ? .isSelected : [])
                }
            }

            VStack(alignment: .leading, spacing: TomiSpace.s1) {
                Text("contact_add_petname_label").tomiText(.label).foregroundStyle(TomiColor.text)
                TextField("", text: Binding(get: { petname }, set: { petname = PetnameInput.clamp($0) }))
                    .tomiText(.body)
                    .autocorrectionDisabled()
                    .submitLabel(.done)
                    .focused($focused)
                    .tomiFieldBox(focused: focused)
                    .accessibilityLabel(Text("contact_add_petname_label"))
                Text(verbatim: L10n.text("contact_add_petname_help", verify.displayName))
                    .tomiText(.caption)
                    .foregroundStyle(TomiColor.textMuted)
            }
            if let relay = verify.relayAuthority {
                Text(verbatim: L10n.text("contact_add_same_relay", relay)).tomiText(.body).foregroundStyle(TomiColor.textMuted)
            }
            Note(text: L10n.text("contact_add_relay_note"))
            if verify.reverify && remote { Hint(key: "contact_add_reverify_hint") }
            if let notice = verify.notice { ErrorText(key: ContactMessages.key(of: notice)) }
        } actions: {
            HStack(spacing: TomiSpace.s2) {
                Button(L10n.text("contact_add_different"), action: onDifferent).buttonStyle(.tomiSecondary)
                Button(L10n.text("contact_add_identical")) { onConfirm(petname, compared) }
                    .buttonStyle(.tomiPrimary)
                    .disabled(!canConfirm)
            }
        }
    }

    /// The 20 digits are five groups of four: two on a line, as the mock-up draws them.
    private static let groupsPerLine = 2

    private func card<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: TomiSpace.s3, content: content)
            .padding(TomiSpace.s4)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(TomiColor.surface, in: RoundedRectangle(cornerRadius: TomiRadius.medium))
            .overlay(RoundedRectangle(cornerRadius: TomiRadius.medium).strokeBorder(TomiColor.border, lineWidth: TomiBorder.width))
    }
}

// MARK: The end

private struct DoneContent: View {
    let contact: Contact
    let reverified: Bool
    let onFinished: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            CenteredScroll(spacing: TomiSpace.s3, alignment: .center) {
                TomiIcon.delivered.image
                    .font(.system(size: 64, weight: .light))
                    .foregroundStyle(TomiColor.success)
                    .accessibilityHidden(true)
                Text(L10n.text(reverified ? "contact_add_done_title_again" : "contact_add_done_title"))
                    .tomiText(.title)
                    .foregroundStyle(TomiColor.text)
                    .multilineTextAlignment(.center)
                    .accessibilityAddTraits(.isHeader)
                Text(verbatim: L10n.text(reverified ? "contact_add_done_body_again" : "contact_add_done_body", contact.petname))
                    .tomiText(.body)
                    .foregroundStyle(TomiColor.textMuted)
                    .multilineTextAlignment(.center)
                if let level = contact.level { LevelBadge(level: level) }
            }
            .padding(.horizontal, TomiSpace.s5)
            BottomActions { Button(L10n.text("action_done"), action: onFinished).buttonStyle(.tomiPrimary) }
        }
    }
}

private struct FailedContent: View {
    let reason: ContactFailure
    let otherPerson: Bool
    let onRetry: () -> Void
    let onClose: () -> Void

    var body: some View {
        StepLayout {
            StepTitle(key: "contact_add_failed_title")
            Text(L10n.text(AddContactMessages.key(reason: reason, otherPerson: otherPerson)))
                .tomiText(.body)
                .foregroundStyle(TomiColor.textMuted)
        } actions: {
            Button(L10n.text("contact_add_try_again"), action: onRetry).buttonStyle(.tomiPrimary)
            Button(L10n.text("action_close"), action: onClose).buttonStyle(.tomiText)
        }
    }
}
