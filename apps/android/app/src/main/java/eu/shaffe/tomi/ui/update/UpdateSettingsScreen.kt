package eu.shaffe.tomi.ui.update

import android.text.format.DateUtils
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import eu.shaffe.tomi.R
import eu.shaffe.tomi.ui.common.screenContentPadding
import eu.shaffe.tomi.ui.common.tomiContentInsets
import eu.shaffe.tomi.update.CheckStatus
import eu.shaffe.tomi.update.UpdateController
import eu.shaffe.tomi.update.UpdateState

/**
 * The Updates screen: the switch of the daily look for a newer version, the installed version, when Tomi last looked, and "Check now".
 * A version that was found is offered here too, with the card of the feed, even once "Later" put it away there.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun UpdateSettingsScreen(controller: UpdateController, onBack: () -> Unit) {
    val enabled by controller.enabled.collectAsStateWithLifecycle()
    val check by controller.check.collectAsStateWithLifecycle()
    val state by controller.state.collectAsStateWithLifecycle()
    val lastAttempt by controller.lastAttemptMs.collectAsStateWithLifecycle()
    val context = LocalContext.current

    Scaffold(
        containerColor = MaterialTheme.colorScheme.background,
        topBar = {
            TopAppBar(
                colors = TopAppBarDefaults.topAppBarColors(containerColor = MaterialTheme.colorScheme.background),
                title = { Text(stringResource(R.string.update_title)) },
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
                headlineContent = { Text(stringResource(R.string.update_switch)) },
                supportingContent = { Text(stringResource(R.string.update_switch_desc)) },
                trailingContent = { Switch(checked = enabled, onCheckedChange = controller::setEnabled) },
            )
            HorizontalDivider()

            Text(
                stringResource(R.string.update_version, controller.installed.versionName),
                style = MaterialTheme.typography.bodyLarge,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
            )
            if (lastAttempt > 0) {
                val time = DateUtils.formatDateTime(
                    context,
                    lastAttempt,
                    DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_SHOW_TIME or DateUtils.FORMAT_ABBREV_MONTH,
                )
                Text(
                    stringResource(R.string.update_last_check, time),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(horizontal = 16.dp),
                )
            }
            val status = when (check) {
                CheckStatus.Checking -> R.string.update_checking
                CheckStatus.UpToDate -> R.string.update_up_to_date
                // The card below says it, with the version and what to do.
                CheckStatus.UpdateAvailable -> R.string.update_found.takeIf { state == UpdateState.Idle }
                CheckStatus.Failed -> R.string.update_check_failed
                CheckStatus.Idle -> null
            }
            if (status != null) {
                Text(
                    stringResource(status),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp),
                )
            }
            UpdateBanner(state, controller, offerLater = false)
            OutlinedButton(
                onClick = controller::checkNow,
                enabled = check != CheckStatus.Checking,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
            ) { Text(stringResource(R.string.update_check_now)) }
        }
    }
}
