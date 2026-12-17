import Foundation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/ui/contacts/ContactSheetLogic.kt: the cards of the "Sent" list of a contact's
// page and the name a person may type, with no UI in them. Where Kotlin returns a string resource, Swift returns the key of
// `Localizable.xcstrings` (the same names), which the screen resolves.

/// What a card of the "Sent" list offers.
public enum OfferAction: Sendable, Hashable {
    /// Takes the offer back: the recipient has not answered yet.
    case withdraw
    /// Deletes the card from this device once the offer is finished (the swipe of the card, its context menu and its accessibility
    /// action; no button); the recipient's copy is never touched.
    case dismiss
    /// Nothing to do: the offer is still going.
    case none
}

/// What names a card of a sent offer (`OfferCards.heading`).
public enum OfferHeading: Sendable, Hashable {
    /// Hidden content, and how many files are in it: "Hidden content · 2 files · 4.2 MB". Nothing else of it is known, on any device.
    case hidden(files: Int)
    /// The title sent with it, or, for a message without one, its link or the first line of its text.
    case title(String)
    /// The first file name, and how many more files there are.
    case file(name: String, more: Int)
    /// Files whose names this device does not know (an offer another device of the person made): "3 files · 4.2 MB".
    case count(files: Int)
    /// A message this device knows nothing of (another device sent it, with no title): "Text".
    case message
}

extension OfferHeading: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String {
        switch self {
        case let .hidden(files): "OfferHeading.hidden(\(files))"
        case .title: "OfferHeading.title(<redacted>)"
        case let .file(_, more): "OfferHeading.file(more=\(more), <redacted>)"
        case let .count(files): "OfferHeading.count(\(files))"
        case .message: "OfferHeading.message"
        }
    }

    public var debugDescription: String { description }
    public var customMirror: Mirror { Mirror(self, children: [], displayStyle: .enum) }
}

/// What follows the state on a card of a sent offer.
public enum OfferDetail: Sendable, Hashable {
    /// "expires in 6 d": the offer waits (uploading or for an answer) and the relay drops it then.
    case expiresIn
    /// The time of the last change ("yesterday"): the offer is over.
    case changedAt
    /// Nothing: a withdrawal that is not settled yet has no date to give.
    case none
}

/// The rules of the cards of the offers sent to contacts (the "Sent" list of a contact's page and, later, the "Sent to contacts" section
/// of the feed). One wording for every way an offer can end without an answer: "Not accepted" (a refusal, an offer that expired, a
/// removed or a blocked contact are the same to the sender, `OfferState.notAccepted`).
public enum OfferCards {
    /// The key of the one line that says where a sent offer stands. It is the state of the offer, never what the recipient did with the
    /// files.
    public static func stateLabel(_ state: OfferState) -> String {
        switch state {
        case .uploading: "contact_offer_uploading"
        case .pending: "contact_offer_pending"
        case .accepted: "contact_offer_accepted"
        // Refused, ended, removed, blocked: one answer, and the same words as the failure of a send (ContactMessages).
        case .notAccepted: "contacts_not_accepted"
        case .withdrawn: "contact_offer_withdrawn"
        case .failed: "contact_offer_failed"
        }
    }

    /// A withdrawal that the core has not settled at the relay yet: the offer reads "Withdrawn" but cannot be cleared until the next
    /// sync.
    public static func isBeingWithdrawn(_ offer: OutgoingOffer) -> Bool {
        offer.state == .withdrawn && !offer.dismissable
    }

    /// The key of the words of the card: the state of the offer, or "Being withdrawn" while its withdrawal is not settled.
    public static func label(_ offer: OutgoingOffer) -> String {
        isBeingWithdrawn(offer) ? "contact_offer_withdrawing" : stateLabel(offer.state)
    }

    /// What the card offers: "Withdraw" while the core says the offer can be taken back, "Clear" only when the core says it can be
    /// cleared now (`OutgoingOffer.dismissable`), nothing otherwise (the offer is still going, or its withdrawal is being settled).
    public static func action(_ offer: OutgoingOffer) -> OfferAction {
        if offer.withdrawable { return .withdraw }
        if offer.dismissable { return .dismiss }
        return .none
    }

    /// What follows the state on the card: how long the offer waits, when it ended, or nothing.
    public static func detail(_ offer: OutgoingOffer) -> OfferDetail {
        switch offer.state {
        case .pending, .uploading: .expiresIn
        case .accepted, .notAccepted, .failed: .changedAt
        case .withdrawn: isBeingWithdrawn(offer) ? OfferDetail.none : .changedAt
        }
    }

    /// The first file name the card shows, or nil when this device does not know any (an offer another device of the person made).
    public static func firstName(_ offer: OutgoingOffer) -> String? {
        offer.names.first { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    }

    /// What names the offer on its compact card: its title, else its first file name (and the number of the others), else, for a message
    /// with no title, its link or the first line of its text. An offer another device made may only be known by its number of files.
    public static func heading(_ offer: OutgoingOffer) -> OfferHeading {
        if offer.hidden { return .hidden(files: offer.fileCount) }
        if let title = trimmed(offer.message.title) { return .title(title) }
        if let name = firstName(offer) { return .file(name: name, more: max(offer.fileCount - 1, 0)) }
        if offer.fileCount > 0 { return .count(files: offer.fileCount) }
        if let url = trimmed(offer.message.url) { return .title(url) }
        if let line = firstLine(offer.message.text) { return .title(line) }
        return .message
    }

    /// The first line of `text` that is not blank, trimmed; nil when there is none.
    public static func firstLine(_ text: String?) -> String? {
        guard let text else { return nil }
        return text.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline)
            .lazy.map { $0.trimmingCharacters(in: .whitespaces) }.first { !$0.isEmpty }
    }

    /// The files of the detail, names and sizes. A size is nil when this device does not know it (another device sent the offer, which
    /// also leaves all names but the first empty).
    public static func files(_ offer: OutgoingOffer) -> [(name: String, size: Int64?)] {
        offer.names.enumerated()
            .map { index, name in (name: name, size: index < offer.sizes.count ? offer.sizes[index] : nil) }
            .filter { !$0.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    }

    /// The detail says that this device knows only part of the offer (its files or its message): another device of the person sent it.
    public static func knownInPart(_ offer: OutgoingOffer) -> Bool {
        // Of hidden content no device says more than the number of files and their size: not a matter of which one sent it.
        if offer.hidden { return false }
        return (offer.fileCount > 0 && offer.sizes.count < offer.fileCount)
            || offer.names.contains { $0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
            || (offer.hasMessage && offer.message.isEmpty)
    }

    private static func trimmed(_ value: String?) -> String? {
        guard let value = value?.trimmingCharacters(in: .whitespacesAndNewlines), !value.isEmpty else { return nil }
        return value
    }
}

/// What a person may type as the name of a contact: 1 to 255 bytes (UTF-8), no control character (the core refuses anything else).
public enum PetnameInput {
    public static let maxBytes = 255

    /// `raw` as it can be kept while typing: control characters removed, then cut so that it fits in `maxBytes`, never inside a
    /// character. Whitespace around the name is left alone while typing; `submitted` trims it.
    public static func clamp(_ raw: String) -> String {
        var out = String.UnicodeScalarView()
        var bytes = 0
        for scalar in raw.unicodeScalars {
            if scalar.properties.generalCategory == .control { continue }
            let size = UTF8.width(scalar)
            if bytes + size > maxBytes { break }
            bytes += size
            out.append(scalar)
        }
        return String(out)
    }

    /// The name to send to the core, or nil when there is nothing to save (blank).
    public static func submitted(_ raw: String) -> String? {
        let name = clamp(raw).trimmingCharacters(in: .whitespacesAndNewlines)
        return name.isEmpty ? nil : name
    }
}

/// How the 20 digits of a safety code are laid out for reading aloud (Android `SAFETY_GROUPS_PER_LINE`): five groups of four, three on
/// the first line and two on the second.
public enum SafetyCodeLayout {
    public static let groupsPerLine = 3

    /// `groups` (`SafetyCode.groups()`) joined by a space, `perLine` to a line.
    public static func lines(_ groups: [String], perLine: Int = groupsPerLine) -> [String] {
        let size = max(perLine, 1)
        return stride(from: 0, to: groups.count, by: size).map { start in
            groups[start ..< min(start + size, groups.count)].joined(separator: " ")
        }
    }
}
