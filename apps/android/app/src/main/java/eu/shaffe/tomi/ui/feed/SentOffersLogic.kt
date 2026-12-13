package eu.shaffe.tomi.ui.feed

import eu.shaffe.tomi.core.Contact
import eu.shaffe.tomi.core.OutgoingOffer

/**
 * A card of the "Sent to contacts" section: the offer and what this person calls the recipient now (null when that contact is not known any more).
 * The name is content: [toString] prints only the shape.
 */
data class SentOfferRow(val offer: OutgoingOffer, val recipientName: String?) {
    override fun toString(): String = "SentOfferRow(offer=$offer)"
}

/**
 * The rules of the "Sent to contacts" section of the feed, with no Android in them. The state, the date, "Withdraw" and "Clear" of a card are the
 * ones of the sheet of a contact ([eu.shaffe.tomi.ui.contacts.OfferCards]): the same wording, and "Not accepted" for every offer that ended without
 * an answer.
 */
object SentOffersLogic {
    /**
     * The cards, newest first as the core lists them: none while the relay does not offer contacts. Each knows its recipient by the name this person
     * gives them now.
     */
    fun rows(available: Boolean, offers: List<OutgoingOffer>, contacts: List<Contact>): List<SentOfferRow> {
        if (!available) return emptyList()
        val names = contacts.associate { it.peerSpaceId to it.petname }
        return offers.sortedByDescending { it.createdAt }.map { SentOfferRow(it, names[it.peerSpaceId]) }
    }

    /**
     * Whether the section is on screen: there is a card, and the feed is the whole feed (not filtered, not searched: the cards are not items, and
     * a filter or a search is about items).
     */
    fun showsSection(filter: FeedFilter, query: String, rows: List<SentOfferRow>): Boolean =
        rows.isNotEmpty() && filter == FeedFilter.All && query.isBlank()
}
