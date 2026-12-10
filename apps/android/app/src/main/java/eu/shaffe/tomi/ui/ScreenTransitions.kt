package eu.shaffe.tomi.ui

import androidx.activity.BackEventCompat
import androidx.compose.animation.AnimatedContentScope
import androidx.compose.animation.AnimatedContentTransitionScope
import androidx.compose.animation.EnterExitState
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.FastOutLinearInEasing
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.LinearOutSlowInEasing
import androidx.compose.animation.core.animateDp
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.scaleOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.unveilIn
import androidx.compose.animation.veilOut
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.navigation.NavBackStackEntry

/** How one screen replaces another. The same motion is played backwards when the screen is left. */
internal enum class ScreenMotion {
    /** One level deeper (contacts, a contact, an item, the settings...): a short horizontal slide. */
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

/** Which way a screen follows the finger of a back gesture: away from the edge it started from (1 = to the right). */
internal fun gestureDirection(swipeEdge: Int): Int = if (swipeEdge == BackEventCompat.EDGE_RIGHT) -1 else 1

private typealias ScreenScope = AnimatedContentTransitionScope<NavBackStackEntry>

private const val SLIDE_MS = 300
private const val FADE_OUT_MS = 90
private const val TASK_ENTER_MS = 350
private const val TASK_LEAVE_MS = 250
private const val COVER_MS = 200

/** The whole back gesture: its progress moves along this duration, and what is left of it is played when the finger lifts. */
private const val GESTURE_MS = 350
private const val GESTURE_FADE_MS = 120
private const val GESTURE_CORNER_MS = 100
private const val GESTURE_SCALE = 0.9f

private val LevelShift = 30.dp
private val GestureShift = 96.dp
private val GestureCorner = 28.dp

/** Over the screen below a sheet or a screen held by the finger: they share the same background, so this is what shows the edges. */
private val Veil = Color.Black.copy(alpha = 0.32f)

/** Material 3 "emphasized decelerate": quick to start, soft to settle. */
private val Settle = CubicBezierEasing(0.05f, 0.7f, 0.1f, 1f)

/**
 * The transitions of the [androidx.navigation.compose.NavHost]. Its defaults are a 700 ms fade and, for the back gesture, a screen that
 * shrinks to 70 % and vanishes at once.
 *
 * @param sentEntryId the send screen that leaves because the item was sent: it goes up, while a send screen that is closed goes back down.
 */
internal class ScreenTransitions(
    private val levelShift: Int,
    private val gestureShift: Int,
    private val sentEntryId: () -> String?,
) {
    fun enter(scope: ScreenScope): EnterTransition = when (scope.motion()) {
        ScreenMotion.Level -> slideInHorizontally(tween(SLIDE_MS, easing = Settle)) { levelShift } + fadeInAfterTheOther()
        ScreenMotion.Task -> slideInVertically(tween(TASK_ENTER_MS, easing = Settle)) { it }
        ScreenMotion.Fade -> fadeIn(tween(COVER_MS))
    }

    fun exit(scope: ScreenScope): ExitTransition = when (scope.motion()) {
        ScreenMotion.Level -> slideOutHorizontally(tween(SLIDE_MS, easing = Settle)) { -levelShift } + fadeOut(tween(FADE_OUT_MS))
        ScreenMotion.Task -> veilOut(tween(TASK_ENTER_MS), targetColor = Veil)
        // Stays in place until the screen that comes over it is opaque.
        ScreenMotion.Fade -> fadeOut(tween(FADE_OUT_MS, delayMillis = COVER_MS))
    }

    fun popEnter(scope: ScreenScope): EnterTransition = when (scope.motion()) {
        ScreenMotion.Level -> slideInHorizontally(tween(SLIDE_MS, easing = Settle)) { -levelShift } + fadeInAfterTheOther()
        ScreenMotion.Task -> unveilIn(tween(TASK_LEAVE_MS), initialColor = Veil)
        // Already there, under the screen that leaves.
        ScreenMotion.Fade -> EnterTransition.None
    }

    fun popExit(scope: ScreenScope): ExitTransition = when (scope.motion()) {
        ScreenMotion.Level -> slideOutHorizontally(tween(SLIDE_MS, easing = Settle)) { levelShift } + fadeOut(tween(FADE_OUT_MS))
        ScreenMotion.Task -> {
            val sent = scope.initialState.id == sentEntryId()
            slideOutVertically(tween(TASK_LEAVE_MS, easing = FastOutLinearInEasing)) { if (sent) -it else it }
        }
        ScreenMotion.Fade -> fadeOut(tween(COVER_MS))
    }

    /** The screen below, uncovered by the back gesture. It does not move: a gap would open at the edge of the display. */
    fun gestureEnter(): EnterTransition = unveilIn(tween(GESTURE_MS), initialColor = Veil)

    /** The screen under the finger: it shrinks a little and moves, and only fades at the very end (once the gesture is confirmed). */
    fun gestureExit(scope: ScreenScope, swipeEdge: Int): ExitTransition {
        val leave = scaleOut(tween(GESTURE_MS, easing = LinearOutSlowInEasing), targetScale = GESTURE_SCALE) +
            fadeOut(tween(GESTURE_FADE_MS, delayMillis = GESTURE_MS - GESTURE_FADE_MS))
        return when (scope.motion()) {
            ScreenMotion.Level ->
                leave + slideOutHorizontally(tween(GESTURE_MS, easing = LinearEasing)) { gestureDirection(swipeEdge) * gestureShift }
            ScreenMotion.Task -> leave + slideOutVertically(tween(GESTURE_MS, easing = LinearEasing)) { it / 8 }
            ScreenMotion.Fade -> leave
        }
    }

    private fun ScreenScope.motion() = motionBetween(initialState.destination.route, targetState.destination.route)

    /** The two screens have the same background: shown one after the other, their texts never overlap. */
    private fun fadeInAfterTheOther() = fadeIn(tween(SLIDE_MS - FADE_OUT_MS, delayMillis = FADE_OUT_MS, easing = LinearOutSlowInEasing))
}

@Composable
internal fun rememberScreenTransitions(sentEntryId: () -> String?): ScreenTransitions {
    val density = LocalDensity.current
    val forward = if (LocalLayoutDirection.current == LayoutDirection.Rtl) -1 else 1
    val currentSentEntryId by rememberUpdatedState(sentEntryId)
    return remember(density, forward) {
        with(density) {
            ScreenTransitions(
                levelShift = forward * LevelShift.roundToPx(),
                gestureShift = GestureShift.roundToPx(),
                sentEntryId = { currentSentEntryId() },
            )
        }
    }
}

/** A screen of the app: its corners are rounded while it leaves, which is what makes it a sheet under the finger during a back gesture. */
@Composable
internal fun AnimatedContentScope.ScreenFrame(content: @Composable () -> Unit) {
    val corner = transition.animateDp(transitionSpec = { tween(GESTURE_CORNER_MS) }, label = "screen corners") { state ->
        if (state == EnterExitState.PostExit) GestureCorner else 0.dp
    }
    Box(
        Modifier
            .fillMaxSize()
            // Read in the layer only: the animation never recomposes the screen.
            .graphicsLayer {
                val radius = corner.value
                clip = radius > 0.dp
                shape = RoundedCornerShape(radius)
            },
    ) {
        content()
    }
}
