package eu.shaffe.tomi.push

import android.content.Context
import android.content.pm.PackageManager
import eu.shaffe.tomi.TomiApplication
import org.unifiedpush.android.connector.FailedReason
import org.unifiedpush.android.connector.UnifiedPush
import org.unifiedpush.android.connector.data.PushEndpoint
import org.unifiedpush.android.connector.data.PushMessage
import org.unifiedpush.android.connector.data.ResolvedDistributor
import org.unifiedpush.android.connector.PushService as UnifiedPushService

/** The one registration of this app with its distributor (Tomi has no reason for several). */
private const val INSTANCE = "default"

/** What the distributor shows next to the registration of Tomi (its own list of apps). */
private const val MESSAGE_FOR_DISTRIBUTOR = "Tomi"

/**
 * Wake-up through UnifiedPush: the person installs a distributor app (ntfy, ...), which gives this phone an **endpoint URL**; the relay
 * POSTs a constant message to it (`spec/api-v1.md` 6.5) and the distributor hands it to [TomiPushService]. No Google service is in the path.
 *
 * Which distributor: the one the person chose ([choose]), else the system default (the only one installed, or the one set as default in
 * the UnifiedPush ecosystem). Several installed and none chosen is [needsChoice]: nothing starts until the person picks, and the
 * Notifications screen is where they do.
 */
class UnifiedPushProvider(private val context: Context) : PushProvider {
    override val service = PushService.UnifiedPush

    override fun isUsable(): Boolean = UnifiedPush.getDistributors(context).isNotEmpty()

    override fun needsChoice(): Boolean =
        UnifiedPush.getSavedDistributor(context) == null &&
            UnifiedPush.resolveDefaultDistributor(context) is ResolvedDistributor.ToSelect

    /** Registers with the distributor in use; it answers with the endpoint (again, if it was already given) through [TomiPushService]. */
    override fun start() {
        UnifiedPush.tryUseCurrentOrDefaultDistributor(context) { usable ->
            if (usable) UnifiedPush.register(context, INSTANCE, MESSAGE_FOR_DISTRIBUTOR, null)
        }
    }

    /** The distributor forgets the endpoint: no more wake-ups. The choice of distributor is kept for the next time. */
    override fun stop() {
        UnifiedPush.unregister(context, INSTANCE)
    }

    override fun label(): String? = (UnifiedPush.getSavedDistributor(context) ?: defaultDistributor())?.let(::appLabel)

    override fun choices(): List<PushChoice> {
        val saved = UnifiedPush.getSavedDistributor(context)
        return UnifiedPush.getDistributors(context).map { PushChoice(it, appLabel(it), it == saved) }
    }

    override fun choose(id: String) {
        // Only a package that is a distributor of this phone can be saved.
        if (id in UnifiedPush.getDistributors(context)) UnifiedPush.saveDistributor(context, id)
    }

    private fun defaultDistributor(): String? = (UnifiedPush.resolveDefaultDistributor(context) as? ResolvedDistributor.Found)?.packageName

    private fun appLabel(packageName: String): String = try {
        val packages = context.packageManager
        packages.getApplicationLabel(packages.getApplicationInfo(packageName, PackageManager.ApplicationInfoFlags.of(0))).toString()
    } catch (_: PackageManager.NameNotFoundException) {
        packageName
    }
}

/**
 * What the distributor tells the app, through the connector library (which binds this service). The endpoint is a secret: it goes to
 * [PushManager] and nowhere else, never to a log. A message is a wake-up and its bytes are never read.
 */
class TomiPushService : UnifiedPushService() {
    override fun onNewEndpoint(endpoint: PushEndpoint, instance: String) {
        // A temporary endpoint is a placeholder the distributor replaces once it is connected: not registered with the relay.
        if (endpoint.temporary) return
        val url = endpoint.url
        withContainer { it.push.onAddress(PushService.UnifiedPush, url) }
    }

    override fun onMessage(message: PushMessage, instance: String) {
        PushWake.enqueue(applicationContext)
    }

    override fun onRegistrationFailed(reason: FailedReason, instance: String) {
        when (reason) {
            // The distributor could not reach its own server, or failed: it tries again by itself, the address is not dead.
            FailedReason.NETWORK, FailedReason.INTERNAL_ERROR -> Unit
            // It needs the person (open the distributor), or wants a key Tomi does not use: not asked again against their will.
            FailedReason.ACTION_REQUIRED, FailedReason.VAPID_REQUIRED -> withContainer { it.push.onAddressLost(PushService.UnifiedPush) }
        }
    }

    /** The person removed Tomi from the distributor, or the distributor dropped it: the address is dead. */
    override fun onUnregistered(instance: String) {
        withContainer { it.push.onAddressLost(PushService.UnifiedPush) }
    }

    private fun withContainer(block: suspend (eu.shaffe.tomi.AppContainer) -> Unit) {
        (applicationContext as TomiApplication).withContainer(block)
    }
}
