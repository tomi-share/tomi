package eu.shaffe.tomi

import eu.shaffe.tomi.core.TomiCore
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch

/**
 * Tells the core, at start-up and at every change, whether the network in use is metered ([TomiCore.setNetworkMetered]): the core cannot
 * know it, does not keep it, and holds a history transfer back with it when the person asked for that. Nothing else depends on it.
 */
class MeteredReporter(private val core: TomiCore, private val metered: StateFlow<Boolean>, private val scope: CoroutineScope) {
    fun start() {
        // The first answer is given before start() returns, hence before the first sync of the start-up, which a coroutine of the scope
        // could let through first. An in-memory call of the core: no network.
        var last = metered.value
        core.setNetworkMetered(last)
        scope.launch {
            metered.collect { now ->
                if (now != last) {
                    last = now
                    core.setNetworkMetered(now)
                }
            }
        }
    }
}
