import SwiftUI
import TomiDesign
import TomiKit

// Android `RecipientPicker.kt` (the "Recipient" section and the picker); mock-ups IPhoneEnvoi and IPhoneChoisir. Native SwiftUI: chips of the
// charter in a row, a sheet with a search field, pinned letter headers and an index rail. The rules are `RecipientLogic`.

/// The "Recipient" section of the send screen: a label, "My devices" (the default), up to three contacts, "All · N" for everybody else, and
/// the line that says what the choice means. It is not there when there is nobody to choose (no contact, or contacts not offered): the
/// screen is then exactly as it always was. A contact that cannot be chosen (suspended, no confirmed device, blocked, a Tomi too old for
/// hidden content) is shown disabled, with the reason in the picker.
struct RecipientSection: View {
    let model: SendViewModel
    @State private var picking = false

    var body: some View {
        let contacts = model.contactChoices
        if RecipientLogic.showsSection(contacts) {
            let rules = model.recipientRules
            let selectedPeer = model.recipient.contactPeer
            let row = RecipientLogic.chipRow(contacts, selectedPeer: selectedPeer)
            VStack(alignment: .leading, spacing: TomiSpace.s2) {
                Text("recipient_label").tomiText(.label).foregroundStyle(TomiColor.text)
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: TomiSpace.s2) {
                        ContactFilterChip(title: L10n.text("recipient_my_devices"), selected: model.recipient == .myDevices, warns: false) {
                            model.onRecipientChange(.myDevices)
                        }
                        ForEach(row) { contact in
                            let chosen = contact.peerSpaceId == selectedPeer
                            // A contact is chosen only when it can receive this content; the chosen one stays enabled so that it can be left.
                            let enabled = chosen || RecipientLogic.availability(contact, hidden: model.secret) == .ready
                            ContactFilterChip(title: contact.petname, selected: chosen, warns: false) {
                                model.onRecipientChange(.contact(peer: contact.peerSpaceId, petname: contact.petname))
                            }
                            .disabled(!enabled)
                            .opacity(enabled ? 1 : 0.45)
                        }
                        if RecipientLogic.showsAllChip(contacts, row: row) {
                            ContactFilterChip(
                                title: L10n.text("contacts_chip_count", L10n.text("filter_all"), contacts.count), selected: false, warns: false
                            ) { picking = true }
                        }
                    }
                }
                if let key = rules.hint.textKey {
                    let name = model.recipient.contactName
                    Text(verbatim: key == "recipient_hint_approval" ? L10n.text(key, name) : L10n.text(key))
                        .tomiText(.caption)
                        .foregroundStyle(TomiColor.textMuted)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .sheet(isPresented: $picking) {
                RecipientPicker(
                    contacts: contacts, selected: model.recipient, deviceNames: model.recipients, includeMyDevices: true,
                    hidden: model.secret, onPick: { model.onRecipientChange($0) }
                )
            }
        }
    }
}

/// The sheet that picks one of many contacts: a search (accent and case insensitive), "My devices" when `includeMyDevices`, the contacts
/// last sent to, the favourites, then everybody by letter with an index rail on a long list. A tap on a row picks and closes: there is no
/// confirm button. With no `selected` (the picker of an item: "Send to a contact") there is no "My devices" row and the first tap sends,
/// except a hidden item, which is confirmed after it. `hidden`: what is sent is hidden, a contact whose Tomi cannot read it is disabled.
struct RecipientPicker: View {
    let contacts: [Contact]
    let selected: Recipient?
    let deviceNames: [String]
    let includeMyDevices: Bool
    let hidden: Bool
    let onPick: (Recipient) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var query = ""

    var body: some View {
        NavigationStack {
            ZStack {
                TomiColor.bg.ignoresSafeArea()
                let model = RecipientLogic.pickerModel(contacts, query: query, myDevices: includeMyDevices)
                VStack(spacing: TomiSpace.s3) {
                    SearchField(query: $query, prompt: L10n.plural("recipient_picker_search", contacts.count))
                        .padding(.horizontal, TomiSpace.screen)
                    if model.entries.isEmpty {
                        Text("contacts_empty_filtered")
                            .tomiText(.body)
                            .foregroundStyle(TomiColor.textMuted)
                            .multilineTextAlignment(.center)
                            .padding(TomiSpace.s6)
                            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
                    } else {
                        list(model)
                    }
                }
                .padding(.top, TomiSpace.s2)
                .frame(maxWidth: TomiLayout.readableWidth)
                .frame(maxWidth: .infinity)
            }
            .navigationTitle(Text("recipient_picker_title"))
            .inlineNavigationTitle()
            .toolbar {
                ToolbarItem(placement: .tomiTrailing) {
                    Button(L10n.text("action_close")) { dismiss() }
                        .barControl()
                }
            }
            .screenControls()
        }
        .systemBarControls()
        #if os(macOS)
        .frame(minWidth: 420, minHeight: 520)
        #endif
    }

    /// The entries cut in groups, one per header: the pinned header of a group stays while its rows scroll.
    private struct PickerGroup: Identifiable {
        let id: String
        let header: PickerEntry?
        var rows: [PickerEntry] = []
    }

    private func groups(_ model: PickerModel) -> [PickerGroup] {
        var out: [PickerGroup] = []
        for entry in model.entries {
            switch entry {
            case .myDevices, .row:
                if out.isEmpty { out.append(PickerGroup(id: "lead", header: nil)) }
                out[out.count - 1].rows.append(entry)
            case .recentHeader, .favouritesHeader, .allHeader, .letter:
                out.append(PickerGroup(id: entry.key, header: entry))
            }
        }
        return out
    }

    private func list(_ model: PickerModel) -> some View {
        ScrollViewReader { proxy in
            ZStack(alignment: .trailing) {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0, pinnedViews: [.sectionHeaders]) {
                        ForEach(groups(model)) { group in
                            Section {
                                ForEach(group.rows, id: \.key) { row($0) }
                            } header: {
                                if let header = group.header { headerView(header).id(group.id) }
                            }
                        }
                    }
                    .padding(.leading, TomiSpace.screen)
                    // Room for the rail, so that the rows do not run under it.
                    .padding(.trailing, model.showsIndex ? 36 : TomiSpace.screen)
                    .padding(.bottom, TomiSpace.s6)
                }
                if model.showsIndex {
                    IndexRail(letters: model.letters) { letter in
                        proxy.scrollTo("letter:" + letter, anchor: .top)
                    }
                    .padding(.trailing, TomiSpace.s1)
                }
            }
        }
    }

    @ViewBuilder
    private func headerView(_ entry: PickerEntry) -> some View {
        switch entry {
        case .recentHeader: SectionHeader(title: L10n.text("contacts_recent"))
        case .favouritesHeader: SectionHeader(title: L10n.text("contacts_filter_favourites"))
        case let .allHeader(count): SectionHeader(title: L10n.text("recipient_picker_all", count))
        case let .letter(letter): SectionHeader(title: letter)
        case .myDevices, .row: EmptyView()
        }
    }

    @ViewBuilder
    private func row(_ entry: PickerEntry) -> some View {
        switch entry {
        case .myDevices:
            Button { pick(.myDevices) } label: {
                HStack(spacing: TomiSpace.s3) {
                    Image(systemName: "laptopcomputer.and.iphone")
                        .foregroundStyle(TomiColor.text)
                        .frame(width: 40, height: 40)
                        .background(TomiColor.surfaceAlt, in: Circle())
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("recipient_my_devices").tomiText(.body).foregroundStyle(TomiColor.text)
                        Text(verbatim: deviceNames.isEmpty
                            ? L10n.text("recipient_picker_default")
                            : L10n.text("recipient_picker_devices_default", deviceNames.joined(separator: ", ")))
                            .tomiText(.caption)
                            .foregroundStyle(TomiColor.textMuted)
                            .lineLimit(2)
                    }
                    Spacer(minLength: TomiSpace.s2)
                    radio(selected == .myDevices)
                }
                .frame(minHeight: 56)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        case let .row(contact, _):
            let isSelected = selected?.contactPeer == contact.peerSpaceId
            let availability = RecipientLogic.availability(contact, hidden: hidden)
            let enabled = availability == .ready
            Button { pick(.contact(peer: contact.peerSpaceId, petname: contact.petname)) } label: {
                HStack(spacing: TomiSpace.s3) {
                    ContactAvatar(name: contact.petname)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(verbatim: contact.petname)
                            .tomiText(.body)
                            .foregroundStyle(enabled || isSelected ? TomiColor.text : TomiColor.textMuted)
                            .lineLimit(1)
                        if let key = RecipientLogic.unavailableKey(availability) {
                            Text(L10n.text(key)).tomiText(.caption).foregroundStyle(TomiColor.error)
                        }
                    }
                    Spacer(minLength: TomiSpace.s2)
                    radio(isSelected)
                }
                .frame(minHeight: 56)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            // The chosen one can still be picked again (and so left); the others only when they can receive.
            .disabled(!(enabled || isSelected))
        case .recentHeader, .favouritesHeader, .allHeader, .letter:
            EmptyView()
        }
    }

    private func radio(_ on: Bool) -> some View {
        Image(systemName: on ? "largecircle.fill.circle" : "circle")
            .foregroundStyle(on ? TomiColor.brand : TomiColor.textMuted)
            .accessibilityHidden(true)
    }

    /// A row picks and closes: no confirm button.
    private func pick(_ recipient: Recipient) {
        onPick(recipient)
        dismiss()
    }
}

/// The authentication of a hidden send to a contact.
enum HiddenSendConfirmation {
    /// Face ID, Touch ID or the passcode (the Mac: Touch ID or its password), every time: neither the 2-minute window nor this success are
    /// remembered. `.unavailable` on a device with no screen lock, which does not send hidden content to a contact.
    @MainActor
    static func authenticate(_ gate: BiometricGate) async -> AuthOutcome {
        await gate.authenticateFresh(reason: L10n.text("biometric_title_contact_send"))
    }
}

extension View {
    /// Asked before hidden content goes to the contact in `asked`, every time (Android `ConfirmHiddenSend`): who it goes to and what that
    /// means, then the authentication. It says nothing of the content itself (no title, no file name). `onConfirmed` is called once, with the
    /// contact confirmed, after both. Cancelled, failed, or no screen lock (the screen says so): nothing is sent.
    func hiddenSendConfirmation(
        _ asked: Binding<Recipient?>, gate: BiometricGate, feedback: FeedbackCenter, onConfirmed: @escaping @MainActor (String) async -> Void
    ) -> some View {
        alert(
            L10n.text("hidden_send_title", asked.wrappedValue?.contactName ?? ""),
            isPresented: Binding(get: { asked.wrappedValue != nil }, set: { if !$0 { asked.wrappedValue = nil } }),
            presenting: asked.wrappedValue
        ) { recipient in
            Button(L10n.text("action_cancel"), role: .cancel) {}
            Button(L10n.text("action_send")) {
                Task { @MainActor in
                    guard let peer = recipient.contactPeer else { return }
                    switch await HiddenSendConfirmation.authenticate(gate) {
                    case .success: await onConfirmed(peer)
                    case .unavailable: feedback.show(L10n.text("toast_biometric_unavailable"))
                    case .cancelled, .failed: break
                    }
                }
            }
        } message: { recipient in
            Text(verbatim: L10n.text("hidden_send_body", recipient.contactName))
        }
    }
}
