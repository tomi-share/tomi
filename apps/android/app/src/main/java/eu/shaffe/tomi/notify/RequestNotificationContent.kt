package eu.shaffe.tomi.notify

import androidx.annotation.StringRes
import eu.shaffe.tomi.R

/**
 * Everything a "New request" notification is made of, with no Android type in it so that a test can pin it down.
 *
 * It is generic on purpose (`spec/contacts-v1.md` 7.2, `docs/contacts-direct-sharing.md` 13.6): the title and the text are string resources,
 * fixed, and the notification is built from nothing else. It never names the contact, a file, a size or a count, on the lock screen or
 * off it, and it never carries an Accept action (nor any other: [ACTION_BUTTONS] is zero, and a request is answered on the Requests screen,
 * where the warnings are). The person opens Tomi to see who asks for what.
 */
object RequestNotificationContent {
    /** One notification for all the requests: the next one replaces it instead of stacking (it never says how many). */
    const val NOTIFICATION_ID = 0x7251

    // Not `const`: resource ids are not constants in this build (non-final R classes).
    @StringRes
    val TITLE: Int = R.string.notif_request_title

    @StringRes
    val TEXT: Int = R.string.notif_request_text

    /** What the lock screen shows: the same two lines, never more than the unlocked notification. */
    @StringRes
    val PUBLIC_TITLE: Int = TITLE

    @StringRes
    val PUBLIC_TEXT: Int = TEXT

    /** The buttons of the notification. None: no "Accept", and no "Refuse" either (that answer is the Requests screen's). */
    const val ACTION_BUTTONS = 0

    /**
     * The action of the intent a tap sends to the main activity: it opens the Requests screen. It is an internal command, never read from a
     * URI ([eu.shaffe.tomi.deeplink.DeepLinkParser] has no word for it): all it does is navigate.
     */
    const val ACTION_OPEN_REQUESTS = "eu.shaffe.tomi.action.OPEN_REQUESTS"
}
