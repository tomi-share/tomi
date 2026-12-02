package eu.shaffe.tomi.push

import eu.shaffe.tomi.core.TomiCore
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.flow.onStart
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** What the manager keeps between two starts of the app (the person's choice, and whether the relay may still hold an address of ours). */
interface PushPreference {
    /** The person's switch. On by default: a phone that can be woken is woken, and nothing is asked. */
    var enabled: Boolean

    /**
     * The relay was given an address and was not told to forget it since. It is what lets "turn it off", or "no provider any more", reach the
     * relay even when the app was restarted or offline in between. Cleared when the device leaves its space (the relay drops it then).
     */
    var relayMayHoldAddress: Boolean
}

/** What the settings screen shows. */
data class PushState(
    val enabled: Boolean = true,
    /** The device is in a real space (not the demo, not unpaired): the only case where push means anything. */
    val inSpace: Boolean = false,
    /** The service in use, null when push is off or none can be used. */
    val service: PushService? = null,
    /** The name of the distributor in use, for UnifiedPush. */
    val label: String? = null,
    /** The services this phone could use right now. */
    val usable: Set<PushService> = emptySet(),
    /** The relay has the address of this phone (as far as this run knows). */
    val registered: Boolean = false,
    /** The last attempt to give the relay the address failed (network, old relay): it is tried again by itself. */
    val relayFailed: Boolean = false,
    /** Several distributors are installed and none was chosen: a choice is open (it never blocks another service). */
    val needsChoice: Boolean = false,
    /** More than one distributor is installed: the person may choose (or change) the one Tomi uses. */
    val canChoose: Boolean = false,
    /**
     * The relay can send wake-ups through at least one service this build has. False when the relay lists its push services and none of
     * them is one of ours (UnifiedPush not switched on, say): it would keep an address and never use it, so nothing is registered and the
     * feed does not offer the Notifications screen. True when it does, and when the relay does not say (an older one): as before.
     */
    val relayOffers: Boolean = true,
)

/**
 * Gives the relay the address at which this phone is woken, whichever service provides it, and keeps it right.
 *
 * One service at a time, the first of [providers] that is usable (the order of [PushService]: UnifiedPush, then FCM). The relay keeps one
 * registration per device, so changing service is just registering the new address. Everything is decided by [reconcile], from the
 * inputs that can change it (space, demo, the switch, network, foreground, an address that arrives): it never does more than the
 * difference between what is wanted and what was done.
 *
 * Registration: once in a real space, again when the address changes, at each start and when the next space is joined (the flow of
 * [TomiCore.isPaired] triggers it). Not in the demo. Turning push off, or having no usable service any more, tells the relay to forget the
 * address and the service to forget the phone ([PushProvider.stop]).
 *
 * The addresses are secrets: nothing is logged here, and [PushAddress] has no readable form.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class PushManager(
    private val providers: List<PushProvider>,
    private val core: TomiCore,
    private val preference: PushPreference,
    private val scope: CoroutineScope,
    private val online: StateFlow<Boolean>,
    private val foreground: Flow<Boolean>,
) {
    private val lock = Mutex()
    private val enabledState = MutableStateFlow(preference.enabled)
    private val triggers = MutableSharedFlow<Unit>(replay = 1, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    private val stateFlow = MutableStateFlow(PushState(enabled = preference.enabled))

    /** What the service gave, by service: kept even for a service that is not the one in use (FCM renews its token whatever we do). */
    private val addresses = HashMap<PushService, String>()
    private var active: PushProvider? = null
    private var started: PushService? = null
    private var registered: PushAddress? = null
    private var relayFailed = false

    val state: StateFlow<PushState> = stateFlow.asStateFlow()

    /** Starts following the space, the switch, the network and the foreground. Call once, when the core is open. */
    fun start() {
        scope.launch {
            val ticks = merge(online.map { }, foreground.map { }, triggers).onStart { emit(Unit) }
            combine(core.isPaired, core.isDemo, enabledState, ticks) { paired, demo, enabled, _ -> Inputs(paired, demo, enabled) }
                .collectLatest { reconcile(it) }
        }
    }

    /** The person's switch. Off: the relay and the service forget this phone; on: the first usable service starts. */
    fun setEnabled(enabled: Boolean) {
        preference.enabled = enabled
        // A fresh start: a service that was left alone is asked again.
        if (enabled) synchronized(suspended) { suspended.clear() }
        // Shown at once: the rest is decided by reconcile, which may be waiting for the relay.
        stateFlow.update { it.copy(enabled = enabled) }
        enabledState.value = enabled
    }

    /** A service gave this phone an address (or the same again). Ignored for a service that is not in use once that is known. */
    fun onAddress(service: PushService, token: String) {
        synchronized(addresses) { addresses[service] = token }
        poke()
    }

    /**
     * A service says it can no longer wake this phone (the person removed Tomi from the distributor, the registration was refused): its
     * address is dead. The service is left alone for the rest of this run, so that it is not asked again against the person's will;
     * the next service, if any, takes over. Turning the switch off and on, choosing another distributor ([restart]) or starting the app
     * again tries it again.
     */
    fun onAddressLost(service: PushService) {
        synchronized(addresses) { addresses.remove(service) }
        synchronized(suspended) { suspended.add(service) }
        poke()
    }

    /** Looks again at what the phone can use (a distributor installed or removed, Play services updated) and retries what failed. */
    fun refresh() = poke()

    /** The distributors the person can choose among, for the screen that lets them. */
    fun choices(service: PushService): List<PushChoice> = providers.firstOrNull { it.service == service }?.choices().orEmpty()

    /** The person picked one of [choices]: it is remembered and the service starts over with it. */
    fun choose(service: PushService, id: String) {
        providers.firstOrNull { it.service == service }?.choose(id)
        restart(service)
    }

    /** The person chose another distributor: the service starts over with it. */
    fun restart(service: PushService) {
        scope.launch {
            lock.withLock {
                if (started == service) {
                    try {
                        providers.firstOrNull { it.service == service }?.stop()
                    } catch (_: Exception) {
                        // Nothing left to forget.
                    }
                    started = null
                    active = null
                    registered = null
                }
                synchronized(addresses) { addresses.remove(service) }
                synchronized(suspended) { suspended.remove(service) }
            }
            poke()
        }
    }

    /** The services left alone until [restart] or a new switch-on, see [onAddressLost]. */
    private val suspended = HashSet<PushService>()

    private fun poke() {
        triggers.tryEmit(Unit)
    }

    private companion object {
        const val RETRY_DELAY_MS = 60_000L
    }

    private data class Inputs(val paired: Boolean, val demo: Boolean, val enabled: Boolean)

    private suspend fun reconcile(inputs: Inputs) = lock.withLock {
        val real = inputs.paired && !inputs.demo
        // Leaving a space makes the relay forget the address by itself.
        if (!inputs.paired) preference.relayMayHoldAddress = false
        val left = synchronized(suspended) { suspended.toSet() }
        val usable = providers.filter { it.isUsable() && it.service !in left }
        val needsChoice = usable.any { it.needsChoice() }
        // What the relay says it can send through (read at its last session, no network): a service it does not list is not used, since
        // it would keep the registration and never send. Unknown (null) is as before.
        val served = if (real && inputs.enabled) relayServices() else null
        val relayOffers = served == null || providers.any { it.service.wire in served }
        val chosen = if (real && inputs.enabled) {
            usable.firstOrNull { !it.needsChoice() && (served == null || it.service.wire in served) }
        } else {
            null
        }

        if (chosen == null) {
            stopActive()
            // Told once it is possible; a failure keeps `relayMayHoldAddress` and is tried again at the next start or change.
            if (real) forgetAtRelay()
            publish(inputs, real, null, usable, needsChoice, relayOffers)
            return@withLock
        }

        // Switching service: the old one forgets this phone; the relay's registration is replaced just below.
        if (active?.service != chosen.service) {
            stopActive()
            active = chosen
        }
        // Started once per run (and again after a restart()): the distributor sends the address back at each registration.
        if (started != chosen.service) {
            started = chosen.service
            chosen.start()
        }
        val token = synchronized(addresses) { addresses[chosen.service] }
        if (token != null) {
            val address = PushAddress(chosen.service, token)
            if (registered != address && online.value) {
                try {
                    core.registerPush(address.service.wire, address.token)
                    registered = address
                    preference.relayMayHoldAddress = true
                    relayFailed = false
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    // Offline, or a relay that does not know this service yet: tried again at the next change, return to the foreground
                    // or network. The failure itself says nothing worth logging (it could carry the address).
                    relayFailed = true
                }
            }
        }
        if (relayFailed) retryLater()
        publish(inputs, real, chosen, usable, needsChoice, relayOffers)
    }

    /** What the relay lists, or null when it does not say (or the core cannot tell now). */
    private suspend fun relayServices(): Set<String>? = try {
        core.relayPushServices()
    } catch (e: CancellationException) {
        throw e
    } catch (_: Exception) {
        null
    }

    private var retry: Job? = null

    /** A failure that nothing else changes (the relay answered 5xx while the app stays on screen) is tried again, slowly. */
    private fun retryLater() {
        if (retry?.isActive == true) return
        retry = scope.launch {
            delay(RETRY_DELAY_MS)
            poke()
        }
    }

    /** The service in use forgets this phone. The relay is told by [forgetAtRelay], which the callers decide on. */
    private fun stopActive() {
        active?.let { provider ->
            try {
                provider.stop()
            } catch (_: Exception) {
                // A provider that cannot stop (service gone) has nothing left to forget.
            }
            synchronized(addresses) { addresses.remove(provider.service) }
        }
        active = null
        started = null
        registered = null
    }

    private suspend fun forgetAtRelay() {
        if (!preference.relayMayHoldAddress || !online.value) return
        try {
            core.unregisterPush()
            preference.relayMayHoldAddress = false
            relayFailed = false
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            relayFailed = true
        }
    }

    private fun publish(
        inputs: Inputs,
        real: Boolean,
        chosen: PushProvider?,
        usable: List<PushProvider>,
        needsChoice: Boolean,
        relayOffers: Boolean,
    ) {
        stateFlow.value = PushState(
            enabled = inputs.enabled,
            inSpace = real,
            service = chosen?.service,
            label = chosen?.label(),
            usable = usable.mapTo(LinkedHashSet()) { it.service },
            registered = chosen != null && registered?.service == chosen.service,
            relayFailed = relayFailed,
            needsChoice = needsChoice,
            canChoose = usable.any { it.choices().size > 1 },
            relayOffers = relayOffers,
        )
    }
}
