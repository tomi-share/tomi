package eu.shaffe.tomi.push

import android.content.Context

/** The push services of the open (`foss`) build, in order of preference: none yet. No Firebase and no Play services class in this build. */
object FlavorPush {
    fun providers(context: Context): List<PushProvider> = emptyList()
}
