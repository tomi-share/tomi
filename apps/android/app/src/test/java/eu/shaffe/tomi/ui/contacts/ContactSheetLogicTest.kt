package eu.shaffe.tomi.ui.contacts

import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.OfferMessage
import eu.shaffe.tomi.core.OfferState
import eu.shaffe.tomi.core.OutgoingOffer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.Instant

/** The "Sent" cards of a contact's sheet and the name a person may type, with no Android in them. */
class ContactSheetLogicTest {
    private fun offer(
        state: OfferState,
        withdrawable: Boolean = false,
        names: List<String> = listOf("a.pdf"),
        dismissable: Boolean = state != OfferState.Uploading && state != OfferState.Pending,
    ) = OutgoingOffer(
        offerId = "offer-1",
        peerSpaceId = "peer",
        state = state,
        createdAt = Instant.EPOCH,
        changedAt = Instant.EPOCH,
        expiresAt = Instant.EPOCH,
        fileCount = names.size,
        totalBytes = 10L,
        names = names,
        withdrawable = withdrawable,
        dismissable = dismissable,
    )

    @Test
    fun `each state of an offer has its own words, and not accepted is the single wording`() {
        assertEquals(R.string.contact_offer_uploading, OfferCards.stateLabel(OfferState.Uploading))
        assertEquals(R.string.contact_offer_pending, OfferCards.stateLabel(OfferState.Pending))
        assertEquals(R.string.contact_offer_accepted, OfferCards.stateLabel(OfferState.Accepted))
        assertEquals(R.string.contacts_not_accepted, OfferCards.stateLabel(OfferState.NotAccepted))
        assertEquals(R.string.contact_offer_withdrawn, OfferCards.stateLabel(OfferState.Withdrawn))
        assertEquals(R.string.contact_offer_failed, OfferCards.stateLabel(OfferState.Failed))
        assertEquals(OfferState.entries.size, OfferState.entries.map { OfferCards.stateLabel(it) }.toSet().size)
    }

    @Test
    fun `an offer that can be taken back offers withdraw, one that can be cleared offers clear, any other nothing`() {
        assertEquals(OfferAction.Withdraw, OfferCards.action(offer(OfferState.Pending, withdrawable = true)))
        assertEquals(OfferAction.Withdraw, OfferCards.action(offer(OfferState.Uploading, withdrawable = true)))
        assertEquals(OfferAction.None, OfferCards.action(offer(OfferState.Pending)))
        assertEquals(OfferAction.None, OfferCards.action(offer(OfferState.Uploading)))
        for (finished in listOf(OfferState.Accepted, OfferState.NotAccepted, OfferState.Withdrawn, OfferState.Failed)) {
            assertEquals(finished.name, OfferAction.Dismiss, OfferCards.action(offer(finished)))
        }
    }

    @Test
    fun `a withdrawal that is not settled reads being withdrawn and offers nothing, a settled one reads withdrawn and offers clear`() {
        val unsettled = offer(OfferState.Withdrawn, dismissable = false)
        assertTrue(OfferCards.isBeingWithdrawn(unsettled))
        assertEquals(R.string.contact_offer_withdrawing, OfferCards.label(unsettled))
        assertEquals(OfferAction.None, OfferCards.action(unsettled))

        val settled = offer(OfferState.Withdrawn, dismissable = true)
        assertFalse(OfferCards.isBeingWithdrawn(settled))
        assertEquals(R.string.contact_offer_withdrawn, OfferCards.label(settled))
        assertEquals(OfferAction.Dismiss, OfferCards.action(settled))
    }

    @Test
    fun `only a withdrawn offer can be being withdrawn, the others keep the words of their state`() {
        for (state in OfferState.entries.filter { it != OfferState.Withdrawn }) {
            val offer = offer(state, dismissable = false)
            assertFalse(state.name, OfferCards.isBeingWithdrawn(offer))
            assertEquals(state.name, OfferCards.stateLabel(state), OfferCards.label(offer))
        }
    }

    @Test
    fun `the first name is the first one this device knows`() {
        assertEquals("a.pdf", OfferCards.firstName(offer(OfferState.Pending)))
        assertEquals("b.pdf", OfferCards.firstName(offer(OfferState.Pending, names = listOf("", "b.pdf"))))
        // An offer another device made: only some names are known.
        assertNull(OfferCards.firstName(offer(OfferState.Pending, names = listOf("", ""))))
        assertNull(OfferCards.firstName(offer(OfferState.Pending, names = emptyList())))
    }

    @Test
    fun `a typed name loses its control characters and is cut to 255 bytes`() {
        assertEquals("Léa", PetnameInput.clamp("Léa"))
        assertEquals("ab", PetnameInput.clamp("a\u0000b\n"))
        val long = "é".repeat(200)
        val clamped = PetnameInput.clamp(long)
        assertTrue(clamped.toByteArray(Charsets.UTF_8).size <= PetnameInput.MAX_BYTES)
        // 2 bytes each: 127 fit, the cut is never inside a character.
        assertEquals(127, clamped.length)
        // A character of four bytes is kept whole or left out.
        val emoji = PetnameInput.clamp("a" + "😀".repeat(100))
        assertTrue(emoji.toByteArray(Charsets.UTF_8).size <= PetnameInput.MAX_BYTES)
        assertEquals("a" + "😀".repeat(63), emoji)
    }

    @Test
    fun `the name sent to the core is trimmed, and a blank one is not sent`() {
        assertEquals("Léa", PetnameInput.submitted("  Léa  "))
        assertNull(PetnameInput.submitted("   "))
        assertNull(PetnameInput.submitted("\n\t"))
        assertNull(PetnameInput.submitted(""))
    }

    private fun sent(
        names: List<String> = emptyList(),
        message: OfferMessage = OfferMessage.NONE,
        sizes: List<Long> = names.map { 1L },
        fileCount: Int = names.size,
    ) = offer(OfferState.Pending, names = names).copy(fileCount = fileCount, message = message, hasMessage = !message.isEmpty, sizes = sizes)

    @Test
    fun aCardIsNamedByItsTitleThenItsFilesThenItsLinkThenItsText() {
        val all = OfferMessage(title = " Devis ", text = "Bonjour", url = "https://a.example")
        assertEquals(OfferHeading.Title("Devis"), OfferCards.heading(sent(listOf("a.pdf"), all)))
        assertEquals(OfferHeading.File("a.pdf", 2), OfferCards.heading(sent(listOf("a.pdf", "b.pdf", "c.pdf"), all.copy(title = null))))
        assertEquals(OfferHeading.Title("https://a.example"), OfferCards.heading(sent(message = all.copy(title = "  "))))
        assertEquals(OfferHeading.Title("Bonjour"), OfferCards.heading(sent(message = OfferMessage(text = "\n  \n Bonjour \nla suite"))))
    }

    @Test
    fun anOfferOfAnotherDeviceIsNamedByWhatIsKnownOfIt() {
        // Names unknown: the count. A message with no title known here: "Text".
        assertEquals(OfferHeading.Count(3), OfferCards.heading(sent(listOf("", "", ""), sizes = emptyList())))
        // Hidden content says that it is, whatever else the offer holds, and is not "known only in part": no device knows more.
        val hidden = sent(listOf("", ""), sizes = emptyList()).copy(hidden = true)
        assertEquals(OfferHeading.Hidden(2), OfferCards.heading(hidden))
        assertFalse(OfferCards.knownInPart(hidden))
        assertEquals(OfferHeading.Message, OfferCards.heading(offer(OfferState.Pending, names = emptyList()).copy(hasMessage = true)))
    }

    @Test
    fun theFirstLineOfATextIsItsFirstNonBlankLine() {
        assertEquals("deux", OfferCards.firstLine("  \n\tdeux \ntrois"))
        assertNull(OfferCards.firstLine(" \n "))
        assertNull(OfferCards.firstLine(null))
    }

    @Test
    fun theDetailListsTheKnownFilesWithTheirSizesAndSaysWhenItKnowsOnlyPart() {
        val mine = sent(listOf("a.pdf", "b.png"), sizes = listOf(5L, 6L))
        assertEquals(listOf("a.pdf" to 5L, "b.png" to 6L), OfferCards.files(mine))
        assertFalse(OfferCards.knownInPart(mine))
        assertFalse("a message alone is known whole", OfferCards.knownInPart(sent(message = OfferMessage(text = "x"))))
        val elsewhere = sent(listOf("a.pdf", ""), sizes = emptyList())
        assertEquals(listOf<Pair<String, Long?>>("a.pdf" to null), OfferCards.files(elsewhere))
        assertTrue(OfferCards.knownInPart(elsewhere))
        // A message sent from another device: this one knows only that there is one.
        assertTrue(OfferCards.knownInPart(offer(OfferState.Pending, names = emptyList()).copy(hasMessage = true)))
    }
}
