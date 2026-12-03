import Foundation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/ui/contacts/ContactSheetLogic.kt: the cards of the "Sent" list of a contact's
// page and the name a person may type, with no UI in them. Where Kotlin returns a string resource, Swift returns the key of
// `Localizable.xcstrings` (the same names), which the screen resolves.

/// What a card of the "Sent" list offers.
public enum OfferAction: Sendable, Hashable {
    /// Takes the offer back: the recipient has not answered yet.
    case withdraw
    /// Clears the card from this device once the offer is finished; the recipient's copy is never touched.
    case dismiss
    /// Nothing to do: the offer is still going.
    case none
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
