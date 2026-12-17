import Foundation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/ui/feed/SentOffersLogic.kt and of `ItemMenuLogic.canSendToContact`.

/// A card of the "Sent to contacts" section: the offer and what this person calls the recipient now (nil when that contact is not known any
/// more). The name is content: the description, the debug description and the mirror print only the shape, like the model of the contacts.
public struct SentOfferRow: Sendable, Hashable, Identifiable, CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public let offer: OutgoingOffer
    public let recipientName: String?

    public var id: String { offer.offerId }

    public init(offer: OutgoingOffer, recipientName: String?) {
        self.offer = offer
        self.recipientName = recipientName
    }

    public var description: String { "SentOfferRow(offer=\(offer))" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { Mirror(self, children: [], displayStyle: .struct) }
}

/// The rules of the "Sent to contacts" section of the feed. The state, the date, "Withdraw" and "Clear" of a card are the ones of the page
/// of a contact (`OfferCards`): the same wording, and "Not accepted" for every offer that ended without an answer.
public enum SentOffersLogic {
    /// The cards, newest first: none while the relay does not offer contacts. Each knows its recipient by the name this person gives them
    /// now.
    public static func rows(available: Bool, offers: [OutgoingOffer], contacts: [Contact]) -> [SentOfferRow] {
        guard available else { return [] }
        var names: [String: String] = [:]
        for contact in contacts { names[contact.peerSpaceId] = contact.petname }
        return offers.enumerated()
            .sorted { a, b in a.element.createdAt != b.element.createdAt ? a.element.createdAt > b.element.createdAt : a.offset < b.offset }
            .map { SentOfferRow(offer: $0.element, recipientName: names[$0.element.peerSpaceId]) }
    }

    /// Whether the section is on screen: there is a card, and the feed is the whole feed (not filtered, not searched: the cards are not
    /// items, and a filter or a search is about items).
    public static func showsSection(filter: FeedFilter, query: String, rows: [SentOfferRow]) -> Bool {
        !rows.isEmpty && filter == .all && query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
}

public enum ContactSending {
    /// Whether "Send to a contact" is offered on an item: the relay offers contacts (`contactsAvailable`), the item can be read and is not
    /// "After reading" (reading it once erases it: it is never sent on). A contact receives a title, a text, a link, files, or any of them. A
    /// hidden item goes too, hidden, after a confirmation and an authentication (`RecipientLogic.needsConfirmation`). The same rule as the
    /// core (`send_hidden_item_to_contact`: `secret_not_allowed`); this only keeps a menu from offering what would fail.
    public static func canSendItem(_ item: TomiItem, contactsAvailable: Bool) -> Bool {
        contactsAvailable && item.isReadable && item.readPolicy == .normal
    }
}
