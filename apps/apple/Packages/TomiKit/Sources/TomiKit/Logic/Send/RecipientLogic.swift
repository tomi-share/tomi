import Foundation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/ui/send/RecipientLogic.kt: who a send goes to, the chip row, the picker, and what
// choosing a contact does to the rest of the form. The names are content (AGENTS.md, golden rule 3): nothing here logs or keeps one.

/// Who a send goes to: this person's own devices (the default, and the only value the quick paths use), or a contact (another person's
/// space, which has to accept). Never restored from memory: a screen starts on `myDevices`.
public enum Recipient: Sendable, Hashable {
    case myDevices
    /// `petname` is what this person calls the contact: a name is content, so it is never printed.
    case contact(peer: String, petname: String)
}

extension Recipient {
    /// The contact this is addressed to, nil for "My devices": plain accessors for the views (no `if case` expression in a view builder).
    public var contactPeer: String? {
        switch self {
        case .myDevices: nil
        case let .contact(peer, _): peer
        }
    }

    /// The name this person gave the contact; empty for "My devices". Content: never printed.
    public var contactName: String {
        switch self {
        case .myDevices: ""
        case let .contact(_, petname): petname
        }
    }
}

extension Recipient: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String {
        switch self {
        case .myDevices: "Recipient.myDevices"
        case .contact: "Recipient.contact(<redacted>)"
        }
    }

    public var debugDescription: String { description }
    public var customMirror: Mirror { Mirror(self, children: [], displayStyle: .enum) }
}

/// Whether a contact can be chosen right now, and why not.
public enum ContactAvailability: Sendable, Hashable {
    case ready, blocked, suspended, notReady
}

/// What the line under the "Recipient" section says.
public enum RecipientHint: Sendable, Hashable {
    case none
    /// A contact is chosen: the contact accepts first, and the transfer can be withdrawn until they answer.
    case approval
    /// A contact is chosen but the title, the text or the link is over the limits of a contact: shorten it, or send it as a file.
    case tooLong
    /// The content is hidden: it never goes to a contact, so none can be chosen.
    case hiddenContent
    /// A contact is chosen but only some of the shared files can be sent (too many, or not readable): an offer is all or nothing.
    case filesIncomplete

    /// The key of the sentence, or nil for none.
    public var textKey: String? {
        switch self {
        case .none: nil
        case .approval: "recipient_hint_approval"
        case .tooLong: "recipient_hint_too_long"
        case .hiddenContent: "recipient_hint_hidden"
        case .filesIncomplete: "recipient_hint_files_incomplete"
        }
    }
}

/// What the rest of the send form does for the chosen recipient. A hint for the screen: the core refuses a hidden item and a message over
/// its limits too (`secret_not_allowed`, `offer_too_large`), so this never is the only guard.
public struct RecipientRules: Sendable, Hashable {
    /// The draft can be sent as it is to this recipient.
    public var canSend: Bool
    public var hint: RecipientHint
    /// The chips of the contacts can be chosen. False while the content is hidden.
    public var contactsEnabled: Bool
    /// The "Hide content" switch can be turned on. False while a contact is chosen.
    public var secretSwitchEnabled: Bool
    /// The expiry chips, in order. For a contact: no "After reading".
    public var expiryOptions: [ExpiryChoice]
    /// The expiry is a suggestion that the contact may or may not apply ("Léa decides whether to apply this expiry").
    public var expiryIsSuggestion: Bool
}

/// One line of the picker of the contacts.
public enum PickerEntry: Sendable, Hashable {
    /// The "My devices" row, first when the picker offers it.
    case myDevices
    case recentHeader
    case favouritesHeader
    /// The title of the alphabetical part, with the number of contacts.
    case allHeader(count: Int)
    case letter(String)
    /// A contact in one of the parts (`part` keeps the key unique: a contact can be in Recent, Favourites and its letter).
    case row(Contact, part: String)

    public var key: String {
        switch self {
        case .myDevices: "my-devices"
        case .recentHeader: "recent-header"
        case .favouritesHeader: "favourites-header"
        case .allHeader: "all-header"
        case let .letter(letter): "letter:\(letter)"
        case let .row(contact, part): "\(part):\(contact.peerSpaceId)"
        }
    }
}

/// The lines of the picker for a search, and its index rail.
public struct PickerModel: Sendable, Hashable {
    public static let partRecent = "recent"
    public static let partFavourite = "favourite"
    public static let partLetter = "contact"

    public var entries: [PickerEntry]
    public var letters: [String]

    public init(entries: [PickerEntry], letters: [String]) {
        self.entries = entries
        self.letters = letters
    }

    /// The index rail is only worth its width on a long list.
    public var showsIndex: Bool { letters.count >= ContactListLogic.indexMinSections }

    /// Where the header of `letter` stands, or nil.
    public func indexOfLetter(_ letter: String) -> Int? {
        entries.firstIndex { if case let .letter(l) = $0 { return l == letter } else { return false } }
    }

    /// How many contacts match the search (a contact in several parts counts once).
    public var matching: Int {
        entries.filter { if case let .row(_, part) = $0 { return part == Self.partLetter } else { return false } }.count
    }
}

/// The rules of the "Recipient" section, with no UI in them: which chips the row shows, who can be chosen, and what choosing a contact
/// does to the rest of the form.
public enum RecipientLogic {
    /// How many contacts the chip row shows besides "My devices" (the other ones are behind "All").
    public static let chipContacts = 3

    /// The recipient of every quick path (share sheet "Send", ...): the person's own devices, whatever was chosen before.
    public static let quickPath = Recipient.myDevices

    /// The section is only there when there is somebody to choose: with no contact (or contacts not offered) every screen is as it was.
    public static func showsSection(_ contacts: [Contact]) -> Bool { !contacts.isEmpty }

    /// The contacts of the chip row, at most `chipContacts`: the last ones sent to first (most recent first), then the favourites and then
    /// everybody else, A to Z, until the row is full. `selectedPeer`, when it is none of them (chosen from the picker), takes the first
    /// place so that the choice stays visible; the last chip makes room.
    public static func chipRow(recents: [Contact], favourites: [Contact], all: [Contact], selectedPeer: String? = nil) -> [Contact] {
        var row: [Contact] = []
        func fill(_ list: [Contact]) {
            for contact in list {
                if row.count >= chipContacts { return }
                if !row.contains(where: { $0.peerSpaceId == contact.peerSpaceId }) { row.append(contact) }
            }
        }
        let recent = recents.enumerated().compactMap { index, contact in contact.lastUsed.map { (index, contact, $0) } }
            .sorted { $0.2 != $1.2 ? $0.2 > $1.2 : $0.0 < $1.0 }
            .map(\.1)
        fill(recent)
        fill(byName(favourites))
        fill(byName(all))
        guard let selected = selectedPeer.flatMap({ peer in all.first { $0.peerSpaceId == peer } }),
              !row.contains(where: { $0.peerSpaceId == selected.peerSpaceId }) else { return row }
        return [selected] + Array(row.prefix(chipContacts - 1))
    }

    /// `chipRow` over a whole address book.
    public static func chipRow(_ contacts: [Contact], selectedPeer: String? = nil) -> [Contact] {
        chipRow(recents: ContactListLogic.recents(contacts), favourites: contacts.filter(\.favourite), all: contacts, selectedPeer: selectedPeer)
    }

    /// The "All · N" chip is there when the row does not show everybody.
    public static func showsAllChip(_ contacts: [Contact], row: [Contact]) -> Bool { contacts.count > row.count }

    private static func byName(_ contacts: [Contact]) -> [Contact] {
        contacts.map { (contact: $0, folded: ContactListLogic.fold($0.petname)) }
            .sorted { a, b in
                if a.folded != b.folded { return a.folded < b.folded }
                if a.contact.petname != b.contact.petname { return a.contact.petname < b.contact.petname }
                return a.contact.peerSpaceId < b.contact.peerSpaceId
            }
            .map(\.contact)
    }

    public static func availability(_ contact: Contact) -> ContactAvailability {
        if contact.blocked { return .blocked }
        if contact.state == .suspended { return .suspended }
        if !contact.canSend { return .notReady }
        return .ready
    }

    /// The key of the reason a contact cannot be chosen, nil when it can.
    public static func unavailableKey(_ availability: ContactAvailability) -> String? {
        switch availability {
        case .ready: nil
        case .blocked: "recipient_contact_blocked"
        case .suspended: "contacts_status_suspended"
        case .notReady: "recipient_contact_not_ready"
        }
    }

    /// `recipient` as it can still be used: a contact that is gone, blocked, suspended or that cannot receive any more is `myDevices` (the
    /// caller tells the person), the others keep their id with the name this person gives them now.
    public static func resolve(_ recipient: Recipient, contacts: [Contact]) -> Recipient {
        guard case let .contact(peer, _) = recipient else { return recipient }
        guard let contact = contacts.first(where: { $0.peerSpaceId == peer }) else { return .myDevices }
        return availability(contact) == .ready ? .contact(peer: contact.peerSpaceId, petname: contact.petname) : .myDevices
    }

    /// What the form does for `recipient` and the draft: `hasText` is a title, a text or a link (anything that is not a file), `hasFiles` an
    /// attachment, `secret` the "Hide content" switch. A contact gets what the person's own devices get (title, text, link, files, any of
    /// them), as long as it is not hidden, not empty, complete and within the limits of a contact. `contactsBlocked`: the content is
    /// hidden whatever the switch says (the sending app flagged it, or it looks like a secret), so no contact can be chosen.
    /// `filesIncomplete`: some of the shared files were left out before the screen saw them. `tooLong`: the title, the text or the link
    /// is over the limits of a contact (`exceedsContactLimits`).
    public static func rules(
        _ recipient: Recipient, hasText: Bool, hasFiles: Bool, secret: Bool, contactsBlocked: Bool = false, filesIncomplete: Bool = false,
        tooLong: Bool = false
    ) -> RecipientRules {
        switch recipient {
        case .myDevices:
            return RecipientRules(
                canSend: true,
                hint: secret || contactsBlocked ? .hiddenContent : .none,
                contactsEnabled: !secret && !contactsBlocked,
                secretSwitchEnabled: true,
                expiryOptions: ExpiryPolicy.options(secret: secret, hasAttachment: hasFiles),
                expiryIsSuggestion: false
            )
        case .contact:
            let hint: RecipientHint
            if secret || contactsBlocked {
                hint = .hiddenContent
            } else if filesIncomplete {
                hint = .filesIncomplete
            } else if tooLong {
                hint = .tooLong
            } else {
                hint = .approval
            }
            return RecipientRules(
                // An empty draft has nothing to send, whoever it is for.
                canSend: hint == .approval && (hasText || hasFiles),
                hint: hint,
                contactsEnabled: !secret && !contactsBlocked,
                secretSwitchEnabled: false,
                expiryOptions: ExpiryPolicy.optionsForContact(),
                expiryIsSuggestion: true
            )
        }
    }

    /// A title, a text or a link that a contact cannot be sent: over 512, 10 240 or 2 048 bytes in UTF-8 (the limits of the core,
    /// `OfferMessage`). The text is the one that would be sent: its plain or Markdown form, never its HTML flavour.
    public static func exceedsContactLimits(title: String?, text: String?, url: String?) -> Bool {
        OfferMessage.exceedsLimits(title: title, text: text, url: url)
    }

    /// The suggestion for the core: seconds, nil for "Never".
    public static func keepSecs(_ recipient: Recipient, expiry: ExpiryChoice) -> Int64? {
        if case .contact = recipient { return ExpiryPolicy.keepSecs(expiry) }
        return nil
    }

    /// The lines of the picker for a search (accent and case insensitive, like the list of the contacts). With no search: `myDevices`
    /// first when the picker offers it, then the contacts last sent to, the favourites, and everybody by letter. With a search: only the
    /// letters, which hold the answers.
    public static func pickerModel(_ contacts: [Contact], query: String, myDevices: Bool) -> PickerModel {
        let searching = !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let matching = byName(contacts.filter { ContactListLogic.matches($0, query: query) })
        let sections = ContactListLogic.sections(matching)
        var entries: [PickerEntry] = []
        if myDevices && !searching { entries.append(.myDevices) }
        if !searching {
            let recents = ContactListLogic.recents(contacts)
            if !recents.isEmpty {
                entries.append(.recentHeader)
                entries.append(contentsOf: recents.map { .row($0, part: PickerModel.partRecent) })
            }
            let favourites = byName(contacts.filter(\.favourite))
            if !favourites.isEmpty {
                entries.append(.favouritesHeader)
                entries.append(contentsOf: favourites.map { .row($0, part: PickerModel.partFavourite) })
            }
            if !contacts.isEmpty { entries.append(.allHeader(count: contacts.count)) }
        }
        for section in sections {
            entries.append(.letter(section.letter))
            entries.append(contentsOf: section.contacts.map { .row($0, part: PickerModel.partLetter) })
        }
        return PickerModel(entries: entries, letters: sections.map(\.letter))
    }
}

extension ContactsCore {
    /// The contacts a screen may offer: all of them while the relay offers contacts, none otherwise (never in the demo).
    @MainActor
    public var selectable: [Contact] { state.available ? state.contacts : [] }
}
