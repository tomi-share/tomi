package eu.shaffe.tomi.ui.diagnostic

import eu.shaffe.tomi.core.FakeTomiCore
import eu.shaffe.tomi.core.TomiCoreException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class DiagnosticReportViewModelTest {
    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }

    private fun core() = FakeTomiCore(CoroutineScope(Dispatchers.Unconfined), startPaired = true)

    @Test
    fun `the report is built once when the screen opens`() = runTest {
        val core = core().also { it.diagnosticText = "tomi diagnostic report\nitems: 3" }
        val viewModel = DiagnosticReportViewModel(core)

        assertEquals(DiagnosticState.Ready("tomi diagnostic report\nitems: 3"), viewModel.state.value)
        assertEquals(1, core.diagnosticCalls)
    }

    @Test
    fun `a report the core cannot build is said, not thrown`() = runTest {
        val core = core().also { it.diagnosticFailure = TomiCoreException("storage") }

        assertEquals(DiagnosticState.Failed, DiagnosticReportViewModel(core).state.value)
    }

    @Test
    fun `an empty report counts as a failure`() = runTest {
        val core = core().also { it.diagnosticText = "  " }

        assertEquals(DiagnosticState.Failed, DiagnosticReportViewModel(core).state.value)
    }
}
