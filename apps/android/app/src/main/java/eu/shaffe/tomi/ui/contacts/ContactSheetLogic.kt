package eu.shaffe.tomi.ui.contacts

import androidx.annotation.StringRes
import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.OfferState
import eu.shaffe.tomi.core.OutgoingOffer

/** What a card of the "Sent" list offers. */
enum class OfferAction {
    /** Takes the offer back: the recipient has not answered yet. */
    Withdraw,

    /** Clears the card from this device once the offer is finished; the recipient's copy is never touched. */
    Dismiss,

    /** Nothing to do: the offer is still going. */
    None,
}

/** The rules of the "Sent" list of a contact's sheet, with no Android in them. */
object OfferCards {
    /** The one line that says where a sent offer stands. It is the state of the offer, never what the recipient did with the files. */
    @StringRes
    fun stateLabel(state: OfferState): Int = when (state) {
        OfferState.Uploading -> R.string.contact_offer_uploading
        OfferState.Pending -> R.string.contact_offer_pending
        OfferState.Accepted -> R.string.contact_offer_accepted
        // Refused, ended, removed, blocked: one answer, and the same words as the failure of a send (ContactMessages).
        OfferState.NotAccepted -> R.string.contacts_not_accepted
        OfferState.Withdrawn -> R.string.contact_offer_withdrawn
        OfferState.Failed -> R.string.contact_offer_failed
    }

    /** A withdrawal that the core has not settled at the relay yet: the offer reads "Withdrawn" but cannot be cleared until the next sync. */
    fun isBeingWithdrawn(offer: OutgoingOffer): Boolean = offer.state == OfferState.Withdrawn && !offer.dismissable

    /** The words of the card: the state of the offer, or "Being withdrawn" while its withdrawal is not settled. */
    @StringRes
    fun label(offer: OutgoingOffer): Int = if (isBeingWithdrawn(offer)) R.string.contact_offer_withdrawing else stateLabel(offer.state)

    /**
     * What the card offers: "Withdraw" while the core says the offer can be taken back, "Clear" only when the core says it can be cleared now
     * ([OutgoingOffer.dismissable]), nothing otherwise (the offer is still going, or its withdrawal is being settled).
     */
    fun action(offer: OutgoingOffer): OfferAction = when {
        offer.withdrawable -> OfferAction.Withdraw
        offer.dismissable -> OfferAction.Dismiss
        else -> OfferAction.None
    }

    /** The first file name the card shows, or null when this device does not know any (an offer another device of the person made). */
    fun firstName(offer: OutgoingOffer): String? = offer.names.firstOrNull { it.isNotBlank() }
}

/** What a person may type as the name of a contact: 1 to 255 bytes (UTF-8), no control character (the core refuses anything else). */
object PetnameInput {
    const val MAX_BYTES = 255

    /**
     * [raw] as it can be kept while typing: control characters removed, then cut so that it fits in [MAX_BYTES], never inside a character.
     * Whitespace around the name is left alone while typing; [submitted] trims it.
     */
    fun clamp(raw: String): String {
        val out = StringBuilder()
        var bytes = 0
        var i = 0
        while (i < raw.length) {
            val cp = raw.codePointAt(i)
            i += Character.charCount(cp)
            if (Character.isISOControl(cp)) continue
            val size = String(Character.toChars(cp)).toByteArray(Charsets.UTF_8).size
            if (bytes + size > MAX_BYTES) break
            bytes += size
            out.appendCodePoint(cp)
        }
        return out.toString()
    }

    /** The name to send to the core, or null when there is nothing to save (blank). */
    fun submitted(raw: String): String? = clamp(raw).trim().takeIf { it.isNotEmpty() }
}
