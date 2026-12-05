package eu.shaffe.tomi.ui.contacts

import androidx.annotation.StringRes
import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.ContactException
import eu.shaffe.tomi.core.ContactFailure
import eu.shaffe.tomi.core.ContactRequest
import eu.shaffe.tomi.core.RequestStatus

/**
 * What a request must tell the person before they can consent. Each one is on the card of an open request and cannot be dismissed or
 * skipped: the card with the buttons is the card with the warnings (`spec/contacts-v1.md` 7.2, `docs/contacts-direct-sharing.md` 13.6).
 */
enum class RequestWarning {
    /** The core could not attribute the request to a contact (it was judged before its signature verified). */
    UnknownSender,

    /** Signed by a device of the contact that nobody confirmed yet. */
    NewDevice,

    /** At least one file is a program or a script ([ExecutableNames]). */
    Executable,
}

/** How an answered request reads in the "Answered" section. */
enum class AnsweredLine {
    Accepted,
    Refused,
    Expired,

    /** Refused by this device without asking, for a reason that could not be verified: one line for all of them, the reason is not shown. */
    RejectedUnverified,

    /** The offer carried a hidden item, which is never received. */
    RejectedHiddenContent,
}

/** The rules of the Requests screen, with no Android in them (the strings are resource ids). */
object RequestLogic {
    /** The limits the footer states: what the relay keeps for one contact, and how long an unanswered offer lives (`spec/contacts-v1.md` 6.1). */
    const val MAX_PENDING_PER_CONTACT = 5
    const val OFFER_LIFETIME_DAYS = 7

    /** The stable code the core gives a refusal because the offer carried a hidden item. */
    const val REASON_HIDDEN_CONTENT = "offer_secret_refused"

    /** Newest first, whatever order the core gave (a request that came later sorts first; equal times keep the core's order). */
    fun newestFirst(requests: List<ContactRequest>): List<ContactRequest> = requests.sortedByDescending { it.receivedAt }

    /** A request that still waits for an answer, or whose files this device is importing. */
    fun isOpen(request: ContactRequest): Boolean = request.status == RequestStatus.Pending || request.status == RequestStatus.Accepting

    /** The open requests, newest first. */
    fun open(requests: List<ContactRequest>): List<ContactRequest> = newestFirst(requests).filter(::isOpen)

    /** The answered ones (accepted, refused, refused without asking, expired), newest first. */
    fun answered(requests: List<ContactRequest>): List<ContactRequest> = newestFirst(requests).filterNot(::isOpen)

    /** What the counters (the title, the contacts row, the banner of the feed, the notification) count: requests that wait for an answer. */
    fun pendingCount(requests: List<ContactRequest>): Int = requests.count { it.status == RequestStatus.Pending }

    /**
     * The card that is expanded: the one the person opened if it is still open, else the first pending request (the newest), else the first
     * open one. The others are collapsed, and only an expanded card has the buttons.
     */
    fun expandedId(open: List<ContactRequest>, chosen: String?): String? =
        open.firstOrNull { it.offerId == chosen }?.offerId
            ?: open.firstOrNull { it.status == RequestStatus.Pending }?.offerId
            ?: open.firstOrNull()?.offerId

    /** The warnings of [request], in the order they are shown. Computed from what the core says, never from what the person did. */
    fun warnings(request: ContactRequest): List<RequestWarning> = buildList {
        if (request.from == null) add(RequestWarning.UnknownSender)
        if (request.from?.fromNewDevice == true) add(RequestWarning.NewDevice)
        if (request.preview?.files?.any { ExecutableNames.isExecutable(it.name) } == true) add(RequestWarning.Executable)
    }

    /** Whether a file name is shown with the "program" mark. */
    fun isProgram(name: String): Boolean = ExecutableNames.isExecutable(name)

    /**
     * Whether the accepted copies get the sender's suggested keep time. Only when the person ticked the box AND the sender suggested one: the
     * box is not shown otherwise, and a stale tick must never turn into an expiry. The default is no expiry.
     */
    fun keepApplies(request: ContactRequest, ticked: Boolean): Boolean = ticked && request.preview?.keepSuggestion != null

    /**
     * Accept is off while this device is importing (status [RequestStatus.Accepting]) or a call of this screen is running, while another device
     * of the person is accepting it, while the link with the contact is suspended (nothing is accepted from a suspended contact), and for a
     * request that could not be attributed to a contact (`spec/contacts-v1.md` 7.3: an unauthenticated refusal is not attributed, and nothing
     * unattributed is imported: a safety net, the core refuses such a request already).
     */
    fun canAccept(request: ContactRequest, contactSuspended: Boolean, working: Boolean): Boolean =
        request.status == RequestStatus.Pending && request.from != null && !request.handledElsewhere && !contactSuspended && !working

    /** Refuse stays possible while another device is accepting; it is not once this device holds the claim, or while a call runs. */
    fun canRefuse(request: ContactRequest, working: Boolean): Boolean = request.status == RequestStatus.Pending && !working

    /** Block needs a contact: a request that could not be attributed has none to block. */
    fun canBlock(request: ContactRequest, working: Boolean): Boolean = canRefuse(request, working) && request.from != null

    /**
     * The line of an answered request. A request this device refused without asking has several stable reasons, all of which read "could not be
     * verified" (the sender, the relay or this device's clock may be at fault: nothing to act on), except the hidden item. A local refusal with
     * no reason is what a removed or blocked contact leaves behind: it reads as a refusal.
     */
    fun answeredLine(request: ContactRequest): AnsweredLine = when (request.status) {
        RequestStatus.Accepted -> AnsweredLine.Accepted
        RequestStatus.Refused -> AnsweredLine.Refused
        RequestStatus.Expired -> AnsweredLine.Expired
        RequestStatus.Rejected -> when {
            request.reason == REASON_HIDDEN_CONTENT -> AnsweredLine.RejectedHiddenContent
            request.reason == null -> AnsweredLine.Refused
            else -> AnsweredLine.RejectedUnverified
        }
        // Not an answer: an open request is never listed as answered. A harmless reading if it ever is.
        RequestStatus.Pending, RequestStatus.Accepting -> AnsweredLine.Refused
    }

    @StringRes
    fun answeredLabel(line: AnsweredLine): Int = when (line) {
        AnsweredLine.Accepted -> R.string.requests_status_accepted
        AnsweredLine.Refused -> R.string.requests_status_refused
        AnsweredLine.Expired -> R.string.requests_status_expired
        AnsweredLine.RejectedUnverified -> R.string.requests_rejected
        AnsweredLine.RejectedHiddenContent -> R.string.requests_rejected_hidden
    }

    /**
     * What the person is told when a call of the screen does not go through. It is the recipient's point of view, unlike [ContactMessages]
     * (the sender's): an offer that ended reads "already over", and a request another device is accepting says so, instead of "can't be
     * withdrawn". Nothing here names a contact or a file.
     */
    @StringRes
    fun failureMessage(failure: ContactFailure): Int = when (failure) {
        ContactFailure.Claimed -> R.string.requests_error_claimed
        ContactFailure.OfferExpired, ContactFailure.Closed, ContactFailure.OfferNotFound, ContactFailure.NotAccepted ->
            R.string.contacts_error_offer_over
        else -> ContactMessages.of(failure)
    }

    @StringRes
    fun failureMessage(failure: Throwable): Int =
        if (failure is ContactException) failureMessage(failure.reason) else ContactMessages.of(failure)
}
