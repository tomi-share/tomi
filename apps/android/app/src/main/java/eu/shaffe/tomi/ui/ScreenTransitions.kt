package eu.shaffe.tomi.ui

import androidx.compose.animation.AnimatedContentTransitionScope
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.FastOutLinearInEasing
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.unveilIn
import androidx.compose.animation.veilOut
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.unit.LayoutDirection
import androidx.navigation.NavBackStackEntry

/** How one screen replaces another. The same motion is played backwards when the screen is left. */
internal enum class ScreenMotion {
    /**
     * One level deeper (contacts, a contact, an item, the settings...): the transition of the system since Android 14, as in its
     * settings. The new screen slides in over the whole width; the one below moves back a quarter and darkens.
     */
    Level,

    /** The send screen, a task opened and closed over the feed: an opaque sheet that rises from the bottom. */
    Task,

    /** The image viewer, full screen on black: a plain fade. */
    Fade,
}

internal fun motionBetween(from: String?, to: String?): ScreenMotion = when {
    from == Routes.VIEWER || to == Routes.VIEWER -> ScreenMotion.Fade
    from == Routes.SEND || to == Routes.SEND -> ScreenMotion.Task
    else -> ScreenMotion.Level
}

private typealias ScreenScope = AnimatedContentTransitionScope<NavBackStackEntry>

private const val SLIDE_MS = 400
private const val TASK_ENTER_MS = 350
private const val TASK_LEAVE_MS = 250
private const val COVER_MS = 200
private const val FADE_OUT_MS = 90

/** The whole back gesture: its progress moves along this duration, and what is left of it is played when the finger lifts. */
private const val GESTURE_MS = 300

/** How far the screen below a level sits, as a share of the width: it comes back from there. */
private const val BELOW_SHIFT = 4

/** Over the screen below another one: they share the same background, so this is what shows the edge of the one on top. */
private val Veil = Color.Black.copy(alpha = 0.32f)

/** Material 3 "emphasized": quick to start, long to settle. */
private val Emphasized = CubicBezierEasing(0.2f, 0f, 0f, 1f)

/** Material 3 "emphasized decelerate", for the sheet that rises. */
private val Settle = CubicBezierEasing(0.05f, 0.7f, 0.1f, 1f)

/**
 * The transitions of the [androidx.navigation.compose.NavHost]. Its defaults are a 700 ms fade and, for the back gesture, a screen that
 * shrinks to 70 % and vanishes at once.
 *
 * The NavHost draws the screen that comes in above the other one, and the one that leaves by going back above the one it uncovers. Every
 * screen is a Scaffold, so opaque: a screen that slides over another hides it.
 *
 * @param forward 1, or -1 when the layout is right to left: the side a deeper screen comes in from.
 * @param sentEntryId the send screen that leaves because the item was sent: it goes up, while a send screen that is closed goes back down.
 */
internal class ScreenTransitions(
    private val forward: Int,
    private val sentEntryId: () -> String?,
) {
    fun enter(scope: ScreenScope): EnterTransition = when (scope.motion()) {
        ScreenMotion.Level -> slideInHorizontally(tween(SLIDE_MS, easing = Emphasized)) { forward * it }
        ScreenMotion.Task -> slideInVertically(tween(TASK_ENTER_MS, easing = Settle)) { it }
        ScreenMotion.Fade -> fadeIn(tween(COVER_MS))
    }

    fun exit(scope: ScreenScope): ExitTransition = when (scope.motion()) {
        ScreenMotion.Level -> slideOutHorizontally(tween(SLIDE_MS, easing = Emphasized)) { -forward * it / BELOW_SHIFT } +
            veilOut(tween(SLIDE_MS), targetColor = Veil)
        ScreenMotion.Task -> veilOut(tween(TASK_ENTER_MS), targetColor = Veil)
        // Stays in place until the screen that comes over it is opaque.
        ScreenMotion.Fade -> fadeOut(tween(FADE_OUT_MS, delayMillis = COVER_MS))
    }

    fun popEnter(scope: ScreenScope): EnterTransition = when (scope.motion()) {
        ScreenMotion.Level -> slideInHorizontally(tween(SLIDE_MS, easing = Emphasized)) { -forward * it / BELOW_SHIFT } +
            unveilIn(tween(SLIDE_MS), initialColor = Veil)
        ScreenMotion.Task -> unveilIn(tween(TASK_LEAVE_MS), initialColor = Veil)
        // Already there, under the screen that leaves.
        ScreenMotion.Fade -> EnterTransition.None
    }

    fun popExit(scope: ScreenScope): ExitTransition = when (scope.motion()) {
        ScreenMotion.Level -> slideOutHorizontally(tween(SLIDE_MS, easing = Emphasized)) { forward * it }
        ScreenMotion.Task -> {
            val sent = scope.initialState.id == sentEntryId()
            slideOutVertically(tween(TASK_LEAVE_MS, easing = FastOutLinearInEasing)) { if (sent) -it else it }
        }
        ScreenMotion.Fade -> fadeOut(tween(COVER_MS))
    }

    /**
     * The back gesture plays the same motion as going back, at the pace of the finger (linear, so that the screen stays under it), and
     * the rest of it when the finger lifts. A gesture from either edge moves the screen the same way: the screen below is on that side.
     */
    fun gestureEnter(scope: ScreenScope): EnterTransition = when (scope.motion()) {
        ScreenMotion.Level -> slideInHorizontally(tween(GESTURE_MS, easing = LinearEasing)) { -forward * it / BELOW_SHIFT } +
            unveilIn(tween(GESTURE_MS, easing = LinearEasing), initialColor = Veil)
        ScreenMotion.Task -> unveilIn(tween(GESTURE_MS, easing = LinearEasing), initialColor = Veil)
        ScreenMotion.Fade -> EnterTransition.None
    }

    fun gestureExit(scope: ScreenScope): ExitTransition = when (scope.motion()) {
        ScreenMotion.Level -> slideOutHorizontally(tween(GESTURE_MS, easing = LinearEasing)) { forward * it }
        // A send screen closed by the gesture goes back down, as when it is closed.
        ScreenMotion.Task -> slideOutVertically(tween(GESTURE_MS, easing = LinearEasing)) { it }
        ScreenMotion.Fade -> fadeOut(tween(GESTURE_MS, easing = LinearEasing))
    }

    private fun ScreenScope.motion() = motionBetween(initialState.destination.route, targetState.destination.route)
}

@Composable
internal fun rememberScreenTransitions(sentEntryId: () -> String?): ScreenTransitions {
    val forward = if (LocalLayoutDirection.current == LayoutDirection.Rtl) -1 else 1
    val currentSentEntryId by rememberUpdatedState(sentEntryId)
    return remember(forward) { ScreenTransitions(forward = forward, sentEntryId = { currentSentEntryId() }) }
}
