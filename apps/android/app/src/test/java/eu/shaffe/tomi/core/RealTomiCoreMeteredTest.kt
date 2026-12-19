package eu.shaffe.tomi.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.tomi_core.FfiSyncReport
import uniffi.tomi_core.FfiTransfer
import java.util.concurrent.atomic.AtomicInteger

/** The metered network, through the real adapter against a stand-in of the UniFFI object. */
class RealTomiCoreMeteredTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    @After
    fun tearDown() {
        scope.cancel()
    }

    private val syncs = AtomicInteger()

    private fun pairedNative() = NativeFake().apply {
        paired = true
        syncImpl = {
            syncs.incrementAndGet()
            FfiSyncReport(false, 0u, 0u, 0u, false, 0u, false, false)
        }
    }

    private fun core(native: NativeFake) = RealTomiCore(native, scope, { true }, Dispatchers.IO, emptyList(), emptyList())

    private fun transfer(id: String, paused: Boolean, state: String = "downloading") = FfiTransfer(
        transferId = id,
        role = "import",
        peerDeviceId = "dev-pc",
        peerName = "PC-Bureau",
        state = state,
        itemsTotal = 10u,
        itemsDone = 2u,
        filesTotal = 0u,
        filesDone = 0u,
        finished = false,
        error = null,
        pausedMetered = paused,
    )

    private fun eventually(check: () -> Boolean) {
        val deadline = System.nanoTime() + 5_000_000_000L
        while (!check()) {
            check(System.nanoTime() < deadline) { "not in time" }
            Thread.sleep(10)
        }
    }

    @Test
    fun theCoreIsToldWhetherTheNetworkIsMetered() {
        val native = pairedNative()
        val core = core(native)

        core.setNetworkMetered(true)
        assertTrue(native.networkMeteredNow)
        core.setNetworkMetered(false)
        assertFalse(native.networkMeteredNow)
    }

    @Test
    fun goingBackToAnUnmeteredNetworkSyncsSoThatTheTransfersMoveOn() {
        val native = pairedNative()
        val core = core(native)

        // The first report of a start is not a change: the start-up syncs anyway.
        core.setNetworkMetered(false)
        Thread.sleep(100)
        assertEquals(0, syncs.get())

        core.setNetworkMetered(true)
        Thread.sleep(100)
        assertEquals("nothing to resume on a metered network", 0, syncs.get())

        core.setNetworkMetered(false)
        eventually { syncs.get() == 1 }
    }

    @Test
    fun leavingTheDemoTellsTheRealEngineAgain() = runBlocking {
        val native = NativeFake()
        val core = core(native)
        core.setNetworkMetered(true)
        // Told while the demo was on screen: the demo's engine heard it, the real one did not.
        native.networkMeteredNow = false

        core.leaveDemo()

        assertTrue(native.networkMeteredNow)
    }

    @Test
    fun noSyncOutsideASpace() {
        val native = NativeFake()
        val core = core(native)
        core.setNetworkMetered(true)
        core.setNetworkMetered(false)
        Thread.sleep(150)
        assertEquals(0, syncs.get())
    }

    @Test
    fun theSettingIsTheCoresAndOffByDefault() = runBlocking {
        val native = pairedNative()
        val core = core(native)
        assertFalse(core.deferTransfersOnMetered())

        core.setDeferTransfersOnMetered(true)
        assertTrue(native.deferOnMeteredNow)
        assertTrue(core.deferTransfersOnMetered())
        core.setDeferTransfersOnMetered(false)
        assertFalse(core.deferTransfersOnMetered())
    }

    @Test
    fun onlyTheTransfersThatWaitForAnUnmeteredNetworkAreListed() = runBlocking {
        val native = pairedNative().apply { transfersNow = listOf(transfer("t1", paused = true), transfer("t2", paused = false)) }
        val core = core(native)

        assertEquals(listOf("t1"), withTimeout(5_000) { core.transfersWaitingForUnmetered.first() })

        // The core announces a change (the network changed, or the transfer ended): the list is read again.
        native.transfersNow = listOf(transfer("t1", paused = false), transfer("t2", paused = true))
        native.registeredListener!!.onChanged()
        eventually { runBlocking { withTimeout(5_000) { core.transfersWaitingForUnmetered.first() } } == listOf("t2") }
    }

    @Test
    fun noTransferIsListedOutsideASpace() = runBlocking {
        val native = NativeFake().apply { transfersNow = listOf(transfer("t1", paused = true)) }
        assertTrue(withTimeout(5_000) { core(native).transfersWaitingForUnmetered.first() }.isEmpty())
    }

    @Test
    fun continuingLetsThatTransferRunOnTheMeteredNetwork() = runBlocking {
        val native = pairedNative()
        val core = core(native)

        core.allowTransferOnMetered("t1")

        assertEquals(listOf("t1"), native.allowedOnMetered.toList())
    }
}
