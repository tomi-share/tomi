package eu.shaffe.tomi.push

import android.content.Context

/** The push services of the open (`foss`) build, in order of preference: UnifiedPush only. No Firebase and no Play services class in this build. */
object FlavorPush {
    fun providers(context: Context): List<PushProvider> = listOf(UnifiedPushProvider(context))

    /** Called when the process starts: nothing to prepare in this build. */
    fun onApplicationCreate(context: Context) = Unit
}
