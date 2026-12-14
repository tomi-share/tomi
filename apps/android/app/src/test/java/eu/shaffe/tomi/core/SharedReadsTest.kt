package eu.shaffe.tomi.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalForInheritanceCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.FlowCollector
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/** [BlockingBridge.sharedReads]: the flows of the feed, the devices and the contacts are built on it. */
class SharedReadsTest {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    @After
    fun tearDown() {
        scope.cancel()
    }

    /**
     * A change that the core announces while a collector reads for the first time must reach that collector: the read may have been
     * made before the change. A collector that only starts listening once its first read is over misses it, and shows the old list
     * until the next change.
     */
    @Test
    fun aCollectorListensToTheChangesWhileItsFirstReadRuns() = runBlocking {
        val ticks = MutableSharedFlow<Unit>(extraBufferCapacity = 1, onBufferOverflow = BufferOverflow.DROP_OLDEST)
        val reads = AtomicInteger(0)
        val firstEntered = CountDownLatch(1)
        val releaseFirst = CountDownLatch(1)
        val flow = BlockingBridge(scope, Dispatchers.IO).sharedReads(ticks) {
            val read = reads.incrementAndGet()
            if (read == 1) {
                firstEntered.countDown()
                releaseFirst.await(10, TimeUnit.SECONDS)
            }
            read
        }
        val second = async(Dispatchers.Default) { flow.first { it >= 2 } }
        try {
            assertTrue(firstEntered.await(5, TimeUnit.SECONDS))
            val listening = withTimeoutOrNull(2_000) { ticks.subscriptionCount.first { it > 0 } }
            assertNotNull("the collector does not listen to the changes during its first read: one announced now is lost", listening)

            ticks.tryEmit(Unit)
            releaseFirst.countDown()
            assertEquals(2, withTimeout(5_000) { second.await() })
        } finally {
            releaseFirst.countDown()
            second.cancel()
        }
    }

    /**
     * The first read waits for the subscription: were it made before, a change announced in between would reach nobody. The
     * subscription is slowed here, which a loaded machine does on its own now and then.
     */
    @OptIn(ExperimentalForInheritanceCoroutinesApi::class)
    @Test
    fun theFirstReadStartsOnceTheCollectorListens() = runBlocking {
        val ticks = MutableSharedFlow<Unit>(extraBufferCapacity = 1, onBufferOverflow = BufferOverflow.DROP_OLDEST)
        val slow = object : SharedFlow<Unit> by ticks {
            override suspend fun collect(collector: FlowCollector<Unit>): Nothing {
                delay(300)
                ticks.collect(collector)
            }
        }
        val flow = BlockingBridge(scope, Dispatchers.IO).sharedReads(slow) { ticks.subscriptionCount.value }

        assertEquals(1, withTimeout(5_000) { flow.first() })
    }
}
