package eu.shaffe.tomi.push

/**
 * When the feed tells the person, once and calmly, that this phone cannot be woken while Tomi is closed and what would fix it.
 *
 * Why it exists: without a UnifiedPush distributor (and, in the `foss` build, there is no other service), nothing arrives until Tomi is
 * opened, and nothing else says so. UnifiedPush's own guidance (unifiedpush.org/developers/ux) is to fall back when no distributor is
 * available and to inform the person before asking them to choose one. The Notifications screen holds the explanation and the way to
 * the list of distributors; this is only the pointer to it, and "Later" is remembered so that it never comes back by itself.
 */
object PushHint {
    /** The list of UnifiedPush distributors, maintained by the project (the page the Notifications screen opens). */
    const val DISTRIBUTORS_URL = "https://unifiedpush.org/users/distributors/"

    /**
     * Shown when push is wanted (the person's switch is on), in a real space (never in the demo), and no service can be used on this phone:
     * no distributor, and no Google service either (the `play` build with Play services does not show it: Firebase takes over). Not
     * shown either when the relay itself sends no wake-up through a service of this build ([PushState.relayOffers]): installing a
     * distributor would change nothing. It goes away by itself as soon as a distributor is installed, and stays away once dismissed.
     */
    fun shouldShow(state: PushState, dismissed: Boolean): Boolean =
        !dismissed && state.inSpace && state.enabled && state.relayOffers && state.usable.isEmpty()
}
