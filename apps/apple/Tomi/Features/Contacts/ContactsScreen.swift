import SwiftUI
import TomiDesign
import TomiKit

/// The contacts (Android `ContactsScreen`): a search field, three chips (All, Favourites, To verify again), a row for the pending
/// requests, then the people by letter with pinned headers and, on a long list, an index rail. The same screen on iPhone, iPad and
/// the Mac (docs/macos-app.md, decision A2: no sidebar).
///
/// `onOpenRequests`: the "N pending requests" row opens the requests; nil while there is no such screen (the row then only counts).
/// `onAddContact`: the exchange that adds a contact; nil hides the button.
@MainActor
struct ContactsScreen: View {
    @State private var model: ContactsViewModel
    let onOpenContact: (String) -> Void
    var onOpenRequests: (() -> Void)?
    var onAddContact: (() -> Void)?

    init(
        contacts: any ContactsCore, onOpenContact: @escaping (String) -> Void, onOpenRequests: (() -> Void)? = nil,
        onAddContact: (() -> Void)? = nil
    ) {
        _model = State(initialValue: ContactsViewModel(core: contacts))
        self.onOpenContact = onOpenContact
        self.onOpenRequests = onOpenRequests
        self.onAddContact = onAddContact
    }

    var body: some View {
        let ui = model.ui
        ZStack {
            TomiColor.bg.ignoresSafeArea()
            Group {
                if !ui.loaded {
                    Color.clear
                } else if ui.noContacts {
                    VStack(spacing: 0) {
                        // A request can wait for someone who is not a contact yet (or any more): the row stays with an empty list.
                        if ui.pendingRequests > 0 {
                            RequestsRow(count: ui.pendingRequests, onOpen: onOpenRequests)
                                .padding(.horizontal, TomiSpace.screen)
                                .padding(.top, TomiSpace.s2)
                        }
                        emptyContacts
                    }
                } else {
                    VStack(spacing: TomiSpace.s3) {
                        SearchField(query: $model.query)
                            .padding(.horizontal, TomiSpace.screen)
                        filterChips(ui)
                        ContactList(ui: ui, onOpenContact: onOpenContact, onOpenRequests: onOpenRequests)
                    }
                    .padding(.top, TomiSpace.s2)
                }
            }
            .frame(maxWidth: TomiLayout.readableWidth)
            .frame(maxWidth: .infinity)
        }
        .navigationTitle(Text("contacts_title"))
        .inlineNavigationTitle()
        .toolbar {
            if let onAddContact {
                ToolbarItem(placement: .tomiTrailing) {
                    Button(action: onAddContact) { Image(systemName: "person.badge.plus") }
                        .barControl()
                        .accessibilityLabel(Text("contacts_add"))
                }
            }
        }
    }

    private var emptyContacts: some View {
        VStack(spacing: TomiSpace.s4) {
            TomiIcon.contacts.image
                .font(.system(size: 44, weight: .light))
                .foregroundStyle(TomiColor.textMuted)
                .accessibilityHidden(true)
            Text("contacts_empty")
                .tomiText(.body)
                .foregroundStyle(TomiColor.textMuted)
                .multilineTextAlignment(.center)
            if let onAddContact {
                Button(L10n.text("contacts_add"), action: onAddContact)
                    .buttonStyle(.tomiPrimary)
                    .frame(maxWidth: 320)
            }
        }
        .padding(TomiSpace.s6)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func filterChips(_ ui: ContactsUiState) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: TomiSpace.s2) {
                ForEach(ContactFilter.allCases, id: \.self) { filter in
                    let count = ui.model.counts.of(filter)
                    ContactFilterChip(
                        title: L10n.text("contacts_chip_count", L10n.text(filter.labelKey), count),
                        selected: ui.filter == filter,
                        // A link to verify again is a warning: its chip reads as one as soon as there is something behind it.
                        warns: filter == .toVerify && count > 0
                    ) { model.filter = filter }
                }
            }
            .padding(.horizontal, TomiSpace.screen)
        }
    }
}

extension ContactFilter {
    var labelKey: String {
        switch self {
        case .all: "filter_all"
        case .favourites: "contacts_filter_favourites"
        case .toVerify: "contacts_filter_to_verify"
        }
    }
}

/// A chip of the filters: `TomiChip`, with the text already built ("Favourites · 2") and a warning colour.
struct ContactFilterChip: View {
    let title: String
    let selected: Bool
    let warns: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: TomiSpace.s1) {
                if selected {
                    Image(systemName: "checkmark").font(.system(size: TomiIconSize.small)).accessibilityHidden(true)
                }
                Text(verbatim: title).tomiText(.label)
            }
            .padding(.horizontal, TomiSpace.s3)
            .frame(minHeight: 32)
            .foregroundStyle(warns ? TomiColor.error : (selected ? TomiColor.brand : TomiColor.text))
            .background(selected ? TomiColor.brandContainer : TomiColor.surface, in: Capsule())
            .overlay(Capsule().strokeBorder(selected ? Color.clear : TomiColor.borderStrong, lineWidth: TomiBorder.width))
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// The live search: the results follow each key, "Search" on the keyboard only closes it.
struct SearchField: View {
    @Binding var query: String
    /// What the field says while it is empty.
    var prompt = L10n.text("contacts_search_placeholder")
    @FocusState private var focused: Bool

    var body: some View {
        HStack(spacing: TomiSpace.s2) {
            TomiIcon.search.image
                .foregroundStyle(TomiColor.textMuted)
                .accessibilityHidden(true)
            TextField("", text: $query, prompt: Text(verbatim: prompt))
                .textFieldStyle(.plain)
                .tomiText(.body)
                .foregroundStyle(TomiColor.text)
                .focused($focused)
                .submitLabel(.search)
                .onSubmit { focused = false }
                .autocorrectionDisabled()
                #if os(iOS)
                .textInputAutocapitalization(.never)
                #endif
            if !query.isEmpty {
                Button { query = "" } label: {
                    Image(systemName: "xmark.circle.fill").foregroundStyle(TomiColor.textMuted)
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text("action_clear_filter"))
            }
        }
        .tomiFieldBox(focused: focused)
    }
}

/// The people, by letter. The rows scroll under pinned headers; the rail on the right jumps to a letter.
private struct ContactList: View {
    let ui: ContactsUiState
    let onOpenContact: (String) -> Void
    let onOpenRequests: (() -> Void)?

    var body: some View {
        let model = ui.model
        ZStack(alignment: .trailing) {
            if model.sections.isEmpty {
                Text("contacts_empty_filtered")
                    .tomiText(.body)
                    .foregroundStyle(TomiColor.textMuted)
                    .multilineTextAlignment(.center)
                    .padding(TomiSpace.s6)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            }
            ScrollViewReader { proxy in
                ZStack(alignment: .trailing) {
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 0, pinnedViews: [.sectionHeaders]) {
                            if ui.pendingRequests > 0 {
                                RequestsRow(count: ui.pendingRequests, onOpen: onOpenRequests)
                                    .padding(.bottom, TomiSpace.s2)
                            }
                            if !model.recents.isEmpty {
                                Section {
                                    ForEach(model.recents) { row($0) }
                                } header: {
                                    SectionHeader(title: L10n.text("contacts_recent"))
                                }
                            }
                            ForEach(model.sections, id: \.letter) { section in
                                Section {
                                    ForEach(section.contacts) { row($0) }
                                } header: {
                                    SectionHeader(title: section.letter).id(Self.headerId(section.letter))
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
                            proxy.scrollTo(Self.headerId(letter), anchor: .top)
                        }
                        .padding(.trailing, TomiSpace.s1)
                    }
                }
            }
        }
    }

    private static func headerId(_ letter: String) -> String { "letter:" + letter }

    private func row(_ contact: Contact) -> some View {
        ContactRow(contact: contact) { onOpenContact(contact.peerSpaceId) }
    }
}

/// The header of a letter. It sticks to the top while its rows scroll, so it carries the colour of the screen.
struct SectionHeader: View {
    let title: String

    var body: some View {
        Text(verbatim: title)
            .tomiText(.label)
            .foregroundStyle(TomiColor.brand)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.top, TomiSpace.s2)
            .padding(.bottom, TomiSpace.s1)
            .background(TomiColor.bg)
            .accessibilityAddTraits(.isHeader)
    }
}

private struct ContactRow: View {
    let contact: Contact
    let onOpen: () -> Void

    var body: some View {
        let status = ContactListLogic.statusOf(contact)
        Button(action: onOpen) {
            HStack(spacing: TomiSpace.s3) {
                ContactAvatar(name: contact.petname)
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: contact.petname)
                        .tomiText(.body)
                        .foregroundStyle(TomiColor.text)
                        .lineLimit(1)
                    if let key = status.captionKey {
                        Text(L10n.text(key)).tomiText(.caption).foregroundStyle(status.captionColor)
                    }
                }
                Spacer(minLength: TomiSpace.s2)
                if contact.favourite {
                    Image(systemName: "star.fill")
                        .font(.system(size: 14))
                        .foregroundStyle(TomiColor.textMuted)
                        .accessibilityLabel(Text("contacts_favourite_mark"))
                }
            }
            .frame(minHeight: 56)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

/// The row that leads to the requests that wait for an answer ("3 pending requests").
private struct RequestsRow: View {
    let count: Int
    let onOpen: (() -> Void)?

    var body: some View {
        if let onOpen {
            Button(action: onOpen) { content(chevron: true) }.buttonStyle(.plain)
        } else {
            content(chevron: false)
        }
    }

    private func content(chevron: Bool) -> some View {
        HStack(spacing: TomiSpace.s3) {
            Image(systemName: "tray").accessibilityHidden(true)
            Text(verbatim: L10n.plural("contacts_requests_pending", count))
                .tomiText(.label)
                .frame(maxWidth: .infinity, alignment: .leading)
            if chevron {
                Image(systemName: "chevron.right").font(.system(size: 13, weight: .semibold)).accessibilityHidden(true)
            }
        }
        .foregroundStyle(TomiColor.text)
        .padding(.horizontal, TomiSpace.s4)
        .frame(minHeight: 56)
        .background(TomiColor.brandContainer, in: RoundedRectangle(cornerRadius: TomiRadius.medium))
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}

/// The letters, down the right edge: a tap or a drag jumps to that letter. A shortcut for the eye and the thumb only, so it is out of
/// the accessibility tree (the list itself is fully reachable).
struct IndexRail: View {
    let letters: [String]
    let onLetter: (String) -> Void
    @State private var height: CGFloat = 0
    @State private var last: String?

    var body: some View {
        VStack(spacing: 0) {
            ForEach(letters, id: \.self) { letter in
                Text(verbatim: letter)
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(TomiColor.brand)
                    .frame(maxHeight: .infinity)
            }
        }
        .frame(width: 28)
        .frame(maxHeight: .infinity)
        .padding(.vertical, TomiSpace.s6)
        .background(GeometryReader { proxy in Color.clear.onAppear { height = proxy.size.height }.onChange(of: proxy.size.height) { _, h in height = h } })
        .contentShape(Rectangle())
        .gesture(
            DragGesture(minimumDistance: 0)
                .onChanged { value in pick(value.location.y) }
                .onEnded { _ in last = nil }
        )
        .accessibilityHidden(true)
    }

    private func pick(_ y: CGFloat) {
        guard height > 0, !letters.isEmpty else { return }
        let top = TomiSpace.s6
        let band = max(height - 2 * top, 1)
        let index = min(max(Int((y - top) / band * CGFloat(letters.count)), 0), letters.count - 1)
        let letter = letters[index]
        guard letter != last else { return }
        last = letter
        onLetter(letter)
    }
}
