package eu.shaffe.tomi.notify

import eu.shaffe.tomi.core.ContactRequest
import eu.shaffe.tomi.core.FakeContactsCore
import eu.shaffe.tomi.core.RequestFile
import eu.shaffe.tomi.core.RequestPreview
import eu.shaffe.tomi.core.RequestSender
import eu.shaffe.tomi.core.RequestStatus
import eu.shaffe.tomi.core.SyncReport
import eu.shaffe.tomi.core.VerificationLevel
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.Instant

/** The generic "New request" notification: when it is posted, when it is taken down, and that it is handed nothing. */
@OptIn(ExperimentalCoroutinesApi::class)
class RequestNotifierTest {
    private val t0 = Instant.parse("2026-12-01T10:00:00Z")

    /** Records the two calls of the sink, in order. The sink has no parameter: there is nothing else to record. */
    private class RecordingSink : RequestNotificationSink {
        val calls = mutableListOf<String>()
        override fun show() {
            calls += "show"
        }

        override fun cancel() {
            calls += "cancel"
        }

        val shows get() = calls.count { it == "show" }
    }

    private fun request(id: String, status: RequestStatus = RequestStatus.Pending) = ContactRequest(
        offerId = id,
        from = RequestSender("peer", "Léa-PETNAME", VerificationLevel.InPerson, fromNewDevice = false),
        status = status,
        receivedAt = t0,
        expiresAt = t0.plusSeconds(3600),
        handledElsewhere = false,
        reason = null,
        itemId = null,
        preview = RequestPreview(listOf(RequestFile("SECRET-FILE.pdf", 123)), 123, null),
    )

    private class Fixture(scope: TestScope, history: List<ContactRequest> = emptyList()) {
        val core = FakeContactsCore().also { it.requestsState.value = history }
        val sink = RecordingSink()
        var visible = false
        var enabled = true
        val onScreen = MutableStateFlow(false)
        val notifier = RequestNotifier(
            contacts = core,
            sink = sink,
            scope = scope.backgroundScope,
            isAppVisible = { visible },
            enabled = { enabled },
            visibility = onScreen,
        )

        fun start() = notifier.start()
        fun set(vararg requests: ContactRequest) {
            core.requestsState.value = requests.toList()
        }
    }

    private fun TestScope.fixture(vararg history: ContactRequest) = Fixture(this, history.toList())

    // --- History -----------------------------------------------------------------------------------------------------------

    @Test
    fun theFirstEmissionIsHistoryAndPostsNothing() = runTest(UnconfinedTestDispatcher()) {
        val f = fixture(request("old1"), request("old2"))

        f.start()
        f.notifier.awaitPrimed()

        assertEquals(0, f.sink.shows)
    }

    @Test
    fun theNotifierIsPrimedEvenWithNoRequestAtAll() = runTest(UnconfinedTestDispatcher()) {
        val f = fixture()
        f.start()
        f.notifier.awaitPrimed()
        assertEquals(0, f.sink.shows)
    }

    // --- A new request -----------------------------------------------------------------------------------------------------

    @Test
    fun aNewPendingRequestWhileTheAppIsNotVisiblePostsOnce() = runTest(UnconfinedTestDispatcher()) {
        val f = fixture(request("old"))
        f.start()
        f.notifier.awaitPrimed()

        f.set(request("old"), request("new"))

        assertEquals(1, f.sink.shows)
    }

    @Test
    fun aReReadOfTheSameListPostsNothingMore() = runTest(UnconfinedTestDispatcher()) {
        val f = fixture()
        f.start()
        f.set(request("a"))
        f.set(request("a").copy(handledElsewhere = true))
        f.set(request("a"))

        assertEquals(1, f.sink.shows)
    }

    @Test
    fun nothingIsPostedWhileTheAppIsOnScreen() = runTest(UnconfinedTestDispatcher()) {
        val f = fixture()
        f.start()
        f.visible = true

        f.set(request("a"))

        assertEquals(0, f.sink.shows)
    }

    @Test
    fun nothingIsPostedInTheDemo() = runTest(UnconfinedTestDispatcher()) {
        val f = fixture()
        f.enabled = false
        f.start()

        f.set(request("a"))
        f.notifier.onSynced(SyncReport(newRequests = 2))

        assertEquals(0, f.sink.shows)
    }

    @Test
    fun aRequestThatIsNotPendingIsNotNews() = runTest(UnconfinedTestDispatcher()) {
        val f = fixture()
        f.start()

        // Refused without asking, or accepted on another device: nobody has to answer it.
        f.set(request("r1", RequestStatus.Rejected), request("r2", RequestStatus.Accepted), request("r3", RequestStatus.Expired))

        assertEquals(0, f.sink.shows)
    }

    @Test
    fun twoNewRequestsAtOnceStillPostOneNotification() = runTest(UnconfinedTestDispatcher()) {
        val f = fixture()
        f.start()

        f.set(request("a"), request("b"))

        assertEquals(1, f.sink.shows)
    }

    @Test
    fun aRequestThatWasSeenWhileVisibleIsNotAnnouncedWhenTheAppLeaves() = runTest(UnconfinedTestDispatcher()) {
        val f = fixture()
        f.start()
        f.visible = true
        f.set(request("a"))
        f.visible = false

        f.set(request("a"), request("a").copy(handledElsewhere = false, expiresAt = t0.plusSeconds(7200)))

        assertEquals(0, f.sink.shows)
    }

    // --- Taking it down ----------------------------------------------------------------------------------------------------

    @Test
    fun theNotificationIsTakenDownWhenNothingIsPendingAnyMore() = runTest(UnconfinedTestDispatcher()) {
        val f = fixture()
        f.start()
        f.set(request("a"))
        assertEquals(listOf("cancel", "show"), f.sink.calls.take(2))

        // Answered here or on another device: nothing waits any more.
        f.set(request("a", RequestStatus.Accepted))

        assertEquals("cancel", f.sink.calls.last())
    }

    @Test
    fun theNotificationStaysWhileAnotherRequestIsStillPending() = runTest(UnconfinedTestDispatcher()) {
        val f = fixture()
        f.start()
        f.set(request("a"), request("b"))
        val before = f.sink.calls.size

        f.set(request("a", RequestStatus.Refused), request("b"))

        assertEquals("no cancel while one is pending", before, f.sink.calls.size)
    }

    @Test
    fun aPendingRequestThatWasThereAtStartKeepsItsNotificationOfAPreviousRun() = runTest(UnconfinedTestDispatcher()) {
        val f = fixture(request("old"))
        f.start()

        // Pending at start: not news, and not taken down either.
        assertFalse(f.sink.calls.contains("cancel"))
        assertEquals(0, f.sink.shows)
    }

    // --- The feature turning on, and the app coming on screen ------------------------------------------------------------------

    @Test
    fun theFeatureTurningOnListsWhatWasHeldAndAnnouncesNothing() = runTest(UnconfinedTestDispatcher()) {
        val f = fixture()
        f.core.setAvailable(false)
        f.start()
        f.notifier.awaitPrimed()

        // The first session that tells the relay offers contacts: the list that was already held shows up. A new baseline, not news.
        f.core.setAvailable(true)
        f.set(request("held1"), request("held2"))
        assertEquals(0, f.sink.shows)

        // A request that comes afterwards is news.
        f.set(request("held1"), request("held2"), request("new"))
        assertEquals(1, f.sink.shows)
    }

    @Test
    fun theNotificationIsTakenDownWhenTheAppComesOnScreen() = runTest(UnconfinedTestDispatcher()) {
        val f = fixture()
        f.start()
        f.set(request("a"))
        assertEquals(1, f.sink.shows)
        val before = f.sink.calls.count { it == "cancel" }

        // The person opens the app (the Requests screen, or the banner of the feed): it is a request they can see now.
        f.onScreen.value = true

        assertEquals(before + 1, f.sink.calls.count { it == "cancel" })
        assertEquals("cancel", f.sink.calls.last())
    }

    @Test
    fun leavingTheAppTakesNothingDown() = runTest(UnconfinedTestDispatcher()) {
        val f = fixture()
        f.start()
        f.onScreen.value = true
        val before = f.sink.calls.size

        f.onScreen.value = false

        assertEquals(before, f.sink.calls.size)
    }

    // --- The report of a sync ----------------------------------------------------------------------------------------------

    @Test
    fun aSyncThatBroughtRequestsPostsWhileTheAppIsNotVisible() = runTest(UnconfinedTestDispatcher()) {
        // The request is already held (and known): the report is what a process with no collector yet acts on.
        val f = fixture(request("held"))
        f.start()

        f.notifier.onSynced(SyncReport(newRequests = 1))

        assertEquals(1, f.sink.shows)
    }

    @Test
    fun aSyncReportIsNotPostedWhenNothingIsPendingAnyMore() = runTest(UnconfinedTestDispatcher()) {
        // Answered on another device since the sync: the count is a hint, the requests are read again.
        val f = fixture(request("held", RequestStatus.Accepted))
        f.start()

        f.notifier.onSynced(SyncReport(newRequests = 1))

        assertEquals(0, f.sink.shows)
    }

    @Test
    fun aSyncThatBroughtNothingPostsNothing() = runTest(UnconfinedTestDispatcher()) {
        val f = fixture()
        f.start()

        f.notifier.onSynced(SyncReport.None)
        f.notifier.onSynced(SyncReport(newRequests = 0))

        assertEquals(0, f.sink.shows)
    }

    @Test
    fun aSyncReportIsSilentWhileTheAppIsOnScreen() = runTest(UnconfinedTestDispatcher()) {
        val f = fixture(request("held"))
        f.start()
        f.visible = true

        f.notifier.onSynced(SyncReport(newRequests = 3))

        assertEquals(0, f.sink.shows)
    }

    // --- Generic by construction -------------------------------------------------------------------------------------------

    @Test
    fun theSinkIsHandedNothingNoNameNoFileNoSizeNoCount() {
        val methods = RequestNotificationSink::class.java.declaredMethods.sortedBy { it.name }
        assertEquals(listOf("cancel", "show"), methods.map { it.name })
        // No argument at all: there is nothing to leak into the notification.
        assertTrue(methods.all { it.parameterCount == 0 })
    }
}
