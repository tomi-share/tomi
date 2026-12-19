package eu.shaffe.tomi.ui.network

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewModelScope
import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.TomiCore
import eu.shaffe.tomi.core.safeCore
import eu.shaffe.tomi.core.safeCoreOrNull
import eu.shaffe.tomi.ui.common.screenContentPadding
import eu.shaffe.tomi.ui.common.tomiContentInsets
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

/** The setting of this device: do the history transfers wait while the network is metered. The core keeps it; nothing is stored here. */
class MeteredSettingsViewModel(private val core: TomiCore) : ViewModel() {
    private val deferState = MutableStateFlow(false)
    val defer: StateFlow<Boolean> = deferState.asStateFlow()

    init {
        viewModelScope.launch { deferState.value = safeCoreOrNull { core.deferTransfersOnMetered() } ?: false }
    }

    /** The switch moves at once; if the core cannot keep the setting it goes back to what it was. */
    fun setDefer(defer: Boolean) {
        val before = deferState.value
        deferState.value = defer
        viewModelScope.launch {
            if (!safeCore { core.setDeferTransfersOnMetered(defer) }) deferState.value = before
        }
    }
}

/** The "Metered networks" screen: one switch, off by default, and what it does. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MeteredSettingsScreen(viewModel: MeteredSettingsViewModel, onBack: () -> Unit) {
    val defer by viewModel.defer.collectAsStateWithLifecycle()
    Scaffold(
        containerColor = MaterialTheme.colorScheme.background,
        topBar = {
            TopAppBar(
                colors = TopAppBarDefaults.topAppBarColors(containerColor = MaterialTheme.colorScheme.background),
                title = { Text(stringResource(R.string.metered_title)) },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Outlined.ArrowBack, contentDescription = stringResource(R.string.action_back))
                    }
                },
            )
        },
        contentWindowInsets = tomiContentInsets,
    ) { padding ->
        Column(
            Modifier.screenContentPadding(padding).fillMaxSize().verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            ListItem(
                colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                headlineContent = { Text(stringResource(R.string.metered_defer_switch)) },
                supportingContent = { Text(stringResource(R.string.metered_defer_desc)) },
                trailingContent = { Switch(checked = defer, onCheckedChange = viewModel::setDefer) },
            )
        }
    }
}
