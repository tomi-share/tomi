package eu.shaffe.tomi.ui.pairing

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.PhoneAndroid
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.ListItemDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import eu.shaffe.tomi.R
import eu.shaffe.tomi.ui.theme.TomiTheme

/** What the field takes; the rule itself is the core's (`isValidDeviceName`), checked when the space is created or joined. */
internal const val MAX_DEVICE_NAME_INPUT = 64

/**
 * The name of this device, prefilled by the app: a card with a pencil that opens the edition in a dialog. It says who sees the name,
 * the administrator of the relay included, before anything is sent. Shared by "create your space" and "join your space".
 */
@Composable
internal fun DeviceNameField(name: String, onNameChange: (String) -> Unit, enabled: Boolean) {
    var editing by remember { mutableStateOf(false) }
    Surface(
        shape = TomiTheme.shapes.card,
        color = MaterialTheme.colorScheme.surface,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth(),
    ) {
        ListItem(
            colors = ListItemDefaults.colors(containerColor = Color.Transparent),
            leadingContent = {
                Surface(shape = CircleShape, color = MaterialTheme.colorScheme.primaryContainer, modifier = Modifier.size(40.dp)) {
                    Box(contentAlignment = Alignment.Center) {
                        Icon(Icons.Outlined.PhoneAndroid, contentDescription = null, tint = MaterialTheme.colorScheme.onPrimaryContainer)
                    }
                }
            },
            overlineContent = { Text(stringResource(R.string.create_name_label)) },
            headlineContent = { Text(name, style = MaterialTheme.typography.titleMedium) },
            supportingContent = { Text(stringResource(R.string.device_name_hint)) },
            trailingContent = {
                IconButton(onClick = { editing = true }, enabled = enabled) {
                    Icon(Icons.Outlined.Edit, contentDescription = stringResource(R.string.create_name_edit))
                }
            },
        )
    }
    if (editing) {
        DeviceNameDialog(
            current = name,
            onSave = {
                onNameChange(it)
                editing = false
            },
            onDismiss = { editing = false },
        )
    }
}

/** This only edits the name: it is checked when the space is created or joined. */
@Composable
private fun DeviceNameDialog(current: String, onSave: (String) -> Unit, onDismiss: () -> Unit) {
    var draft by remember { mutableStateOf(current) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(stringResource(R.string.create_name_label)) },
        text = {
            OutlinedTextField(
                value = draft,
                onValueChange = { draft = it },
                supportingText = { Text(stringResource(R.string.device_name_hint)) },
                singleLine = true,
                shape = TomiTheme.shapes.field,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                modifier = Modifier.fillMaxWidth(),
            )
        },
        confirmButton = { TextButton(onClick = { onSave(draft) }) { Text(stringResource(R.string.action_save)) } },
        dismissButton = { TextButton(onClick = onDismiss) { Text(stringResource(R.string.action_cancel)) } },
    )
}
