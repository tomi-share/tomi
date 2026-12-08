package eu.shaffe.tomi.update

/**
 * When the feed asks, once, whether Tomi may look for updates by itself (the check contacts GitHub, so it is off until the person says yes).
 * Same idea as [eu.shaffe.tomi.push.PushHint]: a suggestion that is shown until it is answered, never again after.
 */
object UpdateOptInHint {
    /**
     * @param checkEnabled the switch "Check for updates automatically" is already on: nothing to ask.
     * @param answered the person already chose "Turn on" or "Not now" (never reset).
     * @param updateBannerActive an update offer, a download or a failure is on screen: the feed does not stack a question on it.
     */
    fun shouldShow(checkEnabled: Boolean, answered: Boolean, updateBannerActive: Boolean): Boolean =
        !checkEnabled && !answered && !updateBannerActive
}
