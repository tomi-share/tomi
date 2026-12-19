package eu.shaffe.tomi.ui.network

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
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class MeteredSettingsViewModelTest {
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
    fun `the switch is off by default and shows what the core keeps`() = runTest {
        val core = core()
        assertFalse(MeteredSettingsViewModel(core).defer.value)

        core.setDeferTransfersOnMetered(true)
        assertTrue(MeteredSettingsViewModel(core).defer.value)
    }

    @Test
    fun `turning the switch on or off is handed to the core`() = runTest {
        val core = core()
        val viewModel = MeteredSettingsViewModel(core)

        viewModel.setDefer(true)
        assertTrue(viewModel.defer.value)
        assertTrue(core.deferTransfersOnMetered())

        viewModel.setDefer(false)
        assertFalse(viewModel.defer.value)
        assertFalse(core.deferTransfersOnMetered())
    }

    @Test
    fun `a setting the core cannot keep puts the switch back`() = runTest {
        val core = core().also { it.deferFailure = TomiCoreException("storage") }
        val viewModel = MeteredSettingsViewModel(core)

        viewModel.setDefer(true)

        assertFalse(viewModel.defer.value)
        assertFalse(core.deferTransfersOnMetered())
    }
}
