package eu.shaffe.tomi

import eu.shaffe.tomi.core.FakeTomiCore
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class MeteredReporterTest {
    @Test
    fun `the core is told at start and at every change, and only then`() = runTest {
        val scope = CoroutineScope(UnconfinedTestDispatcher(testScheduler))
        val core = FakeTomiCore(scope, startPaired = true)
        val network = MutableStateFlow(false)

        MeteredReporter(core, network, scope).start()
        assertEquals(listOf(false), core.meteredReports.toList())

        network.value = true
        network.value = true
        network.value = false
        assertEquals(listOf(false, true, false), core.meteredReports.toList())
    }

    @Test
    fun `a start on a metered network is told before start returns`() = runTest {
        // A scope whose coroutines have not run yet: the first sync of the start-up could come first.
        val scope = CoroutineScope(StandardTestDispatcher(testScheduler))
        val core = FakeTomiCore(CoroutineScope(UnconfinedTestDispatcher(testScheduler)), startPaired = true)

        MeteredReporter(core, MutableStateFlow(true), scope).start()
        assertEquals(listOf(true), core.meteredReports.toList())

        testScheduler.advanceUntilIdle()
        assertEquals("the same answer is not told twice", listOf(true), core.meteredReports.toList())
    }
}
