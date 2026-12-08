package eu.shaffe.tomi.update

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** When the feed asks, once, whether Tomi may look for updates by itself. */
class UpdateOptInHintTest {
    @Test
    fun shownWhenTheCheckIsOffAndNothingWasAnswered() {
        assertTrue(UpdateOptInHint.shouldShow(checkEnabled = false, answered = false, updateBannerActive = false))
    }

    @Test
    fun notShownOnceAnswered() {
        // "Not now" leaves the switch off and the question must not come back.
        assertFalse(UpdateOptInHint.shouldShow(checkEnabled = false, answered = true, updateBannerActive = false))
    }

    @Test
    fun notShownWhenTheCheckIsAlreadyOn() {
        assertFalse(UpdateOptInHint.shouldShow(checkEnabled = true, answered = false, updateBannerActive = false))
    }

    @Test
    fun notStackedOnAnUpdateBanner() {
        // A look made by hand found a version: the offer is on screen, the question waits.
        assertFalse(UpdateOptInHint.shouldShow(checkEnabled = false, answered = false, updateBannerActive = true))
        assertTrue(UpdateOptInHint.shouldShow(checkEnabled = false, answered = false, updateBannerActive = false))
    }
}
