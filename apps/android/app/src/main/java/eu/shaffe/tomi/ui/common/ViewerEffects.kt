package eu.shaffe.tomi.ui.common

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import eu.shaffe.tomi.core.TomiItem

/**
 * Closes the screen once [item] disappears after having been seen (deleted or expired); an id that never existed stays put so
 * the screen can show its "not found" / empty message.
 */
@Composable
fun CloseWhenItemDeletedEffect(item: TomiItem?, onClose: () -> Unit) {
    val currentOnClose by rememberUpdatedState(onClose)
    var existed by remember { mutableStateOf(false) }
    LaunchedEffect(item) {
        if (item != null) existed = true else if (existed) currentOnClose()
    }
}

/**
 * Guards a full-screen viewer (image viewer, code screen) for a hidden item:
 * - asks [authorize] before returning true, closing via [onClose] if refused;
 * - keeps `FLAG_SECURE` on the window while the item is hidden;
 * - closes the viewer on `ON_STOP` unless the activity is only recreating for a configuration change.
 */
@Composable
fun rememberSecretViewerAccess(
    item: TomiItem?,
    onClose: () -> Unit,
    authorize: suspend (TomiItem) -> Boolean,
): Boolean {
    val currentOnClose by rememberUpdatedState(onClose)
    val currentAuthorize by rememberUpdatedState(authorize)
    val isSecret = item?.secret == true
    var unlocked by remember { mutableStateOf(false) }
    LaunchedEffect(item?.id, isSecret) {
        val current = item
        if (current == null || !current.secret) return@LaunchedEffect
        unlocked = false
        if (currentAuthorize(current)) unlocked = true else currentOnClose()
    }
    FlagSecureEffect(enabled = isSecret)
    val activity = LocalContext.current.findActivity()
    LifecycleEventEffect(Lifecycle.Event.ON_STOP) {
        if (isSecret && activity?.isChangingConfigurations != true) currentOnClose()
    }
    return unlocked
}
