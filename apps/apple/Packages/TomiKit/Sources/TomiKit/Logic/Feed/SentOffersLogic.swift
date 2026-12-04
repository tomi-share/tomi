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
    /// Whether "Send to a contact" is offered on an item: the relay offers contacts (`contactsAvailable`), the item can be read, is not
    /// hidden (neither a secret nor "After reading", which is hidden content too) and is FILES and nothing else: no title, no text, no link.
    /// The same rules as the core (`send_item_to_contact`: `secret_not_allowed`, `offer_files_only`), which refuses the others on its own;
    /// this only keeps a menu from offering what would fail.
    public static func canSendItem(_ item: TomiItem, contactsAvailable: Bool) -> Bool {
        guard contactsAvailable, item.isReadable, !item.secret, item.readPolicy == .normal, !item.attachments.isEmpty else { return false }
        guard (item.title ?? "").isEmpty, (item.url ?? "").isEmpty else { return false }
        guard let text = item.text else { return true }
        // No text in any of its flavours (the core counts a flavour that is empty as none).
        return text.plain.isEmpty && (text.html ?? "").isEmpty && (text.markdown ?? "").isEmpty
    }
}
