package eu.shaffe.tomi.notify

import eu.shaffe.tomi.core.ContactsCore
import eu.shaffe.tomi.core.RequestStatus
import eu.shaffe.tomi.core.SyncReport
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.emptyFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch

/**
 * Turns "a contact's offer became a request that waits for an answer" into the generic "New request" notification, unless the app is on
 * screen. Like [IncomingNotifier], it follows what the core already holds: the same stream is fed by the sync that a push wake-up triggers.
 *
 * The notification is generic and takes no argument ([RequestNotificationSink]): this class hands it nothing of a request. It posts at most
 * once per emission, and takes it down when no request is pending any more, and when the app comes on screen (the person is looking: the
 * Requests screen and the banner of the feed say it better). Nothing is posted in the demo ([enabled]: the demo has no relay,
 * so it has no request either).
 */
class RequestNotifier(
    private val contacts: ContactsCore,
    private val sink: RequestNotificationSink,
    private val scope: CoroutineScope,
    private val isAppVisible: () -> Boolean,
    /** False in the demo: nothing is posted there. */
    private val enabled: () -> Boolean = { true },
    /** True while the app is on screen: each time it becomes true the notification is taken down. */
    private val visibility: Flow<Boolean> = emptyFlow(),
) {
    private val primed = CompletableDeferred<Unit>()

    /**
     * Completes once the requests that were there when the notifier started have been taken as the known history. A sync that ran before would
     * make the requests it brings part of that history and nothing would be announced: a wake-up that starts the process waits for this
     * first (like [IncomingNotifier.awaitPrimed]).
     */
    suspend fun awaitPrimed() = primed.await()

    fun start(): Job {
        scope.launch { visibility.collect { visible -> if (visible) sink.cancel() } }
        return scope.launch { followRequests() }
    }

    private suspend fun followRequests() {
        var known: Set<String>? = null
        var wasAvailable = contacts.available.value
        contacts.requests.collect { list ->
            val previous = known
            known = list.mapTo(HashSet()) { it.offerId }
            // The feature turning on (a relay that offers contacts, or the first session that told so) lists what was already held: a new
            // baseline, not news.
            val availableNow = contacts.available.value
            val turnedOn = !wasAvailable && availableNow
            wasAvailable = availableNow
            val pending = list.filter { it.status == RequestStatus.Pending }

            // Nothing waits for an answer any more (answered here or on another device, expired, the contact removed): take it down.
            if (pending.isEmpty()) sink.cancel()
            // The first emission is the existing history: it must not notify, and a sync may start from now on (see awaitPrimed).
            if (previous == null) {
                primed.complete(Unit)
                return@collect
            }
            // A request that was not there at the last emission and waits for an answer. One that was already known is not news, whatever its
            // state became (a re-read of the same list posts nothing).
            val fresh = pending.any { it.offerId !in previous }
            if (fresh && !turnedOn) announce()
        }
    }

    /**
     * What a sync reported. The requests flow already carries the same news while it is collected; this covers a sync that a push wake-up
     * started in a process that had no collector yet (and costs nothing otherwise: the notification is one fixed id, refreshed, never
     * stacked, and it alerts once). The count is only a hint: the requests are read again, and nothing is posted unless one is pending (it may
     * have been answered on another device since).
     */
    suspend fun onSynced(report: SyncReport) {
        if (report.newRequests <= 0) return
        if (contacts.requests.first().none { it.status == RequestStatus.Pending }) return
        announce()
    }

    private fun announce() {
        if (isAppVisible() || !enabled()) return
        sink.show()
    }
}
