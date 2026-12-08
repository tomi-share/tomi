package eu.shaffe.tomi.ui.update

import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import eu.shaffe.tomi.R
import eu.shaffe.tomi.UserPrefs
import eu.shaffe.tomi.ui.feed.BannerButton
import eu.shaffe.tomi.ui.feed.BannerCard
import eu.shaffe.tomi.update.UpdateController
import eu.shaffe.tomi.update.UpdateOptInHint
import eu.shaffe.tomi.update.UpdateState
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn

/**
 * Whether [UpdateOptInBanner] is on screen: [UpdateOptInHint.shouldShow] on the live switch, the update banner and what the person already
 * answered. [controller] is null where there is no updater (`play` build, no update address): the question is never asked there.
 */
class UpdateOptInViewModel(private val controller: UpdateController?, private val prefs: UserPrefs) : ViewModel() {
    private val answered = MutableStateFlow(prefs.updateOptInAnswered)

    val visible: StateFlow<Boolean> = if (controller == null) {
        MutableStateFlow(false)
    } else {
        combine(controller.enabled, answered, controller.banner) { enabled, answered, banner ->
            UpdateOptInHint.shouldShow(checkEnabled = enabled, answered = answered, updateBannerActive = banner !is UpdateState.Idle)
        }.stateIn(viewModelScope, SharingStarted.WhileSubscribed(5_000), false)
    }

    /** "Turn on": the daily look is on, and the first one is made now so that the person sees the result. */
    fun turnOn() {
        controller ?: return
        answer()
        controller.setEnabled(true)
        controller.checkNow()
    }

    /** "Not now": remembered, the question does not come back by itself (the Updates screen is still in the menu). */
    fun notNow() = answer()

    private fun answer() {
        prefs.updateOptInAnswered = true
        answered.value = true
    }
}

/**
 * At the top of the feed, once, until answered: may Tomi look for a new version about once a day? Same card as the other banners.
 * Says plainly what that contacts and what it does not do.
 */
@Composable
fun UpdateOptInBanner(onTurnOn: () -> Unit, onNotNow: () -> Unit, modifier: Modifier = Modifier) {
    BannerCard(
        title = stringResource(R.string.update_optin_title),
        text = stringResource(R.string.update_optin_text),
        progress = false,
        modifier = modifier,
    ) {
        BannerButton(stringResource(R.string.update_optin_action), enabled = true, onClick = onTurnOn)
        BannerButton(stringResource(R.string.update_optin_dismiss), enabled = true, onClick = onNotNow)
    }
}
