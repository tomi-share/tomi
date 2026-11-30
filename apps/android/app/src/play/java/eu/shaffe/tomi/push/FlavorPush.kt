package eu.shaffe.tomi.push

import android.content.Context

/** The push services of the `play` build, in order of preference: UnifiedPush, then Firebase Cloud Messaging (when configured and usable). */
object FlavorPush {
    fun providers(context: Context): List<PushProvider> = listOf(UnifiedPushProvider(context), FcmProvider(context))

    /** Called when the process starts, before anything else of the app: Firebase must be there when a wake-up starts the process. */
    fun onApplicationCreate(context: Context) {
        try {
            FcmProvider.ensureFirebaseApp(context)
        } catch (_: Exception) {
            // No FCM in this process: UnifiedPush and the foreground doorbell are unaffected.
        }
    }
}
