package eu.shaffe.tomi.ui.send

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import eu.shaffe.tomi.R
import eu.shaffe.tomi.security.AuthOutcome
import eu.shaffe.tomi.ui.common.rememberAuthenticator
import kotlinx.coroutines.launch

/**
 * Asked before hidden content goes to a contact, every time: who it goes to ([petname]) and what that means, then the fingerprint, the face or the
 * screen lock, never remembered. It says nothing of the content itself (no title, no file name). [onConfirmed] is called once, after both.
 *
 * A phone with no screen lock cannot confirm: the dialog says so and nothing is sent. A prompt that was cancelled leaves the dialog open.
 */
@Composable
fun ConfirmHiddenSend(petname: String, onConfirmed: () -> Unit, onDismiss: () -> Unit) {
    val authenticator = rememberAuthenticator()
    val scope = rememberCoroutineScope()
    var asking by remember { mutableStateOf(false) }
    var unavailable by remember { mutableStateOf(false) }
    AlertDialog(
        // The dialog stays while the prompt is on top of it: its scope runs the prompt.
        onDismissRequest = { if (!asking) onDismiss() },
        title = { Text(stringResource(R.string.hidden_send_title, petname)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(stringResource(R.string.hidden_send_body, petname))
                if (unavailable) {
                    Text(stringResource(R.string.toast_biometric_unavailable), color = MaterialTheme.colorScheme.error)
                }
            }
        },
        confirmButton = {
            TextButton(
                enabled = !asking,
                onClick = {
                    asking = true
                    scope.launch {
                        val outcome = try {
                            authenticator?.forContactSend() ?: AuthOutcome.Unavailable
                        } finally {
                            asking = false
                        }
                        unavailable = outcome == AuthOutcome.Unavailable
                        if (outcome == AuthOutcome.Success) {
                            onDismiss()
                            onConfirmed()
                        }
                    }
                },
            ) { Text(stringResource(R.string.action_send)) }
        },
        dismissButton = { TextButton(enabled = !asking, onClick = onDismiss) { Text(stringResource(R.string.action_cancel)) } },
    )
}
