package eu.shaffe.tomi.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.tomi_core.FfiSyncReport

/**
 * What a sync hands back to the app: the number of requests it brought (the one thing a wake-up with no screen acts on, to post the generic
 * "New request" notification). The record of the core stays inside the adapter; only the count leaves it.
 */
class SyncReportTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    @After
    fun tearDown() {
        scope.cancel()
    }

    private fun core(native: NativeFake) = RealTomiCore(native, scope, { true }, { listOf("Pixel 8") }, Dispatchers.IO, emptyList(), emptyList())

    private fun report(newRequests: UInt) = FfiSyncReport(false, 0u, 0u, 0u, false, 0u, false, false, newRequests = newRequests)

    private fun pairedNative(newRequests: UInt) = NativeFake().apply {
        paired = true
        syncImpl = { report(newRequests) }
    }

    @Test
    fun theCountOfNewRequestsReachesTheCaller() = runBlocking {
        val core = core(pairedNative(newRequests = 3u))
        assertEquals(SyncReport(newRequests = 3), core.sync())
    }

    @Test
    fun aSyncThatBroughtNothingReportsNothing() = runBlocking {
        val core = core(pairedNative(newRequests = 0u))
        assertEquals(SyncReport.None, core.sync())
    }

    @Test
    fun aCountTooBigForAnIntIsClampedNotWrapped() = runBlocking {
        val core = core(pairedNative(newRequests = UInt.MAX_VALUE))
        assertEquals(Int.MAX_VALUE, core.sync().newRequests)
    }

    @Test
    fun outsideASpaceNothingIsAskedAndNothingIsReported() = runBlocking {
        // The stand-in fails loudly if the core is asked to sync: an unpaired device does not call it.
        val core = core(NativeFake().apply { paired = false })
        assertEquals(SyncReport.None, core.sync())
    }

    @Test
    fun theDemoHasNoRequestWhateverTheCoreSays() = runBlocking {
        val native = pairedNative(newRequests = 2u).apply { demo = true }
        val core = core(native)
        assertEquals(SyncReport.None, core.sync())
    }

    @Test
    fun theReportCarriesNoNameNoFileNoSize() {
        // A count, nothing else: there is nothing in the report to leak into a notification.
        val fields = SyncReport::class.java.declaredFields.filterNot { it.isSynthetic || java.lang.reflect.Modifier.isStatic(it.modifiers) }
        assertEquals(listOf("newRequests"), fields.map { it.name })
        assertTrue(fields.all { it.type == Int::class.javaPrimitiveType })
    }

    @Test
    fun theFakeCoreHandsAReportOnceThenNothing() = runBlocking {
        val fake = FakeTomiCore(CoroutineScope(SupervisorJob()))
        fake.nextSyncReport = SyncReport(newRequests = 1)
        assertEquals(SyncReport(newRequests = 1), fake.sync())
        assertEquals(SyncReport.None, fake.sync())
    }
}
