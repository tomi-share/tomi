package eu.shaffe.tomi.ui.feed

import eu.shaffe.tomi.core.FakeTomiCore
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.launchIn
import kotlinx.coroutines.flow.onEach
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class MeteredTransferViewModelTest {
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
    fun `nothing waits by default`() = runTest {
        val viewModel = MeteredTransferViewModel(core())
        val seen = mutableListOf<List<String>>()
        val job = viewModel.waiting.onEach { seen += it }.launchIn(CoroutineScope(Dispatchers.Unconfined))

        assertTrue(seen.last().isEmpty())
        job.cancel()
    }

    @Test
    fun `the banner follows the transfers the core says wait`() = runTest {
        val core = core()
        val viewModel = MeteredTransferViewModel(core)
        val seen = mutableListOf<List<String>>()
        val job = viewModel.waiting.onEach { seen += it }.launchIn(CoroutineScope(Dispatchers.Unconfined))

        core.waitingTransfers.value = listOf("t1")
        assertEquals(listOf("t1"), seen.last())
        core.waitingTransfers.value = emptyList()
        assertTrue(seen.last().isEmpty())
        job.cancel()
    }

    @Test
    fun `continuing lets every waiting transfer run on this connection`() = runTest {
        val core = core()
        val viewModel = MeteredTransferViewModel(core)
        val job = viewModel.waiting.onEach { }.launchIn(CoroutineScope(Dispatchers.Unconfined))
        core.waitingTransfers.value = listOf("t1", "t2")

        viewModel.continueOnThisConnection()

        assertEquals(listOf("t1", "t2"), core.allowedTransfers.toList())
        assertTrue(viewModel.waiting.value.isEmpty())
        job.cancel()
    }

    @Test
    fun `continuing with nothing waiting does nothing`() = runTest {
        val core = core()
        MeteredTransferViewModel(core).continueOnThisConnection()
        assertTrue(core.allowedTransfers.isEmpty())
    }
}
