package eu.shaffe.tomi.update

import eu.shaffe.tomi.BuildConfig
import org.junit.Assert.assertEquals
import org.junit.Assume.assumeTrue
import org.junit.Test

/** Runs once per flavor: each build reads the manifest of its own APK, so that an update never turns a `foss` copy into a `play` one. */
class UpdateFamilyTest {
    @Test
    fun `each flavor reads its own manifest`() {
        // A fork with its own application id and no address has no updater.
        assumeTrue(BuildConfig.UPDATE_MANIFEST_URL.isNotEmpty())
        val expected = mapOf("foss" to "latest-android.json", "play" to "latest-android-play.json")
        assertEquals(expected.getValue(BuildConfig.FLAVOR), BuildConfig.UPDATE_MANIFEST_URL.substringAfterLast('/'))
    }
}
