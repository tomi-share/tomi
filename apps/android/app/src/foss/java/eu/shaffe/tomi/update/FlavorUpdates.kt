package eu.shaffe.tomi.update

import android.content.Context
import eu.shaffe.tomi.BuildConfig

/**
 * The `foss` build updates itself from the GitHub release whose manifest is [BuildConfig.UPDATE_MANIFEST_URL]. The address is empty in a
 * build that did not ask for it (a fork with its own application id, see app/build.gradle.kts): then there is no updater, no screen and
 * no request.
 */
object FlavorUpdates {
    fun create(context: Context): UpdateBackend? {
        val url = BuildConfig.UPDATE_MANIFEST_URL
        return if (url.isEmpty()) null else GitHubUpdateBackend(context.applicationContext, url)
    }
}
