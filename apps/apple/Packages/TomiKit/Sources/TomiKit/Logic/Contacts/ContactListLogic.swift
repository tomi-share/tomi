import Foundation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/ui/contacts/ContactListLogic.kt: the rules of the contact list, with no UI in
// them: the search (accent and case insensitive), the three filters and their counts, the letters, the recents and the index rail.
// The names are content (AGENTS.md, golden rule 3): nothing here logs or keeps one.

/// The chips of the contact list.
public enum ContactFilter: Sendable, Hashable, CaseIterable {
    case all, favourites, toVerify
}

/// What each chip counts: always over every contact, whatever the search says.
public struct ContactCounts: Sendable, Hashable {
    public var all: Int
    public var favourites: Int
    public var toVerify: Int

    public init(all: Int, favourites: Int, toVerify: Int) {
        self.all = all
        self.favourites = favourites
        self.toVerify = toVerify
    }

    public func of(_ filter: ContactFilter) -> Int {
        switch filter {
        case .all: all
        case .favourites: favourites
        case .toVerify: toVerify
        }
    }
}

/// A letter of the list and its contacts, in order. `letter` is `ContactListLogic.otherSection` for a name that starts with no letter.
public struct ContactSection: Sendable, Hashable {
    public var letter: String
    public var contacts: [Contact]

    public init(letter: String, contacts: [Contact]) {
        self.letter = letter
        self.contacts = contacts
    }
}

/// One line of the list the screen draws. `key` is unique in the list (a contact can be in "Recent" and in its letter).
public enum ContactListEntry: Sendable, Hashable {
    /// The header of a letter.
    case letter(String)
    /// The header of the recents.
    case recentHeader
    case row(Contact, inRecents: Bool)

    public var key: String {
        switch self {
        case let .letter(letter): "letter:\(letter)"
        case .recentHeader: "recent-header"
        case let .row(contact, inRecents): (inRecents ? "recent:" : "contact:") + contact.peerSpaceId
        }
    }
}

/// What the list shows for a filter and a search: the recents, then the letters.
public struct ContactListModel: Sendable, Hashable {
    public var counts: ContactCounts
    public var recents: [Contact]
    public var sections: [ContactSection]

    public init(counts: ContactCounts, recents: [Contact], sections: [ContactSection]) {
        self.counts = counts
        self.recents = recents
        self.sections = sections
    }

    public static let empty = ContactListModel(counts: ContactCounts(all: 0, favourites: 0, toVerify: 0), recents: [], sections: [])

    /// How many contacts match (the recents are not counted twice).
    public var matching: Int { sections.reduce(0) { $0 + $1.contacts.count } }

    /// The letters of the index rail, in order.
    public var letters: [String] { sections.map(\.letter) }

    /// The index rail is only worth its width on a long list.
    public var showsIndex: Bool { sections.count >= ContactListLogic.indexMinSections }

    /// The lines of the list: "Recent" and its rows, then each letter and its rows.
    public var entries: [ContactListEntry] {
        var out: [ContactListEntry] = []
        if !recents.isEmpty {
            out.append(.recentHeader)
            out.append(contentsOf: recents.map { .row($0, inRecents: true) })
        }
        for section in sections {
            out.append(.letter(section.letter))
            out.append(contentsOf: section.contacts.map { .row($0, inRecents: false) })
        }
        return out
    }

    /// Where the header of `letter` stands in `entries`, or nil when that letter is not in the list.
    public func indexOfLetter(_ letter: String) -> Int? {
        entries.firstIndex { entry in
            if case let .letter(l) = entry { return l == letter }
            return false
        }
    }
}

/// What the second line of a row (and the sheet) says about a contact, most urgent first.
public enum ContactStatus: Sendable, Hashable {
    case suspended, needsVerification, inPerson, remote, none
}

public enum ContactListLogic {
    /// How many contacts the "Recent" section shows.
    public static let recentsMax = 3

    /// A short list does not need a "Recent" section: it would only repeat what is on screen.
    public static let recentsMinContacts = 8

    /// The index rail appears from this many letters.
    public static let indexMinSections = 5

    /// The section of a name that starts with no letter (a digit, an emoji...). Always last.
    public static let otherSection = "#"

    /// Letters that do not decompose in Unicode but that a person types without their stroke.
    private static let special: [Unicode.Scalar: String] = [
        "\u{00DF}": "ss", "\u{0142}": "l", "\u{00F8}": "o", "\u{0111}": "d", "\u{00E6}": "ae", "\u{0153}": "oe", "\u{0131}": "i",
    ]

    /// `text` without its accents, in lower case, to compare what a person types with what is stored ("Élodie" and "elodie" are the
    /// same). Only the combining marks are dropped, so the base letters are all kept.
    public static func fold(_ text: String) -> String {
        // Decomposed first, then lower-cased, as the Kotlin one does: a lower-casing that adds a mark (dotted capital I) loses it too.
        let decomposed = text.decomposedStringWithCanonicalMapping.lowercased()
        var out = String.UnicodeScalarView()
        for scalar in decomposed.unicodeScalars {
            if scalar.properties.generalCategory == .nonspacingMark { continue }
            if let replacement = special[scalar] {
                out.append(contentsOf: replacement.unicodeScalars)
            } else {
                out.append(scalar)
            }
        }
        return String(out)
    }

    private static let querySeparators = CharacterSet(charactersIn: " \t\n")

    static func queryWords(_ query: String) -> [String] {
        fold(query).components(separatedBy: querySeparators).filter { !$0.isEmpty }
    }

    static func matches(_ contact: Contact, words: [String]) -> Bool {
        if words.isEmpty { return true }
        let haystack = fold(contact.petname) + " " + fold(contact.presentedName)
        return words.allSatisfy { haystack.range(of: $0) != nil }
    }

    /// Whether `contact` answers the search: every word typed is found, in any order, in the name this person gave or the name the
    /// contact presents. A blank search matches everything.
    public static func matches(_ contact: Contact, query: String) -> Bool {
        matches(contact, words: queryWords(query))
    }

    /// "To verify again": the link is suspended, or the core says it needs a new verification.
    public static func needsReverification(_ contact: Contact) -> Bool {
        contact.state == .suspended || contact.needsVerification
    }

    public static func statusOf(_ contact: Contact) -> ContactStatus {
        if contact.state == .suspended { return .suspended }
        if contact.needsVerification { return .needsVerification }
        switch contact.level {
        case .inPerson?: return .inPerson
        case .remote?: return .remote
        case nil: return .none
        }
    }

    public static func counts(_ contacts: [Contact]) -> ContactCounts {
        var favourites = 0
        var toVerify = 0
        for contact in contacts {
            if contact.favourite { favourites += 1 }
            if needsReverification(contact) { toVerify += 1 }
        }
        return ContactCounts(all: contacts.count, favourites: favourites, toVerify: toVerify)
    }

    /// Contacts ordered by folded petname, then exact petname, then space id for a stable order.
    static func sortedByName(_ contacts: [Contact]) -> [Contact] {
        contacts
            .map { (contact: $0, folded: fold($0.petname)) }
            .sorted { a, b in
                if a.folded != b.folded { return a.folded < b.folded }
                if a.contact.petname != b.contact.petname { return a.contact.petname < b.contact.petname }
                return a.contact.peerSpaceId < b.contact.peerSpaceId
            }
            .map(\.contact)
    }

    /// The contacts that pass `filter` and the search, in the order of the list (by name, then by space id so that two equal names keep
    /// a stable place).
    public static func filter(_ contacts: [Contact], _ filter: ContactFilter, query: String) -> [Contact] {
        let words = queryWords(query)
        let matching = contacts.filter { contact in
            let passesFilter: Bool = switch filter {
            case .all: true
            case .favourites: contact.favourite
            case .toVerify: needsReverification(contact)
            }
            return passesFilter && matches(contact, words: words)
        }
        return sortedByName(matching)
    }

    /// The section a name belongs to: its first letter without accent, in upper case, or `otherSection`.
    public static func letterOf(_ name: String) -> String {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let first = fold(trimmed).unicodeScalars.first, isLetter(first) else { return otherSection }
        let upper = String(first).uppercased()
        // One character, as `Char.uppercaseChar` gives: a letter that upper-cases to two (a ligature) keeps its own form.
        return upper.unicodeScalars.count == 1 ? upper : String(first)
    }

    private static func isLetter(_ scalar: Unicode.Scalar) -> Bool {
        switch scalar.properties.generalCategory {
        case .uppercaseLetter, .lowercaseLetter, .titlecaseLetter, .modifierLetter, .otherLetter: true
        default: false
        }
    }

    /// What the round avatar shows: the first character of the name, as it is written.
    public static func initialOf(_ name: String) -> String {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let first = trimmed.first else { return "?" }
        return String(first).uppercased()
    }

    /// `contacts` (already ordered) cut in letters; `otherSection` last.
    public static func sections(_ contacts: [Contact]) -> [ContactSection] {
        var letters: [String] = []
        var byLetter: [String: [Contact]] = [:]
        for contact in contacts {
            let letter = letterOf(contact.petname)
            if byLetter[letter] == nil { letters.append(letter) }
            byLetter[letter, default: []].append(contact)
        }
        return letters
            .sorted { a, b in
                let aOther = a == otherSection
                let bOther = b == otherSection
                if aOther != bOther { return !aOther }
                return a < b
            }
            .map { ContactSection(letter: $0, contacts: byLetter[$0] ?? []) }
    }

    /// The contacts last sent to, most recent first (equal times keep the order of `contacts`).
    public static func recents(_ contacts: [Contact]) -> [Contact] {
        contacts
            .enumerated()
            .compactMap { index, contact in contact.lastUsed.map { (index: index, contact: contact, at: $0) } }
            .sorted { a, b in a.at != b.at ? a.at > b.at : a.index < b.index }
            .prefix(recentsMax)
            .map(\.contact)
    }

    /// The list for a filter and a search. The "Recent" section is only there on the full list of a long enough address book, with no
    /// search: a search or a filter wants the answer, not a second copy of it.
    public static func build(_ contacts: [Contact], filter: ContactFilter, query: String) -> ContactListModel {
        let shown = Self.filter(contacts, filter, query: query)
        let withRecents = filter == .all
            && query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && contacts.count >= recentsMinContacts
        return ContactListModel(
            counts: counts(contacts),
            recents: withRecents ? recents(contacts) : [],
            sections: sections(shown)
        )
    }

    /// The requests that wait for an answer, which the "N pending requests" row counts.
    public static func pendingRequests(_ requests: [ContactRequest]) -> Int {
        requests.filter { $0.status == .pending }.count
    }
}
