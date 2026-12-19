package eu.shaffe.tomi

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.flow.stateIn

/**
 * Observes connectivity to label queued items "waiting for network" ([isOnline], it does not gate the sends) and to tell the core whether
 * the network is metered ([isMetered]).
 */
class NetworkMonitor(context: Context, scope: CoroutineScope) {
    private val connectivity = context.getSystemService(ConnectivityManager::class.java)

    val isOnline: StateFlow<Boolean> = callbackFlow {
        val callback = object : ConnectivityManager.NetworkCallback() {
            override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
                trySend(capabilities.isUsable())
            }

            override fun onLost(network: Network) {
                trySend(false)
            }
        }
        connectivity.registerDefaultNetworkCallback(callback)
        awaitClose { connectivity.unregisterNetworkCallback(callback) }
    }.stateIn(scope, SharingStarted.WhileSubscribed(STOP_TIMEOUT_MS), currentlyOnline())

    /**
     * Whether the network in use is metered (mobile data, a hotspot, a Wi-Fi the person marked as metered): it lacks
     * `NET_CAPABILITY_NOT_METERED`. Kept from the start of the process (the core is told at every change, see [MeteredReporter]), not
     * only while a screen watches. No network at all counts as not metered: there is nothing to hold back then.
     */
    val isMetered: StateFlow<Boolean> = callbackFlow {
        val callback = object : ConnectivityManager.NetworkCallback() {
            private var current: Network? = null

            override fun onCapabilitiesChanged(network: Network, capabilities: NetworkCapabilities) {
                current = network
                trySend(capabilities.isMeteredNetwork())
            }

            override fun onLost(network: Network) {
                // The loss of a network the system already replaced says nothing about the one in use.
                if (network == current) {
                    current = null
                    trySend(false)
                }
            }
        }
        connectivity.registerDefaultNetworkCallback(callback)
        awaitClose { connectivity.unregisterNetworkCallback(callback) }
    }.stateIn(scope, SharingStarted.Eagerly, currentlyMetered())

    private fun currentlyMetered(): Boolean =
        connectivity.getNetworkCapabilities(connectivity.activeNetwork)?.isMeteredNetwork() == true

    private fun currentlyOnline(): Boolean =
        connectivity.getNetworkCapabilities(connectivity.activeNetwork)?.isUsable() == true

    private fun NetworkCapabilities.isMeteredNetwork(): Boolean = !hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)

    private fun NetworkCapabilities.isUsable(): Boolean =
        hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET) &&
            hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED)

    private companion object {
        const val STOP_TIMEOUT_MS = 5_000L
    }
}
