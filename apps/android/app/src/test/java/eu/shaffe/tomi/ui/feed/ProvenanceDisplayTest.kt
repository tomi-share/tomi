package eu.shaffe.tomi.ui.feed

import eu.shaffe.tomi.core.Attachment
import eu.shaffe.tomi.core.DeliveryState
import eu.shaffe.tomi.core.DeliveryStatus
import eu.shaffe.tomi.core.DeviceDelivery
import eu.shaffe.tomi.core.DeviceRef
import eu.shaffe.tomi.core.ItemContent
import eu.shaffe.tomi.core.Provenance
import eu.shaffe.tomi.core.RichText
import eu.shaffe.tomi.core.TomiItem
import eu.shaffe.tomi.core.UnreadableReason
import eu.shaffe.tomi.core.VerificationLevel
import eu.shaffe.tomi.core.readableItem
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.Instant

/**
 * An item the person accepted from a contact: "From Léa" on its card, the level and the date on its detail screen, found by the name when
 * searching, and an ordinary item otherwise. The item is made by the accepting device, so on that device it is "outgoing" for the feed: the
 * source line and the delivery line must not say "sent from this phone".
 */
class ProvenanceDisplayTest {
    private val phone = DeviceRef("me", "Pixel 8")
    private val laptop = DeviceRef("pc", "PC-Bureau")
    private val at = Instant.parse("2026-12-01T10:00:00Z")
    private val accepted = Provenance("peer-lea", "Léa", VerificationLevel.Remote, Instant.parse("2026-12-01T11:30:00Z"))

    private fun file(source: DeviceRef = phone, provenance: Provenance? = accepted, name: String = "devis.pdf") =
        readableItem("i", source, at, attachments = listOf(Attachment(name, "application/pdf", 10)), provenance = provenance)

    // --- The source line of a card ----------------------------------------------------------------------------------------

    @Test
    fun anAcceptedItemReadsFromTheContactNotFromThisDevice() {
        // On the accepting device the item is "outgoing" (its source device is this one).
        assertEquals(CardSource.Contact("Léa"), CardSources.of(file(source = phone), outgoing = true))
    }

    @Test
    fun anAcceptedItemOnAnotherDeviceOfThePersonReadsFromTheContactToo() {
        assertEquals(CardSource.Contact("Léa"), CardSources.of(file(source = laptop), outgoing = false))
    }

    @Test
    fun theNameIsTheOneGivenWhenAccepting() {
        val named = accepted.copy(petname = "Léa (travail)")
        assertEquals(CardSource.Contact("Léa (travail)"), CardSources.of(file(provenance = named), outgoing = false))
    }

    @Test
    fun anItemWithoutProvenanceKeepsItsOwnSourceLine() {
        assertEquals(CardSource.ThisDevice, CardSources.of(file(provenance = null), outgoing = true))
        assertEquals(CardSource.Device("PC-Bureau"), CardSources.of(file(source = laptop, provenance = null), outgoing = false))
    }

    @Test
    fun aHiddenItemSaysWhoSentItToo() {
        val hidden = readableItem("h", phone, at, text = RichText("pw"), secret = true, provenance = accepted)
        assertEquals(accepted, CardSources.provenance(hidden))
        assertEquals(CardSource.Contact(accepted.petname), CardSources.of(hidden, outgoing = true))
    }

    @Test
    fun anUnreadableItemHasNoProvenanceToShow() {
        val unreadable = TomiItem("u", ItemContent.Unreadable(UnreadableReason.UpdateRequired), laptop, at)
        assertNull(CardSources.provenance(unreadable))
        assertEquals(CardSource.Device("PC-Bureau"), CardSources.of(unreadable, outgoing = false))
    }

    // --- The detail screen -------------------------------------------------------------------------------------------------

    @Test
    fun theDetailShowsTheLevelAndTheDayOfAcceptance() {
        val shown = CardSources.provenance(file())
        assertSame(accepted, shown)
        assertEquals(VerificationLevel.Remote, shown!!.level)
        assertEquals(Instant.parse("2026-12-01T11:30:00Z"), shown.acceptedAt)
    }

    @Test
    fun anOrdinaryItemHasNothingToShowThere() {
        assertNull(CardSources.provenance(file(provenance = null)))
    }

    // --- No delivery line --------------------------------------------------------------------------------------------------

    @Test
    fun anAcceptedItemIsReceivedNotSent() {
        // Made by this device, nothing sent from it: a "Sent" line under "From Léa" would be a lie.
        assertEquals(DeliveryStatus.Received, DeliveryStatus.of(file(source = phone), "me"))
        assertEquals(DeliveryStatus.Received, DeliveryStatus.of(file(source = laptop), "me"))
        assertFalse(CardFooterLogic.showsDeliveryStatus(DeliveryStatus.of(file(source = phone), "me"), expanded = true))
    }

    @Test
    fun anAcceptedItemWithAFailedOrExpiredDeliveryStillSaysSo() {
        fun withDelivery(state: DeliveryState) = file(source = phone).let { it.copy(deliveries = listOf(DeviceDelivery("pc", "PC-Bureau", state))) }
        assertEquals(DeliveryStatus.Failed, DeliveryStatus.of(withDelivery(DeliveryState.Failed), "me"))
        assertTrue(DeliveryStatus.of(withDelivery(DeliveryState.ExpiredBeforeDelivery), "me") is DeliveryStatus.ExpiredBeforeDelivery)
        assertEquals(DeliveryStatus.Queued, DeliveryStatus.of(withDelivery(DeliveryState.Queued), "me"))
        // Every delivery done (or none): received.
        assertEquals(DeliveryStatus.Received, DeliveryStatus.of(withDelivery(DeliveryState.Delivered), "me"))
    }

    @Test
    fun anItemSentFromThisDeviceStillSaysSent() {
        assertEquals(DeliveryStatus.Sent, DeliveryStatus.of(file(source = phone, provenance = null), "me"))
    }

    // --- Search ------------------------------------------------------------------------------------------------------------

    @Test
    fun theSearchFindsAnAcceptedItemByTheNameOfTheContact() {
        val item = file()
        assertTrue(FeedFiltering.matchesQuery(item, "léa"))
        assertTrue(FeedFiltering.matchesQuery(item, "LÉA"))
        assertFalse(FeedFiltering.matchesQuery(item, "marc"))
        // Still found by its other fields.
        assertTrue(FeedFiltering.matchesQuery(item, "devis"))
        assertEquals(listOf(item), FeedFiltering.apply(listOf(item, file(provenance = null, name = "autre.pdf")), FeedFilter.All, "Léa"))
    }

    @Test
    fun anItemWithoutProvenanceIsNotFoundByAContactName() {
        assertFalse(FeedFiltering.matchesQuery(file(provenance = null), "Léa"))
    }

    @Test
    fun aHiddenItemIsStillSearchedByItsSourceDeviceOnly() {
        val hidden = readableItem("h", phone, at, text = RichText("pw"), secret = true, provenance = accepted)
        assertFalse(FeedFiltering.matchesQuery(hidden, "Léa"))
        assertTrue(FeedFiltering.matchesQuery(hidden, "Pixel"))
    }
}
