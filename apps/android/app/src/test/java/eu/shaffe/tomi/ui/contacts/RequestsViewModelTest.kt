package eu.shaffe.tomi.ui.contacts

import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.ContactFailure
import eu.shaffe.tomi.core.ContactLinkState
import eu.shaffe.tomi.core.ContactRequest
import eu.shaffe.tomi.core.ContactsCore
import eu.shaffe.tomi.core.FakeContactsCore
import eu.shaffe.tomi.core.FakeContactsCore.Companion.fakeContact
import eu.shaffe.tomi.core.RequestFile
import eu.shaffe.tomi.core.RequestPreview
import eu.shaffe.tomi.core.RequestSender
import eu.shaffe.tomi.core.RequestStatus
import eu.shaffe.tomi.core.VerificationLevel
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import java.time.Duration
import java.time.Instant

/** What the Requests screen asks of the core, and what a failure leaves behind. */
@OptIn(ExperimentalCoroutinesApi::class)
class RequestsViewModelTest {
    private val lea = "00000000-0000-4000-8000-00000000000a"
    private val marc = "00000000-0000-4000-8000-00000000000b"
    private val t0 = Instant.parse("2026-12-01T10:00:00Z")

    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    private fun request(
        id: String,
        peer: String? = lea,
        status: RequestStatus = RequestStatus.Pending,
        at: Instant = t0,
        keep: Duration? = null,
        files: List<String> = listOf("devis.pdf"),
        newDevice: Boolean = false,
        handledElsewhere: Boolean = false,
        reason: String? = null,
    ) = ContactRequest(
        offerId = id,
        from = peer?.let { RequestSender(it, if (it == lea) "Léa" else "Marc", VerificationLevel.InPerson, newDevice) },
        status = status,
        receivedAt = at,
        expiresAt = at.plus(Duration.ofDays(7)),
        handledElsewhere = handledElsewhere,
        reason = reason,
        itemId = null,
        preview = if (status == RequestStatus.Pending || status == RequestStatus.Accepting) {
            RequestPreview(files.map { RequestFile(it, 100L) }, 100L * files.size, keep)
        } else {
            null
        },
    )

    private fun core(vararg requests: ContactRequest): FakeContactsCore = FakeContactsCore().also {
        it.requestsState.value = requests.toList()
        it.contactsState.value = listOf(fakeContact(lea, "Léa"), fakeContact(marc, "Marc"))
    }

    /** A view model with a collector that stays on, like the screen: the state is what it computes from the core. */
    private fun TestScope.viewModel(core: ContactsCore): RequestsViewModel {
        val viewModel = RequestsViewModel(core)
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { viewModel.uiState.collect {} }
        return viewModel
    }

    private fun RequestsViewModel.openIds() = uiState.value.open.map { it.request.offerId }

    // --- The state ---------------------------------------------------------------------------------------------------------

    @Test
    fun theStateIsLoadedOnceTheCoreAnswersAndShowsTheNewestFirst() = runTest {
        val viewModel = RequestsViewModel(core(request("old", at = t0), request("new", at = t0.plusSeconds(60))))
        val state = viewModel.uiState.first { it.loaded }

        assertEquals(listOf("new", "old"), state.open.map { it.request.offerId })
        assertEquals(listOf(true, false), state.open.map { it.expanded })
        assertEquals(2, state.pendingCount)
    }

    @Test
    fun anAnsweredRequestIsInItsOwnSectionAndNotCounted() = runTest {
        val viewModel = RequestsViewModel(
            core(request("p"), request("done", status = RequestStatus.Accepted), request("no", status = RequestStatus.Refused)),
        )
        val state = viewModel.uiState.first { it.loaded }

        assertEquals(listOf("p"), state.open.map { it.request.offerId })
        assertEquals(setOf("done", "no"), state.answered.map { it.offerId }.toSet())
        assertEquals(1, state.pendingCount)
    }

    @Test
    fun openingAnotherCardExpandsItAndCollapsesTheFirst() = runTest {
        val viewModel = viewModel(core(request("old", at = t0), request("new", at = t0.plusSeconds(60))))

        viewModel.expand("old")

        assertEquals(listOf(false, true), viewModel.uiState.value.open.map { it.expanded })
    }

    @Test
    fun aCardOfASuspendedContactCannotBeAccepted() = runTest {
        val core = core(request("r"))
        core.contactsState.value = listOf(fakeContact(lea, "Léa", state = ContactLinkState.Suspended))
        val viewModel = viewModel(core)

        val card = viewModel.uiState.value.open.single()
        assertTrue(card.contactSuspended)
        assertFalse(card.canAccept)

        viewModel.accept("r")
        assertTrue("calls: ${core.calls}", core.calls.isEmpty())
    }

    // --- Accept ------------------------------------------------------------------------------------------------------------

    @Test
    fun acceptAsksForNoExpiryByDefault() = runTest {
        val core = core(request("r", keep = Duration.ofDays(7)))
        val viewModel = viewModel(core)

        viewModel.accept("r")

        assertEquals(listOf("accept:r:false"), core.calls.toList())
        assertEquals(RequestStatus.Accepted, core.requestsState.value.single().status)
    }

    @Test
    fun acceptKeepsTheSuggestionOnlyWhenTheBoxIsTicked() = runTest {
        val core = core(request("r", keep = Duration.ofDays(7)))
        val viewModel = viewModel(core)

        viewModel.setKeep("r", true)
        assertTrue(viewModel.uiState.value.open.single().keep)
        viewModel.accept("r")

        assertEquals(listOf("accept:r:true"), core.calls.toList())
    }

    @Test
    fun aTickedBoxWithoutASuggestionNeverBecomesAnExpiry() = runTest {
        val core = core(request("r", keep = null))
        val viewModel = viewModel(core)

        viewModel.setKeep("r", true)
        assertFalse(viewModel.uiState.value.open.single().keep)
        viewModel.accept("r")

        assertEquals(listOf("accept:r:false"), core.calls.toList())
    }

    @Test
    fun theBoxIsPerRequestAndCanBeUnticked() = runTest {
        val core = core(request("a", keep = Duration.ofDays(7), at = t0), request("b", keep = Duration.ofDays(7), at = t0.plusSeconds(1)))
        val viewModel = viewModel(core)

        viewModel.setKeep("a", true)
        assertEquals(mapOf("a" to true, "b" to false), viewModel.uiState.value.open.associate { it.request.offerId to it.keep })
        viewModel.setKeep("a", false)
        assertEquals(mapOf("a" to false, "b" to false), viewModel.uiState.value.open.associate { it.request.offerId to it.keep })
    }

    @Test
    fun acceptingOneRequestDoesNotAcceptTheOthers() = runTest {
        val core = core(request("a", at = t0), request("b", at = t0.plusSeconds(1)))
        val viewModel = viewModel(core)

        viewModel.accept("b")

        assertEquals(listOf("accept:b:false"), core.calls.toList())
        assertEquals(RequestStatus.Pending, core.requestsState.value.first { it.offerId == "a" }.status)
    }

    @Test
    fun aRequestAnotherDeviceIsAcceptingIsNotAcceptedFromHere() = runTest {
        val core = core(request("r", handledElsewhere = true))
        val viewModel = viewModel(core)

        viewModel.accept("r")

        assertTrue("calls: ${core.calls}", core.calls.isEmpty())
    }

    @Test
    fun offerClaimedShowsItsMessageAndKeepsTheRequest() = runTest {
        val core = core(request("r"))
        val viewModel = viewModel(core)
        val failures = mutableListOf<RequestFailure>()
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { viewModel.failures.collect { failures += it } }

        core.nextFailure = ContactFailure.Claimed
        viewModel.accept("r")

        assertEquals(listOf(R.string.requests_error_claimed), failures.map { it.message })
        // Still there, still pending, and the buttons are back: nothing was imported and nothing was lost.
        assertEquals(listOf("r"), viewModel.openIds())
        val card = viewModel.uiState.value.open.single()
        assertEquals(RequestStatus.Pending, card.request.status)
        assertFalse(card.working)
        assertTrue(card.canAccept)
    }

    @Test
    fun aNetworkFailureLeavesTheRequestPendingAndSaysSo() = runTest {
        val core = core(request("r", keep = Duration.ofDays(7)))
        val viewModel = viewModel(core)
        val failures = mutableListOf<RequestFailure>()
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { viewModel.failures.collect { failures += it } }

        core.nextFailure = ContactFailure.Network
        viewModel.accept("r")

        assertEquals(listOf(R.string.snackbar_action_failed), failures.map { it.message })
        assertEquals(RequestStatus.Pending, core.requestsState.value.single().status)
        assertTrue(viewModel.uiState.value.open.single().canAccept)
        // The box the person ticked is still there for the next try.
        viewModel.setKeep("r", true)
        viewModel.accept("r")
        assertEquals(listOf("accept:r:false", "accept:r:true"), core.calls.toList())
        assertEquals(RequestStatus.Accepted, core.requestsState.value.single().status)
    }

    @Test
    fun aTransferThatEndedMeanwhileReadsAlreadyOver() = runTest {
        val core = core(request("r"))
        val viewModel = viewModel(core)
        val failures = mutableListOf<RequestFailure>()
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { viewModel.failures.collect { failures += it } }

        core.nextFailure = ContactFailure.OfferExpired
        viewModel.accept("r")

        assertEquals(listOf(R.string.contacts_error_offer_over), failures.map { it.message })
    }

    /** A core whose accept waits for the test: the call is running while the screen is looked at. */
    private class GatedCore(private val inner: FakeContactsCore) : ContactsCore by inner {
        val gate = CompletableDeferred<Unit>()
        var accepts = 0

        override suspend fun accept(offerId: String, keep: Boolean): String {
            accepts++
            gate.await()
            return inner.accept(offerId, keep)
        }
    }

    @Test
    fun aSecondTapWhileTheFirstRunsDoesNothingAndTheButtonsWait() = runTest {
        val inner = core(request("a", at = t0), request("b", at = t0.plusSeconds(1)))
        val gated = GatedCore(inner)
        val viewModel = viewModel(gated)

        viewModel.accept("b")
        viewModel.accept("b")

        assertEquals(1, gated.accepts)
        val running = viewModel.uiState.value.open.first { it.request.offerId == "b" }
        assertTrue(running.working)
        assertFalse(running.canAccept)
        assertFalse(running.canRefuse)
        // The other request stays answerable meanwhile.
        assertTrue(viewModel.uiState.value.open.first { it.request.offerId == "a" }.canAccept)

        gated.gate.complete(Unit)
        assertTrue(viewModel.uiState.value.open.any { it.request.offerId == "a" })
        assertTrue(viewModel.uiState.value.answered.any { it.offerId == "b" && it.status == RequestStatus.Accepted })
    }

    // --- Refuse, block, dismiss --------------------------------------------------------------------------------------------

    @Test
    fun refuseAnswersTheRequestAndNothingElse() = runTest {
        val core = core(request("r"))
        val viewModel = viewModel(core)

        viewModel.refuse("r")

        assertEquals(listOf("refuse:r"), core.calls.toList())
        assertEquals(listOf("r"), viewModel.uiState.value.answered.map { it.offerId })
        assertTrue(viewModel.uiState.value.open.isEmpty())
    }

    @Test
    fun blockRefusesTheRequestThenBlocksItsSender() = runTest {
        val core = core(request("r"))
        val viewModel = viewModel(core)

        viewModel.block("r")

        assertEquals(listOf("refuse:r", "block:$lea"), core.calls.toList())
        assertEquals(listOf(marc), core.contactsState.value.map { it.peerSpaceId })
    }

    @Test
    fun aRefusalThatFailsDoesNotKeepTheBlockFromGoingThrough() = runTest {
        val core = core(request("r"))
        val viewModel = viewModel(core)
        val failures = mutableListOf<RequestFailure>()
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { viewModel.failures.collect { failures += it } }

        core.nextFailure = ContactFailure.Network
        viewModel.block("r")

        assertEquals(listOf("refuse:r", "block:$lea"), core.calls.toList())
        assertTrue(failures.isEmpty())
        assertEquals(listOf(marc), core.contactsState.value.map { it.peerSpaceId })
    }

    @Test
    fun aRequestWithoutAContactHasNoOneToBlock() = runTest {
        val core = core(request("r", peer = null))
        val viewModel = viewModel(core)

        viewModel.block("r")

        assertTrue("calls: ${core.calls}", core.calls.isEmpty())
    }

    @Test
    fun dismissForgetsAnAnsweredRequest() = runTest {
        val core = core(request("done", status = RequestStatus.Accepted))
        val viewModel = viewModel(core)
        assertEquals(listOf("done"), viewModel.uiState.value.answered.map { it.offerId })

        viewModel.dismiss("done")

        assertEquals(listOf("dismiss:done"), core.calls.toList())
        assertTrue(viewModel.uiState.value.answered.isEmpty())
    }

    @Test
    fun aFailureIsAMessageNeverACrash() = runTest {
        val core = core(request("done", status = RequestStatus.Accepted))
        val viewModel = viewModel(core)
        val failures = mutableListOf<RequestFailure>()
        backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { viewModel.failures.collect { failures += it } }

        core.nextFailure = ContactFailure.Unexpected
        viewModel.dismiss("done")

        assertEquals(listOf(R.string.contacts_error_unexpected), failures.map { it.message })
        assertNotNull(viewModel.uiState.value)
    }
}
