package eu.shaffe.tomi.push

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** When the feed points the person to the Notifications screen: only if push is wanted, in a real space, with no service to use, and not dismissed. */
class PushHintTest {
    private val nothingToUse = PushState(enabled = true, inSpace = true, usable = emptySet())

    @Test
    fun shownWhenNoServiceCanBeUsed() {
        assertTrue(PushHint.shouldShow(nothingToUse, dismissed = false))
    }

    @Test
    fun staysAwayOnceDismissed() {
        assertFalse(PushHint.shouldShow(nothingToUse, dismissed = true))
    }

    @Test
    fun goesAwayWhenADistributorIsInstalled() {
        assertFalse(PushHint.shouldShow(nothingToUse.copy(usable = setOf(PushService.UnifiedPush)), dismissed = false))
    }

    @Test
    fun notShownWhereFirebaseTakesOver() {
        assertFalse(PushHint.shouldShow(nothingToUse.copy(usable = setOf(PushService.Fcm)), dismissed = false))
    }

    @Test
    fun notShownWhileSeveralDistributorsAwaitAChoice() {
        // Usable but not chosen: the Notifications screen already asks, the hint would say the wrong thing.
        assertFalse(PushHint.shouldShow(nothingToUse.copy(usable = setOf(PushService.UnifiedPush), needsChoice = true), dismissed = false))
    }

    @Test
    fun notShownWhenTheRelayOffersNothingOfOurs() {
        assertFalse(PushHint.shouldShow(nothingToUse.copy(relayOffers = false), dismissed = false))
    }

    @Test
    fun notShownWhenThePersonSwitchedPushOff() {
        assertFalse(PushHint.shouldShow(nothingToUse.copy(enabled = false), dismissed = false))
    }

    @Test
    fun notShownOutsideARealSpace() {
        // The first state before the manager has looked, the demo, and a device that is not paired.
        assertFalse(PushHint.shouldShow(PushState(), dismissed = false))
        assertFalse(PushHint.shouldShow(nothingToUse.copy(inSpace = false), dismissed = false))
    }
}
