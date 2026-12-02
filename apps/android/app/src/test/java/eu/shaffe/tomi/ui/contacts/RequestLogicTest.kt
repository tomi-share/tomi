package eu.shaffe.tomi.ui.contacts

import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.ContactException
import eu.shaffe.tomi.core.ContactFailure
import eu.shaffe.tomi.core.ContactRequest
import eu.shaffe.tomi.core.RequestFile
import eu.shaffe.tomi.core.RequestPreview
import eu.shaffe.tomi.core.RequestSender
import eu.shaffe.tomi.core.RequestStatus
import eu.shaffe.tomi.core.VerificationLevel
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.Duration
import java.time.Instant

/** The rules of the Requests screen: order, expansion, the warnings that cannot be skipped, the keep flag, and what Accept needs. */
class RequestLogicTest {
    private val t0 = Instant.parse("2026-12-01T10:00:00Z")
    private val lea = RequestSender("peer-lea", "Léa", VerificationLevel.InPerson, fromNewDevice = false)
    private val newDeviceOfLea = lea.copy(fromNewDevice = true)

    private fun preview(vararg names: String, keep: Duration? = null) =
        RequestPreview(names.map { RequestFile(it, 10L) }, 10L * names.size, keep)

    private fun request(
        id: String,
        status: RequestStatus = RequestStatus.Pending,
        at: Instant = t0,
        from: RequestSender? = lea,
        preview: RequestPreview? = preview("devis.pdf"),
        handledElsewhere: Boolean = false,
        reason: String? = null,
    ) = ContactRequest(id, from, status, at, at.plus(Duration.ofDays(7)), handledElsewhere, reason, null, preview)

    // --- Order and sections ------------------------------------------------------------------------------------------------

    @Test
    fun theRequestsAreNewestFirstWhateverOrderTheCoreGave() {
        val list = listOf(request("old", at = t0), request("new", at = t0.plusSeconds(60)), request("mid", at = t0.plusSeconds(30)))
        assertEquals(listOf("new", "mid", "old"), RequestLogic.newestFirst(list).map { it.offerId })
    }

    @Test
    fun openAndAnsweredAreTwoSectionsAndNothingIsInBoth() {
        val list = listOf(
            request("p", RequestStatus.Pending), request("a", RequestStatus.Accepting), request("ok", RequestStatus.Accepted),
            request("no", RequestStatus.Refused), request("rej", RequestStatus.Rejected), request("exp", RequestStatus.Expired),
        )
        assertEquals(setOf("p", "a"), RequestLogic.open(list).map { it.offerId }.toSet())
        assertEquals(setOf("ok", "no", "rej", "exp"), RequestLogic.answered(list).map { it.offerId }.toSet())
    }

    @Test
    fun theCounterCountsOnlyWhatWaitsForAnAnswer() {
        val list = listOf(request("p1"), request("p2"), request("a", RequestStatus.Accepting), request("done", RequestStatus.Accepted))
        assertEquals(2, RequestLogic.pendingCount(list))
        assertEquals(0, RequestLogic.pendingCount(emptyList()))
    }

    // --- Which card is expanded --------------------------------------------------------------------------------------------

    @Test
    fun theFirstPendingRequestIsExpandedAndTheOthersCollapsed() {
        val open = RequestLogic.open(listOf(request("old", at = t0), request("new", at = t0.plusSeconds(5))))
        assertEquals("new", RequestLogic.expandedId(open, chosen = null))
    }

    @Test
    fun aCardThePersonOpenedStaysOpenAndAGoneOneFallsBackToTheFirst() {
        val open = RequestLogic.open(listOf(request("old", at = t0), request("new", at = t0.plusSeconds(5))))
        assertEquals("old", RequestLogic.expandedId(open, chosen = "old"))
        assertEquals("new", RequestLogic.expandedId(open, chosen = "answered-meanwhile"))
        assertNull(RequestLogic.expandedId(emptyList(), chosen = "x"))
    }

    @Test
    fun aRequestBeingAcceptedIsExpandedWhenItIsTheOnlyOne() {
        val open = RequestLogic.open(listOf(request("a", RequestStatus.Accepting)))
        assertEquals("a", RequestLogic.expandedId(open, chosen = null))
    }

    // --- Warnings: computed from the request, never skipped -----------------------------------------------------------------

    @Test
    fun aPlainRequestFromAKnownDeviceHasNoWarning() {
        assertEquals(emptyList<RequestWarning>(), RequestLogic.warnings(request("r")))
    }

    @Test
    fun aRequestFromANewDeviceWarnsEvenWhenEverythingElseIsFine() {
        assertEquals(listOf(RequestWarning.NewDevice), RequestLogic.warnings(request("r", from = newDeviceOfLea)))
    }

    @Test
    fun aProgramInTheFilesWarns() {
        assertEquals(listOf(RequestWarning.Executable), RequestLogic.warnings(request("r", preview = preview("notes.pdf", "invoice.pdf.exe"))))
        assertEquals(emptyList<RequestWarning>(), RequestLogic.warnings(request("r", preview = preview("a.tar.gz", "b.pdf"))))
    }

    @Test
    fun aRequestThatCouldNotBeAttributedWarnsAsAnUnknownSender() {
        assertEquals(listOf(RequestWarning.UnknownSender), RequestLogic.warnings(request("r", from = null)))
    }

    @Test
    fun theWarningsAddUpInTheOrderTheyAreShown() {
        val all = request("r", from = newDeviceOfLea, preview = preview("setup.msi"))
        assertEquals(listOf(RequestWarning.NewDevice, RequestWarning.Executable), RequestLogic.warnings(all))
        assertEquals(
            listOf(RequestWarning.UnknownSender, RequestWarning.Executable),
            RequestLogic.warnings(request("u", from = null, preview = preview("a.sh"))),
        )
    }

    @Test
    fun theWarningsOfACardDoNotDependOnWhatThePersonDid() {
        val risky = request("r", from = newDeviceOfLea, preview = preview("setup.exe", keep = Duration.ofDays(7)))
        val expected = listOf(RequestWarning.NewDevice, RequestWarning.Executable)
        for (expanded in listOf(true, false)) for (keep in listOf(true, false)) for (working in listOf(true, false)) {
            val card = RequestCardState(risky, expanded = expanded, keep = keep, working = working, contactSuspended = false)
            assertEquals(expected, card.warnings)
        }
    }

    // --- The keep flag -----------------------------------------------------------------------------------------------------

    @Test
    fun theKeepTimeAppliesOnlyWhenTickedAndSuggested() {
        val suggested = request("s", preview = preview("a.pdf", keep = Duration.ofDays(7)))
        val none = request("n", preview = preview("a.pdf", keep = null))
        assertTrue(RequestLogic.keepApplies(suggested, ticked = true))
        // The default: the copies never expire.
        assertFalse(RequestLogic.keepApplies(suggested, ticked = false))
        // A tick that outlived its suggestion (it vanished from the request) never becomes an expiry.
        assertFalse(RequestLogic.keepApplies(none, ticked = true))
        assertFalse(RequestLogic.keepApplies(request("p", preview = null), ticked = true))
    }

    // --- What Accept, Refuse and Block need --------------------------------------------------------------------------------

    @Test
    fun aPendingRequestCanBeAcceptedRefusedAndItsSenderBlocked() {
        val r = request("r")
        assertTrue(RequestLogic.canAccept(r, contactSuspended = false, working = false))
        assertTrue(RequestLogic.canRefuse(r, working = false))
        assertTrue(RequestLogic.canBlock(r, working = false))
    }

    @Test
    fun acceptIsOffWhileThisDeviceImports() {
        val r = request("r", RequestStatus.Accepting)
        assertFalse(RequestLogic.canAccept(r, contactSuspended = false, working = false))
        assertFalse(RequestLogic.canRefuse(r, working = false))
        assertFalse(RequestLogic.canBlock(r, working = false))
    }

    @Test
    fun acceptIsOffWhileAnotherDeviceAcceptsButTheRequestCanStillBeRefused() {
        val r = request("r", handledElsewhere = true)
        assertFalse(RequestLogic.canAccept(r, contactSuspended = false, working = false))
        assertTrue(RequestLogic.canRefuse(r, working = false))
    }

    @Test
    fun acceptIsOffForASuspendedContact() {
        assertFalse(RequestLogic.canAccept(request("r"), contactSuspended = true, working = false))
    }

    @Test
    fun everyButtonWaitsWhileACallOfTheScreenRuns() {
        val r = request("r")
        assertFalse(RequestLogic.canAccept(r, contactSuspended = false, working = true))
        assertFalse(RequestLogic.canRefuse(r, working = true))
        assertFalse(RequestLogic.canBlock(r, working = true))
    }

    @Test
    fun aRequestThatCouldNotBeAttributedCannotBeAccepted() {
        val unknown = request("r", from = null)
        assertFalse(RequestLogic.canAccept(unknown, contactSuspended = false, working = false))
        // It can still be refused.
        assertTrue(RequestLogic.canRefuse(unknown, working = false))
    }

    @Test
    fun aRequestWithoutAContactHasNoOneToBlock() {
        assertFalse(RequestLogic.canBlock(request("r", from = null), working = false))
    }

    @Test
    fun theStateOfACardAppliesTheRules() {
        val r = request("r", handledElsewhere = true)
        val card = RequestCardState(r, expanded = true, keep = false, working = false, contactSuspended = false)
        assertFalse(card.canAccept)
        assertTrue(card.canRefuse)
        assertTrue(card.canBlock)
        assertFalse(card.copy(request = request("r"), contactSuspended = true).canAccept)
        assertTrue(card.copy(request = request("r")).canAccept)
    }

    // --- Answered requests -------------------------------------------------------------------------------------------------

    @Test
    fun anAnsweredRequestReadsAsWhatItBecame() {
        assertEquals(AnsweredLine.Accepted, RequestLogic.answeredLine(request("a", RequestStatus.Accepted)))
        assertEquals(AnsweredLine.Refused, RequestLogic.answeredLine(request("b", RequestStatus.Refused)))
        assertEquals(AnsweredLine.Expired, RequestLogic.answeredLine(request("c", RequestStatus.Expired)))
    }

    @Test
    fun everyAutomaticRefusalReadsTheSameButTheHiddenOne() {
        // Whatever the stable reason, the person is told one thing: it could not be verified. The reason is not shown.
        for (reason in listOf("offer_stale", "offer_malformed", "offer_unsupported", "offer_sender_unknown", "offer_decryption_failed", "something_new")) {
            assertEquals(reason, AnsweredLine.RejectedUnverified, RequestLogic.answeredLine(request("r", RequestStatus.Rejected, reason = reason)))
        }
        assertEquals(
            AnsweredLine.RejectedHiddenContent,
            RequestLogic.answeredLine(request("h", RequestStatus.Rejected, reason = "offer_secret_refused")),
        )
    }

    @Test
    fun aRequestClosedWithItsContactReadsAsARefusal() {
        // Removing or blocking a contact closes its open requests as local refusals, with no reason: not "could not be verified".
        assertEquals(AnsweredLine.Refused, RequestLogic.answeredLine(request("r", RequestStatus.Rejected, reason = null)))
    }

    @Test
    fun eachLineHasItsOwnWords() {
        val labels = AnsweredLine.entries.map(RequestLogic::answeredLabel)
        assertEquals(labels.size, labels.toSet().size)
        assertEquals(R.string.requests_rejected, RequestLogic.answeredLabel(AnsweredLine.RejectedUnverified))
        assertEquals(R.string.requests_rejected_hidden, RequestLogic.answeredLabel(AnsweredLine.RejectedHiddenContent))
    }

    // --- Messages ----------------------------------------------------------------------------------------------------------

    @Test
    fun aRequestAnotherDeviceIsAcceptingHasItsOwnMessage() {
        assertEquals(R.string.requests_error_claimed, RequestLogic.failureMessage(ContactFailure.Claimed))
        assertEquals(R.string.requests_error_claimed, RequestLogic.failureMessage(ContactException(ContactFailure.Claimed)))
    }

    @Test
    fun aTransferThatEndedReadsAlreadyOverNotNotAccepted() {
        for (failure in listOf(ContactFailure.OfferExpired, ContactFailure.Closed, ContactFailure.OfferNotFound, ContactFailure.NotAccepted)) {
            assertEquals(failure.name, R.string.contacts_error_offer_over, RequestLogic.failureMessage(failure))
        }
    }

    @Test
    fun theOtherFailuresKeepTheirUsualMessage() {
        assertEquals(ContactMessages.of(ContactFailure.Network), RequestLogic.failureMessage(ContactFailure.Network))
        assertEquals(R.string.contacts_error_unexpected, RequestLogic.failureMessage(IllegalStateException("x")))
    }

    @Test
    fun theFooterLimitsAreTheOnesOfTheSpec() {
        // spec/contacts-v1.md 6.1: 5 offers per link, 7 days.
        assertEquals(5, RequestLogic.MAX_PENDING_PER_CONTACT)
        assertEquals(7, RequestLogic.OFFER_LIFETIME_DAYS)
    }
}
