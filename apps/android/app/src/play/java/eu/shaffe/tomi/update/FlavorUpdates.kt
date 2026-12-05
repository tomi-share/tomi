package eu.shaffe.tomi.update

import android.content.Context

/**
 * The `play` build does not update itself: the Play Store does, and Play forbids the permission that installing a package needs.
 * No updater class is reachable from here, and `BuildConfig.UPDATE_MANIFEST_URL` is empty in this build.
 */
object FlavorUpdates {
    @Suppress("UNUSED_PARAMETER")
    fun create(context: Context): UpdateBackend? = null
}
