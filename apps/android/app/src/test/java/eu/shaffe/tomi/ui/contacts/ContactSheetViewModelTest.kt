package eu.shaffe.tomi.ui.contacts

import eu.shaffe.tomi.core.ContactException
import eu.shaffe.tomi.core.ContactFailure
import eu.shaffe.tomi.core.ContactLinkState
import eu.shaffe.tomi.core.ContactsCore
import eu.shaffe.tomi.core.FakeContactsCore
import eu.shaffe.tomi.core.FakeContactsCore.Companion.PEER_A
import eu.shaffe.tomi.core.FakeContactsCore.Companion.fakeContact
import eu.shaffe.tomi.core.OfferState
import eu.shaffe.tomi.core.OutgoingOffer
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import java.time.Duration
import java.time.Instant

/** The actions of a contact's sheet: what they ask of the core, and what a failure becomes. */
@OptIn(ExperimentalCoroutinesApi::class)
class ContactSheetViewModelTest {
    private val peerB = "99999999-2222-4333-8444-555555555555"

    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    private fun core(): FakeContactsCore =
        FakeContactsCore().also {
            it.contactsState.value = listOf(
                fakeContact(PEER_A, "Léa"),
                fakeContact(peerB, "Marc"),
            )
        }

    private fun offer(
        id: String,
        peer: String = PEER_A,
        state: OfferState = OfferState.Pending,
        withdrawable: Boolean = state == OfferState.Pending,
        dismissable: Boolean = state != OfferState.Pending && state != OfferState.Uploading,
    ) = OutgoingOffer(
        offerId = id,
        peerSpaceId = peer,
        state = state,
        createdAt = Instant.EPOCH,
        changedAt = Instant.EPOCH,
        expiresAt = Instant.EPOCH.plus(Duration.ofDays(7)),
        fileCount = 1,
        totalBytes = 10L,
        names = listOf("devis.pdf"),
        withdrawable = withdrawable,
        dismissable = dismissable,
    )

    private fun viewModel(core: ContactsCore, peer: String = PEER_A) = ContactSheetViewModel(core, peer)

    private fun message(failure: ContactFailure) = ContactSheetFailure(ContactMessages.of(failure))

    // ---- what the sheet shows ----

    @Test
    fun `the sheet shows this contact and the offers sent to it only`() = runTest {
        val core = core()
        core.outgoingState.value = listOf(offer("a"), offer("b", peer = peerB), offer("c", state = OfferState.Accepted))
        val state = viewModel(core).uiState.first { it.loaded }

        assertEquals(PEER_A, state.contact?.peerSpaceId)
        assertEquals(listOf("a", "c"), state.offers.map { it.offerId })
        assertFalse(state.gone)
    }

    @Test
    fun `opening the sheet reads the devices of the contact again`() = runTest {
        val core = core()
        viewModel(core)
        assertTrue(core.calls.contains("refresh:$PEER_A"))
    }

    @Test
    fun `a failed refresh is silent`() = runTest {
        val core = core()
        core.nextFailure = ContactFailure.Network
        val viewModel = viewModel(core)
        assertNotNull(viewModel.uiState.first { it.loaded }.contact)
    }

    @Test
    fun `a contact that was never there is not gone, the sheet only closes after it was seen`() = runTest {
        val state = viewModel(core(), peer = "unknown").uiState.first { it.loaded }
        assertNull(state.contact)
        assertFalse(state.gone)
    }

    @Test
    fun `a contact that was there and is not any more is gone, even when it is removed elsewhere`() = runTest {
        val core = core()
        val viewModel = viewModel(core)
        assertFalse(viewModel.uiState.first { it.loaded }.gone)

        core.contactsState.value = core.contactsState.value.filterNot { it.peerSpaceId == PEER_A }

        assertTrue(viewModel.uiState.first { it.gone }.gone)
    }

    // ---- "Send" ----

    @Test
    fun `Send is offered for a contact the send screen lets choose, and follows the relay`() = runTest {
        val core = core()
        val viewModel = viewModel(core)
        assertTrue(viewModel.uiState.first { it.loaded }.canSend)

        core.setAvailable(false)
        assertFalse("contacts no longer offered", viewModel.uiState.first { it.loaded && !it.canSend }.canSend)
        core.setAvailable(true)
        assertTrue(viewModel.uiState.first { it.canSend }.canSend)
    }

    @Test
    fun `Send is not offered for a suspended link, a contact with no confirmed device or a half-done block`() = runTest {
        for (contact in listOf(
            fakeContact(PEER_A, "Léa", state = ContactLinkState.Suspended),
            fakeContact(PEER_A, "Léa").copy(canSend = false),
            fakeContact(PEER_A, "Léa").copy(blocked = true),
        )) {
            val core = FakeContactsCore().also { it.contactsState.value = listOf(contact) }
            val state = viewModel(core).uiState.first { it.loaded }
            assertNotNull(state.contact)
            assertFalse(state.canSend)
        }
    }

    @Test
    fun `Send is not offered for a contact that is not there`() = runTest {
        assertFalse(viewModel(core(), peer = "unknown").uiState.first { it.loaded }.canSend)
    }

    // ---- favourite and name ----

    @Test
    fun `favourite is set and cleared`() = runTest {
        val core = core()
        val viewModel = viewModel(core)

        viewModel.setFavourite(true)
        assertTrue(viewModel.uiState.first { it.contact?.favourite == true }.contact!!.favourite)
        assertTrue(core.calls.contains("setFavourite:$PEER_A:true"))

        viewModel.setFavourite(false)
        assertFalse(viewModel.uiState.first { it.contact?.favourite == false }.contact!!.favourite)
    }

    @Test
    fun `a rename is trimmed and a blank one is not sent`() = runTest {
        val core = core()
        val viewModel = viewModel(core)

        viewModel.rename("   ")
        assertFalse(core.calls.any { it.startsWith("rename:") })

        viewModel.rename("  Léa B.  ")
        assertTrue(core.calls.contains("rename:$PEER_A"))
        assertEquals("Léa B.", viewModel.uiState.first { it.contact?.petname == "Léa B." }.contact!!.petname)
    }

    // ---- removing and blocking ----

    @Test
    fun `removing calls the core and the contact is gone`() = runTest {
        val core = core()
        val viewModel = viewModel(core)
        // The screen is subscribed from the start: the sheet has seen the contact before it goes.
        assertNotNull(viewModel.uiState.first { it.contact != null }.contact)

        viewModel.remove()

        assertTrue(core.calls.contains("remove:$PEER_A"))
        assertTrue(viewModel.uiState.first { it.gone }.gone)
        assertFalse(core.calls.any { it.startsWith("block:") })
    }

    @Test
    fun `blocking calls the core and the contact is gone`() = runTest {
        val core = core()
        val viewModel = viewModel(core)
        assertNotNull(viewModel.uiState.first { it.contact != null }.contact)

        viewModel.block()

        assertTrue(core.calls.contains("block:$PEER_A"))
        assertTrue(viewModel.uiState.first { it.gone }.gone)
    }

    @Test
    fun `a removal that fails is reported with the message of its reason and the contact stays`() = runTest {
        val core = core()
        val viewModel = viewModel(core)
        core.nextFailure = ContactFailure.Network

        viewModel.remove()

        assertEquals(message(ContactFailure.Network), viewModel.failures.first())
        assertNotNull(viewModel.uiState.first { it.loaded }.contact)
        assertFalse(viewModel.uiState.first { it.loaded }.busy)
    }

    @Test
    fun `a block that fails offline leaves the contact listed as blocked, and blocking again finishes it`() = runTest {
        val core = core()
        val viewModel = viewModel(core)
        core.nextFailure = ContactFailure.Network

        viewModel.block()

        assertEquals(message(ContactFailure.Network), viewModel.failures.first())
        val half = viewModel.uiState.first { it.contact?.blocked == true }
        assertFalse(half.gone)
        assertFalse(half.busy)

        // The retry is the same action; there is no unblock on the sheet to undo it by mistake.
        viewModel.block()
        assertTrue(viewModel.uiState.first { it.gone }.gone)
        assertEquals(2, core.calls.count { it == "block:$PEER_A" })
        assertFalse(core.calls.any { it.startsWith("unblock:") })
    }

    @Test
    fun `an exception that is not a contacts failure is an unexpected one, never a crash`() = runTest {
        val broken = object : ContactsCore by core() {
            override suspend fun remove(peer: String) = throw IllegalStateException("boom")
        }
        val viewModel = viewModel(broken)

        viewModel.remove()

        assertEquals(message(ContactFailure.Unexpected), viewModel.failures.first())
        assertFalse(viewModel.uiState.first { it.loaded }.busy)
    }

    @Test
    fun `a second action while one talks to the relay does nothing`() = runTest {
        val gate = CompletableDeferred<Unit>()
        val inner = core()
        val slow = object : ContactsCore by inner {
            override suspend fun remove(peer: String) {
                gate.await()
                inner.remove(peer)
            }
        }
        val viewModel = viewModel(slow)

        viewModel.remove()
        assertTrue(viewModel.uiState.first { it.loaded }.busy)
        viewModel.block()
        gate.complete(Unit)

        assertTrue(inner.calls.contains("remove:$PEER_A"))
        assertFalse(inner.calls.any { it.startsWith("block:") })
        assertFalse(viewModel.uiState.first { it.loaded && !it.busy }.busy)
    }

    // ---- the sent offers ----

    @Test
    fun `withdrawing an offer takes it back`() = runTest {
        val core = core()
        core.outgoingState.value = listOf(offer("a"))
        val viewModel = viewModel(core)

        viewModel.withdraw("a")

        assertTrue(core.calls.contains("withdraw:a"))
        val sent = viewModel.uiState.first { it.offers.singleOrNull()?.state == OfferState.Withdrawn }.offers.single()
        assertEquals(OfferState.Withdrawn, sent.state)
        assertFalse(sent.withdrawable)
    }

    @Test
    fun `an offer the recipient is accepting cannot be withdrawn and the person is told`() = runTest {
        val core = core()
        core.outgoingState.value = listOf(offer("a"))
        val viewModel = viewModel(core)
        core.nextFailure = ContactFailure.Claimed

        viewModel.withdraw("a")

        assertEquals(message(ContactFailure.Claimed), viewModel.failures.first())
        assertEquals(OfferState.Pending, viewModel.uiState.first { it.loaded }.offers.single().state)
    }

    @Test
    fun `clearing a finished offer takes it off the list`() = runTest {
        val core = core()
        core.outgoingState.value = listOf(offer("done", state = OfferState.Accepted), offer("open"))
        val viewModel = viewModel(core)

        viewModel.dismissOffer("done")

        assertTrue(core.calls.contains("dismissOffer:done"))
        assertEquals(listOf("open"), viewModel.uiState.first { it.loaded && it.offers.size == 1 }.offers.map { it.offerId })
    }

    @Test
    fun `clearing an offer that is not finished is a message and the offer stays`() = runTest {
        val core = core()
        core.outgoingState.value = listOf(offer("open"))
        val viewModel = viewModel(core)

        viewModel.dismissOffer("open")

        assertEquals(message(ContactFailure.NotFinished), viewModel.failures.first())
        assertEquals(listOf("open"), viewModel.uiState.first { it.loaded }.offers.map { it.offerId })
    }

    @Test
    fun `a withdrawal that is not settled cannot be cleared yet and the person is told`() = runTest {
        val core = core()
        core.outgoingState.value = listOf(offer("w", state = OfferState.Withdrawn, withdrawable = false, dismissable = false))
        val viewModel = viewModel(core)

        viewModel.dismissOffer("w")

        assertEquals(message(ContactFailure.NotFinished), viewModel.failures.first())
        assertEquals(listOf("w"), viewModel.uiState.first { it.loaded }.offers.map { it.offerId })
    }

    @Test
    fun `a suspended contact is shown as such`() = runTest {
        val core = core()
        core.contactsState.value = listOf(fakeContact(PEER_A, "Léa", state = ContactLinkState.Suspended))
        assertEquals(ContactLinkState.Suspended, viewModel(core).uiState.first { it.loaded }.contact!!.state)
    }

    @Test
    fun `the failures of the core never carry a name`() {
        // The exception of a failed call says why, nothing else: the message is the one of its reason.
        val e = ContactException(ContactFailure.NotAccepted)
        assertEquals("contacts failed: NotAccepted", e.message)
    }
}
