package eu.shaffe.tomi.ui.feed

import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import eu.shaffe.tomi.R
import eu.shaffe.tomi.UserPrefs
import eu.shaffe.tomi.push.PushHint
import eu.shaffe.tomi.push.PushState
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn

/** Whether [PushHintBanner] is on screen: [PushHint.shouldShow] on the live push state and on what the person already dismissed. */
class PushHintViewModel(pushState: StateFlow<PushState>, private val prefs: UserPrefs) : ViewModel() {
    private val dismissed = MutableStateFlow(prefs.pushHintDismissed)

    val visible: StateFlow<Boolean> = combine(pushState, dismissed, PushHint::shouldShow)
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5_000), false)

    /**
     * Whether the feed offers the Notifications screen at all: not when the relay sends no wake-up through any service of this build
     * ([PushState.relayOffers]), since there would be nothing to switch on.
     */
    val panelOffered: StateFlow<Boolean> = pushState.map { it.relayOffers }
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5_000), true)

    /** "Later": remembered, the banner does not come back by itself (the Notifications screen is still in the menu). */
    fun dismiss() {
        prefs.pushHintDismissed = true
        dismissed.value = true
    }
}

/**
 * At the top of the feed when this phone cannot be woken while Tomi is closed (no UnifiedPush distributor, no Google service): what to
 * install, and the Notifications screen where it is picked. Unlike the other banners of the feed it is a suggestion, so it can be
 * dismissed. Same card as the others, text buttons, no icon.
 */
@Composable
fun PushHintBanner(onSetUp: () -> Unit, onDismiss: () -> Unit, modifier: Modifier = Modifier) {
    BannerCard(
        title = stringResource(R.string.push_hint_title),
        text = stringResource(R.string.push_hint_text),
        progress = false,
        modifier = modifier,
    ) {
        BannerButton(stringResource(R.string.push_hint_action), enabled = true, onClick = onSetUp)
        BannerButton(stringResource(R.string.action_later), enabled = true, onClick = onDismiss)
    }
}
