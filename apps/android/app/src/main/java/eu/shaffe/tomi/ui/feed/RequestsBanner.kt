package eu.shaffe.tomi.ui.feed

import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.ContactsCore
import eu.shaffe.tomi.ui.contacts.RequestLogic
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn

/** How many requests wait for an answer, for the banner of the feed: zero while the relay does not offer contacts (never in the demo). */
class RequestsBannerViewModel(contacts: ContactsCore) : ViewModel() {
    val pending: StateFlow<Int> = combine(contacts.available, contacts.requests) { available, requests ->
        if (available) RequestLogic.pendingCount(requests) else 0
    }.stateIn(viewModelScope, SharingStarted.WhileSubscribed(5_000), 0)
}

/**
 * At the top of the feed while requests wait for an answer: a contact offered files, and nothing comes in until the person says yes. Same
 * card as the other banners. Unlike the hint about push it is not dismissed ("Later"): it goes away by itself once every request is answered.
 * It says how many, never who or what.
 */
@Composable
fun RequestsBanner(count: Int, onOpen: () -> Unit, modifier: Modifier = Modifier) {
    BannerCard(
        title = stringResource(R.string.requests_title),
        text = pluralStringResource(R.plurals.requests_banner_text, count, count),
        progress = false,
        modifier = modifier,
    ) {
        BannerButton(stringResource(R.string.action_open), enabled = true, onClick = onOpen)
    }
}
