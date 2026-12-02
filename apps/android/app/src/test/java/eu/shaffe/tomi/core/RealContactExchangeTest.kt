package eu.shaffe.tomi.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import uniffi.tomi_core.FfiContactConfirm
import uniffi.tomi_core.TomiException
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread

/** The exchange of two people over the UniFFI object of the core (RealContactExchange.kt), like the pairing sessions: what it asks, what it shows, when it ends. */
class RealContactExchangeTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    @After
    fun tearDown() {
        scope.cancel()
    }

    private fun session(fake: ContactExchangeFake, retry: List<Long> = listOf(0L, 0L)) =
        RealContactExchange(fake, BlockingBridge(scope, Dispatchers.IO), retry)

    private suspend fun reasonOf(block: suspend () -> Unit): ContactFailure {
        try {
            block()
        } catch (e: ContactException) {
            return e.reason
        }
        fail("a ContactException was expected")
        throw AssertionError()
    }

    @Test
    fun theSessionShowsWhatTheCoreShows() {
        val fake = ContactExchangeFake()
        val s = session(fake)
        assertEquals(VerificationLevel.InPerson, s.mode)
        assertEquals("4821", s.channelId)
        assertEquals("4821-crayon-renard", s.code()!!.reveal())
        assertEquals("https://relay.example.org/l/contact#4821-crayon-renard", s.qr()!!.reveal())
        assertEquals(120_000L, s.expiresInMs())
        assertEquals(ExchangePhase.AwaitPeer, s.phase())
    }

    @Test
    fun aRemoteExchangeHasNoQrCode() {
        val s = session(ContactExchangeFake().apply { inRemoteMode = true })
        assertEquals(VerificationLevel.Remote, s.mode)
        assertNull(s.qr())
        assertEquals("the code is read aloud", "4821-crayon-renard", s.code()!!.reveal())
    }

    @Test
    fun thePromptIsConvertedAndTheCodesNeverPrinted() = runBlocking {
        val fake = ContactExchangeFake(onWaitForPeer = { ffiContactPrompt(sas = "305 718", displayName = "Léa-DISPLAY", fullCodeRequired = true) })
        val prompt = session(fake).awaitPeer()
        assertEquals("305718", prompt.verificationCode.digits)
        assertEquals("305 718", prompt.verificationCode.grouped)
        assertEquals(listOf("9257", "6426", "4818", "1552", "7200"), prompt.safetyCode.groups())
        assertEquals("Léa-DISPLAY", prompt.displayName)
        assertEquals(VerificationLevel.Remote, prompt.level)
        assertFalse(prompt.reverify)
        assertTrue(prompt.fullCodeRequired)
        assertEquals(PEER, prompt.peerSpaceId)
        assertEquals(2, prompt.peerDeviceCount)
        assertEquals(listOf("waitForPeer"), fake.events)
        assertFalse(prompt.toString().contains("305"))
        assertFalse(prompt.toString().contains("Léa-DISPLAY"))
    }

    @Test
    fun theWholeExchangeInOrderAndTheHandleIsReleasedAtTheEnd() = runBlocking {
        val fake = ContactExchangeFake(onWaitDone = { ffiContact(petname = "Léa") })
        val s = session(fake)
        s.awaitPeer()
        s.confirm("Léa", fullCodeCompared = false)
        val contact = s.awaitDone()
        assertEquals("Léa", contact.petname)
        assertEquals(listOf("waitForPeer", "confirm", "waitDone", "close"), fake.events)
        assertEquals("nothing to cancel once it is over", ExchangePhase.Done, s.phase())
        assertNull(s.code())
        assertNull(s.qr())
        assertEquals(0L, s.expiresInMs())
    }

    @Test
    fun theConfirmationCarriesTheNameAndTheFullCodeFlag() = runBlocking {
        val fake = ContactExchangeFake()
        val s = session(fake)
        s.confirm(petname = "Léa", fullCodeCompared = true)
        s.confirm(petname = null, fullCodeCompared = false)
        assertEquals(FfiContactConfirm("Léa", true), fake.confirms[0])
        assertEquals(FfiContactConfirm(null, false), fake.confirms[1])
    }

    @Test
    fun aFullCodeThatWasNotComparedKeepsTheExchangeAlive() = runBlocking {
        val calls = AtomicInteger()
        val fake = ContactExchangeFake(onConfirm = { if (calls.getAndIncrement() == 0) throw pairingError("full_code_required") })
        val s = session(fake)
        assertEquals(ContactFailure.FullCodeRequired, reasonOf { s.confirm(null, fullCodeCompared = false) })
        assertFalse("the exchange is still usable", fake.events.contains("close"))
        s.confirm(null, fullCodeCompared = true)
        s.awaitDone()
        assertEquals(listOf("confirm", "confirm", "waitDone", "close"), fake.events)
    }

    @Test
    fun notTheMomentAndATemporaryErrorKeepTheExchangeAliveToo() = runBlocking {
        val errors = ArrayDeque(listOf<TomiException>(TomiException.InvalidInput("not yet"), TomiException.Network("down"), relayError(503, "x")))
        val fake = ContactExchangeFake(onConfirm = { errors.removeFirstOrNull()?.let { throw it } })
        val s = session(fake)
        assertEquals(ContactFailure.Unexpected, reasonOf { s.confirm(null, false) })
        assertEquals(ContactFailure.Network, reasonOf { s.confirm(null, false) })
        assertEquals(ContactFailure.Network, reasonOf { s.confirm(null, false) })
        assertFalse(fake.events.contains("close"))
    }

    @Test
    fun anyOtherFailureOfTheConfirmationEndsTheExchange() = runBlocking {
        val fake = ContactExchangeFake(onConfirm = { throw pairingError("pairing_cancelled") })
        val s = session(fake)
        assertEquals(ContactFailure.Cancelled, reasonOf { s.confirm(null, false) })
        assertEquals(listOf("confirm", "close"), fake.events)
    }

    @Test
    fun aTemporaryErrorWhileWaitingForThePeerIsRetried() = runBlocking {
        val attempts = AtomicInteger()
        val fake = ContactExchangeFake(onWaitForPeer = {
            when (attempts.incrementAndGet()) {
                1 -> throw TomiException.Network("down")
                2 -> throw relayError(429, "rate_limited")
                else -> ffiContactPrompt()
            }
        })
        val prompt = session(fake).awaitPeer()
        assertEquals(3, attempts.get())
        assertEquals("482913", prompt.verificationCode.digits)
        assertFalse("a retry keeps the exchange open", fake.events.contains("close"))
    }

    @Test
    fun aTemporaryErrorWhileWaitingForTheEndIsRetriedToo() = runBlocking {
        val attempts = AtomicInteger()
        val fake = ContactExchangeFake(onWaitDone = {
            if (attempts.incrementAndGet() == 1) throw TomiException.Storage("busy")
            ffiContact(petname = "Léa")
        })
        assertEquals("Léa", session(fake).awaitDone().petname)
        assertEquals(2, attempts.get())
    }

    @Test
    fun aTemporaryErrorThatDoesNotEndIsThrownAndTheHandleReleased() = runBlocking {
        val fake = ContactExchangeFake(onWaitForPeer = { throw TomiException.Network("down") })
        val s = session(fake, retry = listOf(0L))
        assertEquals(ContactFailure.Network, reasonOf { s.awaitPeer() })
        assertTrue(fake.closed.await(5, TimeUnit.SECONDS))
        assertEquals("two attempts: the first and one retry", 2, fake.events.count { it == "waitForPeer" })
    }

    @Test
    fun theCodeThatRanOutIsExpiredAndEndsTheExchange() = runBlocking {
        val fake = ContactExchangeFake(onWaitForPeer = { throw pairingError("pairing_expired") })
        val s = session(fake)
        assertEquals(ContactFailure.Expired, reasonOf { s.awaitPeer() })
        assertEquals(listOf("waitForPeer", "close"), fake.events)
        assertNull(s.code())
    }

    @Test
    fun cancellingTwiceClosesTheChannelOnce() = runBlocking {
        val fake = ContactExchangeFake()
        val s = session(fake)
        s.cancel()
        s.cancel()
        assertEquals(listOf("cancel", "close"), fake.events)
        assertEquals(ExchangePhase.Cancelled, s.phase())
        assertNull(s.code())
    }

    @Test
    fun twoCancelsThatRaceCloseTheChannelOnce() {
        val fake = object : ContactExchangeFake() {
            override fun cancel() {
                // Slow enough for the second caller to arrive while the first is still closing the channel.
                Thread.sleep(150)
                super.cancel()
            }
        }
        val s = session(fake)
        val threads = List(2) { thread { s.abort() } }
        threads.forEach { it.join() }
        assertEquals(1, fake.events.count { it == "cancel" })
        assertTrue(fake.closed.await(5, TimeUnit.SECONDS))
    }

    @Test
    fun cancellingFromAnotherCoroutineUnblocksTheWait() = runBlocking {
        val fake = ContactExchangeFake().apply { blockUntilCancelled = true }
        val s = session(fake)
        val waiting = scope.async { reasonOf { s.awaitPeer() } }
        assertTrue(fake.enteredWait.await(5, TimeUnit.SECONDS))
        s.cancel()
        assertEquals(ContactFailure.Cancelled, waiting.await())
        assertEquals(listOf("waitForPeer", "cancel", "close"), fake.events)
    }

    @Test
    fun cancellingTheCoroutineThatWaitsEndsTheExchange() = runBlocking {
        val fake = ContactExchangeFake().apply { blockUntilCancelled = true }
        val s = session(fake)
        val job = scope.launch { s.awaitPeer() }
        assertTrue(fake.enteredWait.await(5, TimeUnit.SECONDS))
        job.cancelAndJoin()
        assertTrue("the core was told to cancel", fake.cancelled.await(5, TimeUnit.SECONDS))
        assertTrue(fake.closed.await(5, TimeUnit.SECONDS))
    }

    @Test
    fun cancellingTheCoroutineThatWaitsForTheEndEndsTheExchangeToo() = runBlocking {
        val fake = ContactExchangeFake().apply { blockUntilCancelled = true }
        val s = session(fake)
        val job = scope.launch { s.awaitDone() }
        assertTrue(fake.enteredWait.await(5, TimeUnit.SECONDS))
        job.cancelAndJoin()
        assertTrue(fake.cancelled.await(5, TimeUnit.SECONDS))
        assertTrue(fake.closed.await(5, TimeUnit.SECONDS))
    }

    @Test
    fun aCallOnADestroyedHandleIsACancelledExchangeNotACrash() = runBlocking {
        // The generated object refuses further calls once it was closed: the bridge reports a cancelled exchange.
        val destroyed = object : ContactExchangeFake() {
            override fun waitForPeer(): Nothing = throw IllegalStateException("object has already been destroyed")
        }
        assertEquals(ContactFailure.Cancelled, reasonOf { session(destroyed).awaitPeer() })
    }
}
