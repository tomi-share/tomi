package eu.shaffe.tomi.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Test

/** The diagnostic report, through the real adapter against a stand-in of the UniFFI object. */
class RealTomiCoreDiagnosticTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    @After
    fun tearDown() {
        scope.cancel()
    }

    @Test
    fun theReportOfTheCoreIsHandedOverAsIs() = runBlocking {
        val native = NativeFake().apply { diagnosticText = "tomi diagnostic report\nitems: 3" }
        val core = RealTomiCore(native, scope, { true }, Dispatchers.IO, emptyList(), emptyList())

        assertEquals("tomi diagnostic report\nitems: 3", core.diagnosticReport())
    }
}
