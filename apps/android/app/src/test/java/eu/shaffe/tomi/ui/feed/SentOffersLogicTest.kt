package eu.shaffe.tomi.ui.feed

import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.FakeContactsCore.Companion.PEER_A
import eu.shaffe.tomi.core.FakeContactsCore.Companion.fakeContact
import eu.shaffe.tomi.core.OfferState
import eu.shaffe.tomi.core.OutgoingOffer
import eu.shaffe.tomi.ui.contacts.OfferAction
import eu.shaffe.tomi.ui.contacts.OfferCards
import eu.shaffe.tomi.ui.contacts.OfferDetail
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.Duration
import java.time.Instant

/** The "Sent to contacts" section of the feed: who is shown, in which state, and what a card offers. */
class SentOffersLogicTest {
    private val base = Instant.parse("2026-12-01T10:00:00Z")
    private val peerB = "99999999-2222-4333-8444-555555555555"

    private fun offer(
        id: String,
        state: OfferState,
        peer: String = PEER_A,
        created: Instant = base,
        withdrawable: Boolean = state == OfferState.Pending,
        dismissable: Boolean = state != OfferState.Pending && state != OfferState.Uploading,
        names: List<String> = listOf("devis.pdf"),
    ) = OutgoingOffer(
        offerId = id,
        peerSpaceId = peer,
        state = state,
        createdAt = created,
        changedAt = created,
        expiresAt = created.plus(Duration.ofDays(7)),
        fileCount = names.size,
        totalBytes = 10L * names.size,
        names = names,
        withdrawable = withdrawable,
        dismissable = dismissable,
    )

    // --- the rows ---

    @Test
    fun `the section is empty while contacts are not offered`() {
        assertTrue(SentOffersLogic.rows(false, listOf(offer("1", OfferState.Pending)), listOf(fakeContact())).isEmpty())
    }

    @Test
    fun `the cards are newest first and know their recipient by the name given now`() {
        val rows = SentOffersLogic.rows(
            available = true,
            offers = listOf(
                offer("old", OfferState.Accepted, created = base),
                offer("new", OfferState.Pending, peer = peerB, created = base.plusSeconds(60)),
            ),
            contacts = listOf(fakeContact(PEER_A, "Léa"), fakeContact(peerB, "Marc")),
        )
        assertEquals(listOf("new", "old"), rows.map { it.offer.offerId })
        assertEquals(listOf("Marc", "Léa"), rows.map { it.recipientName })
    }

    @Test
    fun `a contact that is not known any more leaves the name empty`() {
        val rows = SentOffersLogic.rows(true, listOf(offer("1", OfferState.NotAccepted)), emptyList())
        assertNull(rows.single().recipientName)
    }

    @Test
    fun `a row never prints a name`() {
        val rows = SentOffersLogic.rows(true, listOf(offer("1", OfferState.Pending, names = listOf("devis-confidentiel.pdf"))), listOf(fakeContact(PEER_A, "Léa")))
        assertFalse(rows.single().toString().contains("Léa"))
        assertFalse(rows.single().toString().contains("devis"))
    }

    @Test
    fun `the section is hidden when there is no card, and while the feed is filtered or searched`() {
        val rows = SentOffersLogic.rows(true, listOf(offer("1", OfferState.Pending)), listOf(fakeContact()))
        assertTrue(SentOffersLogic.showsSection(FeedFilter.All, "", rows))
        assertFalse(SentOffersLogic.showsSection(FeedFilter.All, "", emptyList()))
        assertFalse(SentOffersLogic.showsSection(FeedFilter.Files, "", rows))
        assertFalse(SentOffersLogic.showsSection(FeedFilter.All, "devis", rows))
        assertTrue("a blank search is no search", SentOffersLogic.showsSection(FeedFilter.All, "  ", rows))
    }

    // --- the state of a card ---

    @Test
    fun `each state has its words`() {
        assertEquals(R.string.contact_offer_uploading, OfferCards.label(offer("1", OfferState.Uploading)))
        assertEquals(R.string.contact_offer_pending, OfferCards.label(offer("1", OfferState.Pending)))
        assertEquals(R.string.contact_offer_accepted, OfferCards.label(offer("1", OfferState.Accepted)))
        assertEquals(R.string.contact_offer_withdrawn, OfferCards.label(offer("1", OfferState.Withdrawn)))
        assertEquals(R.string.contact_offer_failed, OfferCards.label(offer("1", OfferState.Failed)))
    }

    @Test
    fun `a refusal, an expiry, a removed or a blocked contact all read Not accepted`() {
        // The core folds them into one state, the sender is never told which; the card has one wording for it, the same as a failed send.
        val states = OfferState.entries.filter { OfferCards.label(offer("1", it)) == R.string.contacts_not_accepted }
        assertEquals(listOf(OfferState.NotAccepted), states)
        assertEquals(R.string.contacts_not_accepted, OfferCards.stateLabel(OfferState.NotAccepted))
    }

    @Test
    fun `a withdrawal that is not settled reads Being withdrawn and offers nothing`() {
        val unsettled = offer("1", OfferState.Withdrawn, withdrawable = false, dismissable = false)
        assertTrue(OfferCards.isBeingWithdrawn(unsettled))
        assertEquals(R.string.contact_offer_withdrawing, OfferCards.label(unsettled))
        assertEquals(OfferAction.None, OfferCards.action(unsettled))
        assertEquals(OfferDetail.None, OfferCards.detail(unsettled))

        val settled = unsettled.copy(dismissable = true)
        assertFalse(OfferCards.isBeingWithdrawn(settled))
        assertEquals(R.string.contact_offer_withdrawn, OfferCards.label(settled))
        assertEquals(OfferDetail.ChangedAt, OfferCards.detail(settled))
    }

    @Test
    fun `a card that waits shows how long it lives, a finished one when it ended`() {
        assertEquals(OfferDetail.ExpiresIn, OfferCards.detail(offer("1", OfferState.Pending)))
        assertEquals(OfferDetail.ExpiresIn, OfferCards.detail(offer("1", OfferState.Uploading)))
        assertEquals(OfferDetail.ChangedAt, OfferCards.detail(offer("1", OfferState.Accepted)))
        assertEquals(OfferDetail.ChangedAt, OfferCards.detail(offer("1", OfferState.NotAccepted)))
        assertEquals(OfferDetail.ChangedAt, OfferCards.detail(offer("1", OfferState.Failed)))
    }

    // --- Withdraw and Clear ---

    @Test
    fun `an offer waiting for an answer can be withdrawn and not cleared`() {
        assertEquals(OfferAction.Withdraw, OfferCards.action(offer("1", OfferState.Pending)))
    }

    @Test
    fun `an offer that is still going has no button`() {
        assertEquals(OfferAction.None, OfferCards.action(offer("1", OfferState.Uploading)))
    }

    @Test
    fun `a finished offer can be cleared, and only when the core says so`() {
        for (state in listOf(OfferState.Accepted, OfferState.NotAccepted, OfferState.Failed, OfferState.Withdrawn)) {
            assertEquals("$state", OfferAction.Dismiss, OfferCards.action(offer("1", state)))
            assertEquals("$state: not dismissable, no Clear", OfferAction.None, OfferCards.action(offer("1", state, dismissable = false)))
        }
    }

    @Test
    fun `the first name is shown when this device knows one`() {
        assertEquals("devis.pdf", OfferCards.firstName(offer("1", OfferState.Pending)))
        // An offer another device made: only the first name is known, the others are empty; and with none the card says how many files.
        assertEquals("a.pdf", OfferCards.firstName(offer("1", OfferState.Pending, names = listOf("a.pdf", "", ""))))
        assertNull(OfferCards.firstName(offer("1", OfferState.Pending, names = listOf("", ""))))
    }
}
