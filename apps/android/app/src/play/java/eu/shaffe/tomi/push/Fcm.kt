package eu.shaffe.tomi.push

import android.content.Context
import com.google.android.gms.common.ConnectionResult
import com.google.android.gms.common.GoogleApiAvailabilityLight
import com.google.firebase.FirebaseApp
import com.google.firebase.FirebaseOptions
import com.google.firebase.messaging.FirebaseMessaging
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import eu.shaffe.tomi.AppContainer
import eu.shaffe.tomi.BuildConfig
import eu.shaffe.tomi.TomiApplication

/**
 * Wake-up through Firebase Cloud Messaging, in the `play` build only. Used when no UnifiedPush distributor is installed.
 *
 * Firebase is started by hand from four values given to the build ([BuildConfig.FCM_PROJECT_ID] and the others, never committed:
 * `docs/push-android.md`), not from a `google-services.json` and not by the Google Services plugin. Without them [isUsable] is false:
 * the build is the same app with FCM switched off. Play services missing, disabled or too old count as "no FCM" the same way.
 *
 * Nothing starts on its own: automatic initialisation is off in the manifest, the token is asked for by [start] (the person has push on,
 * in a space) and deleted by [stop] (push off, or the device left its space), so that Google forgets this phone.
 */
class FcmProvider(private val context: Context) : PushProvider {
    override val service = PushService.Fcm

    override fun isUsable(): Boolean = BuildConfig.FCM_ENABLED && playServicesAvailable()

    override fun start() {
        val messaging = messaging() ?: return
        messaging.isAutoInitEnabled = true
        messaging.token.addOnCompleteListener { task ->
            // A failed request (no network, Play services busy) is asked again at the next start or when the token changes.
            if (!task.isSuccessful) return@addOnCompleteListener
            val token = task.result?.takeIf { it.isNotEmpty() } ?: return@addOnCompleteListener
            (context.applicationContext as TomiApplication).withContainer { it.push.onAddress(PushService.Fcm, token) }
        }
    }

    override fun stop() {
        val messaging = messaging() ?: return
        messaging.deleteToken()
        messaging.isAutoInitEnabled = false
    }

    private fun playServicesAvailable(): Boolean = try {
        GoogleApiAvailabilityLight.getInstance().isGooglePlayServicesAvailable(context) == ConnectionResult.SUCCESS
    } catch (_: Exception) {
        false
    }

    /** The messaging client of the Firebase app built from the four values; null when it cannot be. */
    private fun messaging(): FirebaseMessaging? = try {
        if (ensureFirebaseApp(context)) FirebaseMessaging.getInstance() else null
    } catch (_: Exception) {
        null
    }

    companion object {
        /**
         * Starts the default Firebase app from the four build values, once per process; false when FCM is not configured. Done at the
         * start of the process ([FlavorPush.onApplicationCreate]), not on first use: a wake-up that starts the process reaches
         * [TomiFirebaseService] before anything else of the app runs.
         */
        fun ensureFirebaseApp(context: Context): Boolean {
            if (!BuildConfig.FCM_ENABLED) return false
            if (FirebaseApp.getApps(context).isNotEmpty()) return true
            val options = FirebaseOptions.Builder()
                .setProjectId(BuildConfig.FCM_PROJECT_ID)
                .setApplicationId(BuildConfig.FCM_APP_ID)
                .setApiKey(BuildConfig.FCM_API_KEY)
                .setGcmSenderId(BuildConfig.FCM_SENDER_ID)
                .build()
            return FirebaseApp.initializeApp(context, options) != null
        }
    }
}

/**
 * What Firebase delivers. The message has constant content (`{"w":"1"}`) and is never read: it is a wake-up ([PushWake]). A new token
 * (Firebase renews it) goes to [PushManager]; it is a secret and never reaches a log.
 */
class TomiFirebaseService : FirebaseMessagingService() {
    override fun onMessageReceived(message: RemoteMessage) {
        PushWake.enqueue(applicationContext)
    }

    override fun onNewToken(token: String) {
        val app = applicationContext as TomiApplication
        app.withContainer { container: AppContainer -> container.push.onAddress(PushService.Fcm, token) }
    }
}
