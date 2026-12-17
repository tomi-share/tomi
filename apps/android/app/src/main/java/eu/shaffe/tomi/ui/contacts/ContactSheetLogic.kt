package eu.shaffe.tomi.ui.contacts

import androidx.annotation.StringRes
import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.OfferState
import eu.shaffe.tomi.core.OutgoingOffer

/** What a card of the "Sent" list offers. */
enum class OfferAction {
    /** Takes the offer back: the recipient has not answered yet. */
    Withdraw,

    /**
     * Deletes the card from this device once the offer is finished (the swipe of the card, its menu and its accessibility action; no button); the
     * recipient's copy is never touched.
     */
    Dismiss,

    /** Nothing to do: the offer is still going. */
    None,
}

/** The one line that names a sent offer on its card. */
sealed interface OfferHeading {
    /** The title sent with it, or, for a message without one, its link or the first line of its text. */
    data class Title(val text: String) : OfferHeading {
        override fun toString(): String = "OfferHeading.Title(<redacted>)"
    }

    /** The first file name, and how many more files there are. */
    data class File(val name: String, val more: Int) : OfferHeading {
        override fun toString(): String = "OfferHeading.File(more=$more, <redacted>)"
    }

    /** Files whose names this device does not know (an offer another device of the person made): "3 files · 4.2 MB". */
    data class Count(val files: Int) : OfferHeading

    /** Hidden content, and how many files are in it: "Hidden content · 2 files · 4.2 MB". Nothing else of it is known, on any device. */
    data class Hidden(val files: Int) : OfferHeading

    /** A message this device knows nothing of (another device sent it, with no title): "Text". */
    data object Message : OfferHeading
}

/** What follows the state on a card of a sent offer. */
enum class OfferDetail {
    /** "expires in 6 d": the offer waits (uploading or for an answer) and the relay drops it then. */
    ExpiresIn,

    /** The time of the last change ("yesterday"): the offer is over. */
    ChangedAt,

    /** Nothing: a withdrawal that is not settled yet has no date to give. */
    None,
}

/**
 * The rules of the cards of the offers sent to contacts (the "Sent" list of a contact's sheet and the "Sent to contacts" section of the feed),
 * with no Android in them. One wording for every way an offer can end without an answer: "Not accepted" (a refusal, an offer that expired, a removed
 * or a blocked contact are the same to the sender, [OfferState.NotAccepted]).
 */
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

    /** What follows the state on the card: how long the offer waits, when it ended, or nothing. */
    fun detail(offer: OutgoingOffer): OfferDetail = when (offer.state) {
        OfferState.Pending, OfferState.Uploading -> OfferDetail.ExpiresIn
        OfferState.Accepted, OfferState.NotAccepted, OfferState.Failed -> OfferDetail.ChangedAt
        OfferState.Withdrawn -> if (isBeingWithdrawn(offer)) OfferDetail.None else OfferDetail.ChangedAt
    }

    /** The first file name the card shows, or null when this device does not know any (an offer another device of the person made). */
    fun firstName(offer: OutgoingOffer): String? = offer.names.firstOrNull { it.isNotBlank() }

    /**
     * What names the offer on its compact card: its title, else its first file name (and the number of the others), else, for a message with no
     * title, its link or the first line of its text. An offer another device made may only be known by its number of files.
     */
    fun heading(offer: OutgoingOffer): OfferHeading {
        if (offer.hidden) return OfferHeading.Hidden(offer.fileCount)
        offer.message.title?.trim()?.takeIf { it.isNotEmpty() }?.let { return OfferHeading.Title(it) }
        firstName(offer)?.let { return OfferHeading.File(it, (offer.fileCount - 1).coerceAtLeast(0)) }
        if (offer.fileCount > 0) return OfferHeading.Count(offer.fileCount)
        offer.message.url?.trim()?.takeIf { it.isNotEmpty() }?.let { return OfferHeading.Title(it) }
        firstLine(offer.message.text)?.let { return OfferHeading.Title(it) }
        return OfferHeading.Message
    }

    /** The first line of [text] that is not blank, trimmed; null when there is none. */
    fun firstLine(text: String?): String? = text?.lineSequence()?.map { it.trim() }?.firstOrNull { it.isNotEmpty() }

    /**
     * The files of the detail, names and sizes. A size is null when this device does not know it (another device sent the offer, which also
     * leaves all names but the first empty).
     */
    fun files(offer: OutgoingOffer): List<Pair<String, Long?>> =
        offer.names.mapIndexed { index, name -> name to offer.sizes.getOrNull(index) }.filter { it.first.isNotBlank() }

    /** The detail says that this device knows only part of the offer (its files or its message): another device of the person sent it. */
    fun knownInPart(offer: OutgoingOffer): Boolean =
        // Of hidden content no device says more than the number of files and their size: not a matter of which one sent it.
        !offer.hidden && (
            (offer.fileCount > 0 && offer.sizes.size < offer.fileCount) ||
                offer.names.any { it.isBlank() } ||
                (offer.hasMessage && offer.message.isEmpty)
            )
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
