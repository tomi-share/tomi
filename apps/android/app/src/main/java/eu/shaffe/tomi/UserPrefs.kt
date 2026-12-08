package eu.shaffe.tomi

import android.content.Context
import android.content.SharedPreferences
import androidx.core.content.edit
import eu.shaffe.tomi.ui.render.RenderMode

/** Small on-device preferences. Never stores item content. */
class UserPrefs(private val prefs: SharedPreferences) {
    constructor(context: Context) : this(context.getSharedPreferences("tomi_prefs", Context.MODE_PRIVATE))

    /** Last rendering chosen for rich text; becomes the default for the next cards (docs D29). */
    var preferredRenderMode: RenderMode?
        get() = prefs.getString(KEY_RENDER_MODE, null)?.let { name -> RenderMode.entries.firstOrNull { it.name == name } }
        set(value) = prefs.edit { if (value == null) remove(KEY_RENDER_MODE) else putString(KEY_RENDER_MODE, value.name) }

    /**
     * Line wrap of the code file screen (`CodeFileScreen`): off = long lines scroll sideways, on = lines fold to the screen width.
     * One choice for every file, kept between sessions. Off by default (code reads better unfolded).
     */
    var codeWrapEnabled: Boolean
        get() = prefs.getBoolean(KEY_CODE_WRAP, DEFAULT_CODE_WRAP)
        set(value) = prefs.edit { putBoolean(KEY_CODE_WRAP, value) }

    var onboardingDone: Boolean
        get() = prefs.getBoolean(KEY_ONBOARDING_DONE, false)
        set(value) = prefs.edit { putBoolean(KEY_ONBOARDING_DONE, value) }

    /**
     * The device left its space while the app had no window focus: whether the clipboard still holds a clip of Tomi could not be told
     * then (Android only shows its description to the focused app). Checked, and cleared, at the next focus.
     */
    var clipboardClearPending: Boolean
        get() = prefs.getBoolean(KEY_CLIPBOARD_CLEAR_PENDING, false)
        set(value) = prefs.edit { putBoolean(KEY_CLIPBOARD_CLEAR_PENDING, value) }

    /** The switch of the wake-up by push (Notifications screen). On by default: a phone that can be woken is, and nothing is asked. */
    var pushEnabled: Boolean
        get() = prefs.getBoolean(KEY_PUSH_ENABLED, true)
        set(value) = prefs.edit { putBoolean(KEY_PUSH_ENABLED, value) }

    /**
     * The relay was given a push address of this phone and was not told to forget it since: what lets "off" reach the relay after a restart
     * or an offline moment. The address itself is never stored here (the service gives it again at each start).
     */
    var pushRelayMayHoldAddress: Boolean
        get() = prefs.getBoolean(KEY_PUSH_RELAY_HOLDS, false)
        set(value) = prefs.edit { putBoolean(KEY_PUSH_RELAY_HOLDS, value) }

    /** The person dismissed the feed's hint that this phone cannot be woken while Tomi is closed ([eu.shaffe.tomi.push.PushHint]). Never reset. */
    var pushHintDismissed: Boolean
        get() = prefs.getBoolean(KEY_PUSH_HINT_DISMISSED, false)
        set(value) = prefs.edit { putBoolean(KEY_PUSH_HINT_DISMISSED, value) }

    /** The switch "Check for updates automatically" (`foss` build with an update address only). Off by default (opt-in: it contacts GitHub); the check can always be asked for by hand. */
    var updateCheckEnabled: Boolean
        get() = prefs.getBoolean(KEY_UPDATE_CHECK, false)
        set(value) = prefs.edit { putBoolean(KEY_UPDATE_CHECK, value) }

    /**
     * The person answered the feed's one-time question "Keep Tomi up to date?" ([eu.shaffe.tomi.update.UpdateOptInHint]), yes or "Not now".
     * Never reset: the question does not come back by itself (the Updates screen in the menu stays).
     */
    var updateOptInAnswered: Boolean
        get() = prefs.getBoolean(KEY_UPDATE_OPT_IN_ANSWERED, false)
        set(value) = prefs.edit { putBoolean(KEY_UPDATE_OPT_IN_ANSWERED, value) }

    /** Time of the last look for an update (wall clock, ms), whatever its outcome; 0 = never. */
    var updateLastAttemptMs: Long
        get() = prefs.getLong(KEY_UPDATE_LAST_ATTEMPT, 0L)
        set(value) = prefs.edit { putLong(KEY_UPDATE_LAST_ATTEMPT, value) }

    /** Whether that last look reached GitHub and understood the answer (a failed one is repeated sooner, see UpdatePolicy). */
    var updateLastAttemptOk: Boolean
        get() = prefs.getBoolean(KEY_UPDATE_LAST_OK, false)
        set(value) = prefs.edit { putBoolean(KEY_UPDATE_LAST_OK, value) }

    companion object {
        private const val KEY_UPDATE_CHECK = "update_check_enabled"
        private const val KEY_UPDATE_OPT_IN_ANSWERED = "update_opt_in_answered"
        private const val KEY_UPDATE_LAST_ATTEMPT = "update_last_attempt_ms"
        private const val KEY_UPDATE_LAST_OK = "update_last_attempt_ok"
        const val DEFAULT_CODE_WRAP = false
        private const val KEY_PUSH_HINT_DISMISSED = "push_hint_dismissed"
        const val KEY_CODE_WRAP = "code_wrap"
        private const val KEY_PUSH_ENABLED = "push_enabled"
        private const val KEY_PUSH_RELAY_HOLDS = "push_relay_holds_address"
        private const val KEY_RENDER_MODE = "render_mode"
        private const val KEY_ONBOARDING_DONE = "onboarding_done"
        private const val KEY_CLIPBOARD_CLEAR_PENDING = "clipboard_clear_pending"
    }
}
