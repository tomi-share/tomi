package eu.shaffe.tomi.ui.push

import android.content.Intent
import android.net.Uri
import android.provider.Settings
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import eu.shaffe.tomi.R
import eu.shaffe.tomi.push.PushHint
import eu.shaffe.tomi.push.PushManager
import eu.shaffe.tomi.push.PushService
import eu.shaffe.tomi.push.PushState
import eu.shaffe.tomi.ui.common.screenContentPadding
import eu.shaffe.tomi.ui.common.tomiContentInsets

/**
 * The Notifications screen: the switch of the wake-up by push, which service is in use and what it learns, what to do when none can be
 * used (a sentence, never a prompt anywhere else), and the note about battery optimization. Everything it says is about the wake-up:
 * the notifications themselves (what an item shows, never anything of a hidden one) are the app's and have their own channels.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PushSettingsScreen(manager: PushManager, onBack: () -> Unit) {
    val state by manager.state.collectAsStateWithLifecycle()
    // A distributor installed or removed while the app was away: looked at again each time the screen comes back.
    LifecycleEventEffect(Lifecycle.Event.ON_START) { manager.refresh() }
    var choosing by remember { mutableStateOf(false) }

    Scaffold(
        containerColor = MaterialTheme.colorScheme.background,
        topBar = {
            TopAppBar(
                colors = TopAppBarDefaults.topAppBarColors(containerColor = MaterialTheme.colorScheme.background),
                title = { Text(stringResource(R.string.push_title)) },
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
                headlineContent = { Text(stringResource(R.string.push_switch)) },
                supportingContent = { Text(stringResource(R.string.push_switch_desc)) },
                trailingContent = { Switch(checked = state.enabled, onCheckedChange = manager::setEnabled) },
            )
            HorizontalDivider()

            Text(
                statusText(state),
                style = MaterialTheme.typography.bodyLarge,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
            )
            learnsText(state.service)?.let {
                Text(
                    it,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(horizontal = 16.dp),
                )
            }
            if (state.enabled && state.relayOffers && state.usable.isEmpty()) {
                // No distributor and no Google service: said once, here. Nothing is asked of the person anywhere else.
                Text(
                    stringResource(R.string.push_none_hint),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                )
                DistributorsLink()
            }
            if (state.canChoose || state.needsChoice) {
                OutlinedButton(
                    onClick = { choosing = true },
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                ) { Text(stringResource(R.string.push_choose_distributor)) }
            }

            HorizontalDivider(Modifier.padding(top = 8.dp))
            BatteryNote()
        }
    }

    if (choosing) {
        DistributorDialog(manager, onDismiss = { choosing = false })
    }
}

@Composable
private fun statusText(state: PushState): String = when {
    !state.enabled || !state.inSpace -> stringResource(R.string.push_status_off)
    !state.relayOffers -> stringResource(R.string.push_status_relay_none)
    state.relayFailed -> stringResource(R.string.push_status_relay_failed)
    state.service == PushService.UnifiedPush -> {
        val name = state.label ?: stringResource(R.string.push_distributor_unknown)
        if (state.registered) stringResource(R.string.push_status_unifiedpush, name) else stringResource(R.string.push_status_connecting)
    }
    state.service == PushService.Fcm ->
        if (state.registered) stringResource(R.string.push_status_fcm) else stringResource(R.string.push_status_connecting)
    state.needsChoice -> stringResource(R.string.push_status_choose)
    else -> stringResource(R.string.push_status_none)
}

/** What the service in use learns, in a sentence: its address and the time of each signal, never what is received. */
@Composable
private fun learnsText(service: PushService?): String? = when (service) {
    PushService.UnifiedPush -> stringResource(R.string.push_learns_unifiedpush)
    PushService.Fcm -> stringResource(R.string.push_learns_fcm)
    null -> null
}

/** Opens the project's list of UnifiedPush distributors in the browser (the only network address this screen knows, and it is not Tomi's). */
@Composable
private fun DistributorsLink() {
    val context = LocalContext.current
    OutlinedButton(
        onClick = {
            try {
                context.startActivity(
                    Intent(Intent.ACTION_VIEW, Uri.parse(PushHint.DISTRIBUTORS_URL)).addCategory(Intent.CATEGORY_BROWSABLE)
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
                )
            } catch (_: Exception) {
                // A phone without a browser: the sentence above still names what to install.
            }
        },
        modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
    ) { Text(stringResource(R.string.push_distributors_link)) }
}

/** Battery saving can delay (or hold back) the wake-ups: the system list of optimized apps is one tap away. */
@Composable
private fun BatteryNote() {
    val context = LocalContext.current
    Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(stringResource(R.string.push_battery_title), style = MaterialTheme.typography.titleSmall)
        Text(
            stringResource(R.string.push_battery_desc),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        TextButton(
            onClick = {
                try {
                    context.startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                } catch (_: Exception) {
                    // A phone without that screen: the note stays, there is nothing to open.
                }
            },
        ) { Text(stringResource(R.string.push_battery_action)) }
    }
}

/** The installed UnifiedPush distributors: one is used by Tomi, and this is where it is chosen or changed. */
@Composable
private fun DistributorDialog(manager: PushManager, onDismiss: () -> Unit) {
    val choices = remember { manager.choices(PushService.UnifiedPush) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.push_choose_distributor)) },
        text = {
            Column {
                choices.forEach { choice ->
                    ListItem(
                        colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                        headlineContent = { Text(choice.label) },
                        leadingContent = { RadioButton(selected = choice.selected, onClick = null) },
                        modifier = Modifier.clickable {
                            manager.choose(PushService.UnifiedPush, choice.id)
                            onDismiss()
                        },
                    )
                }
            }
        },
        confirmButton = {},
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_cancel)) } },
    )
}
