package eu.shaffe.tomi.ui.feed

import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.TomiCore
import eu.shaffe.tomi.core.safeCore
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch

/**
 * The history transfers that wait for a network that is not metered, for the banner of the feed, and "Continue on this connection". A
 * transfer is told apart by its id, which never reaches a screen. Empty almost always (the setting is off by default).
 */
class MeteredTransferViewModel(private val core: TomiCore) : ViewModel() {
    /** Transfers already allowed, the call not back yet: it advances the transfer now and blocks on the network. Hidden meanwhile. */
    private val allowing = MutableStateFlow<Set<String>>(emptySet())

    /** The transfers to offer "Continue" for, those being allowed excluded. */
    val waiting: StateFlow<List<String>> = combine(core.transfersWaitingForUnmetered, allowing) { ids, busy -> ids.filterNot { it in busy } }
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5_000), emptyList())

    fun continueOnThisConnection() {
        val ids = waiting.value
        if (ids.isEmpty()) return
        allowing.value += ids
        viewModelScope.launch {
            ids.forEach { id -> safeCore { core.allowTransferOnMetered(id) } }
            allowing.value -= ids.toSet()
        }
    }
}

/**
 * At the top of the feed while a history transfer waits for a network that is not metered: it is not failed, it goes on by itself on another
 * network, or now if the person says so. Same card as the other banners.
 */
@Composable
fun MeteredTransferBanner(onContinue: () -> Unit, modifier: Modifier = Modifier) {
    BannerCard(
        title = stringResource(R.string.metered_title),
        text = stringResource(R.string.metered_waiting),
        progress = false,
        modifier = modifier,
    ) {
        BannerButton(stringResource(R.string.metered_continue), enabled = true, onClick = onContinue)
    }
}
