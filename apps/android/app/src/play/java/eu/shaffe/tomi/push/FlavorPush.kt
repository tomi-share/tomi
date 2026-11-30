package eu.shaffe.tomi.push

import android.content.Context

/** The push services of the `play` build, in order of preference: none yet. */
object FlavorPush {
    fun providers(context: Context): List<PushProvider> = emptyList()
}
