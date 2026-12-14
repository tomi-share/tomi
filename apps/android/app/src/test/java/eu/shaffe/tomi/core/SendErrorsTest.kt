package eu.shaffe.tomi.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.tomi_core.FfiDraft
import uniffi.tomi_core.TomiException

/**
 * [SendErrors] on what the real adapter throws: [RealTomiCore] hands the refusal of the core over as a [TomiCoreException] whose cause
 * is the core's own exception, never as that exception itself.
 */
class SendErrorsTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    @After
    fun tearDown() {
        scope.cancel()
    }

    /** What `enqueue` of the real adapter throws when the core refuses the draft with [reason]. */
    private suspend fun refusal(reason: String): Exception {
        val native = object : NativeFake() {
            override fun enqueueHeld(draft: FfiDraft, holdMs: UInt): String = throw TomiException.InvalidInput(reason)
        }
        val core = RealTomiCore(native, scope, { true }, { listOf("Pixel 8") }, Dispatchers.IO, emptyList(), emptyList())
        try {
            core.enqueue(OutgoingDraft(id = "draft-1", text = RichText("hello")), 0)
        } catch (e: TomiCoreException) {
            return e
        }
        throw AssertionError("the refusal of the core was expected to fail the call")
    }

    @Test
    fun filesTheRelayDoesNotTakeAreRecognisedInWhatTheRealAdapterThrows() = runBlocking {
        assertTrue(SendErrors.isTooLargeForRelay(refusal("too_large_for_relay: files larger in all than the relay limit")))
    }

    @Test
    fun anyOtherRefusalIsNotTakenForIt() = runBlocking {
        assertFalse(SendErrors.isTooLargeForRelay(refusal("item too large for the relay")))
        assertFalse(SendErrors.isTooLargeForRelay(IllegalStateException("too_large_for_relay")))
    }

    @Test
    fun theExceptionOfTheCoreItselfIsRecognisedToo() {
        assertTrue(SendErrors.isTooLargeForRelay(TomiException.InvalidInput("too_large_for_relay: too many files for the relay")))
    }
}
