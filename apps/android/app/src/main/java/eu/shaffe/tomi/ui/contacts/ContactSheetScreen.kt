package eu.shaffe.tomi.ui.contacts

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.StarBorder
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedCard
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.Contact
import eu.shaffe.tomi.core.ContactDevice
import eu.shaffe.tomi.core.ContactLinkState
import eu.shaffe.tomi.core.OfferState
import eu.shaffe.tomi.core.OutgoingOffer
import eu.shaffe.tomi.ui.common.FlagSecureEffect
import eu.shaffe.tomi.ui.common.TomiSnackbarHost
import eu.shaffe.tomi.ui.common.formatFileSize
import eu.shaffe.tomi.ui.common.formatRemaining
import eu.shaffe.tomi.ui.common.formatTimestamp
import eu.shaffe.tomi.ui.common.screenContentPadding
import eu.shaffe.tomi.ui.common.showFeedback
import eu.shaffe.tomi.ui.common.tomiContentInsets
import java.time.Instant

/** What the person asked to confirm before it is done. */
private sealed interface Pending {
    data class ConfirmDevice(val device: ContactDevice) : Pending
    data object Remove : Pending
    data object Block : Pending
    data class Withdraw(val offerId: String) : Pending
}

/**
 * The sheet of one contact: who they are and how the link was verified, the safety code behind "Show", their devices (confirm a new one),
 * favourite, rename, the files sent to them, and the two ways to end the link (remove, block). [onVerifyAgain] opens the exchange that verifies the
 * contact again; the "Verify again" button is shown only for a suspended contact or one that needs verifying, and not at all when it is null.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ContactSheetScreen(
    viewModel: ContactSheetViewModel,
    onBack: () -> Unit,
    onVerifyAgain: (() -> Unit)? = null,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val snackbar = remember { SnackbarHostState() }
    val resources = LocalResources.current
    var codeShown by remember { mutableStateOf(false) }
    var renaming by remember { mutableStateOf(false) }
    var pending by remember { mutableStateOf<Pending?>(null) }

    // No capture while the 20 digits are on screen, and they are hidden again as soon as the app leaves the screen.
    FlagSecureEffect(enabled = codeShown)
    LifecycleEventEffect(Lifecycle.Event.ON_STOP) { codeShown = false }

    LaunchedEffect(viewModel) {
        viewModel.failures.collect { snackbar.showFeedback(resources.getString(it.message)) }
    }
    // The contact is gone (removed or blocked here, or removed on another device of this person): nothing left to show.
    var left by remember { mutableStateOf(false) }
    LaunchedEffect(state.gone) {
        if (state.gone && !left) {
            left = true
            onBack()
        }
    }

    val contact = state.contact
    Scaffold(
        containerColor = MaterialTheme.colorScheme.background,
        topBar = {
            TopAppBar(
                colors = TopAppBarDefaults.topAppBarColors(containerColor = MaterialTheme.colorScheme.background),
                title = { Text(contact?.petname.orEmpty(), maxLines = 1, overflow = TextOverflow.Ellipsis) },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Outlined.ArrowBack, contentDescription = stringResource(R.string.action_back))
                    }
                },
                actions = {
                    if (contact != null) {
                        IconButton(enabled = !state.busy, onClick = { viewModel.setFavourite(!contact.favourite) }) {
                            Icon(
                                if (contact.favourite) Icons.Filled.Star else Icons.Outlined.StarBorder,
                                contentDescription = stringResource(
                                    if (contact.favourite) R.string.contact_favourite_remove else R.string.contact_favourite_add,
                                ),
                            )
                        }
                        IconButton(enabled = !state.busy, onClick = { renaming = true }) {
                            Icon(Icons.Outlined.Edit, contentDescription = stringResource(R.string.contact_rename))
                        }
                    }
                },
            )
        },
        snackbarHost = { TomiSnackbarHost(snackbar) },
        contentWindowInsets = tomiContentInsets,
    ) { padding ->
        Column(Modifier.screenContentPadding(padding).fillMaxSize()) {
            if (state.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
            if (contact != null) {
                SheetContent(
                    contact = contact,
                    offers = state.offers,
                    busy = state.busy,
                    codeShown = codeShown,
                    onToggleCode = { codeShown = !codeShown },
                    onConfirmDevice = { pending = Pending.ConfirmDevice(it) },
                    onVerifyAgain = onVerifyAgain,
                    onRemove = { pending = Pending.Remove },
                    onBlock = { pending = Pending.Block },
                    onWithdraw = { pending = Pending.Withdraw(it) },
                    onDismissOffer = viewModel::dismissOffer,
                )
            }
        }
    }

    if (renaming && contact != null) {
        RenameDialog(
            current = contact.petname,
            onSave = {
                viewModel.rename(it)
                renaming = false
            },
            onCancel = { renaming = false },
        )
    }
    if (contact != null) {
        pending?.let { request ->
            ConfirmDialog(
                request = request,
                name = contact.petname,
                onConfirm = {
                    pending = null
                    when (request) {
                        is Pending.ConfirmDevice -> viewModel.confirmDevice(request.device)
                        Pending.Remove -> viewModel.remove()
                        Pending.Block -> viewModel.block()
                        is Pending.Withdraw -> viewModel.withdraw(request.offerId)
                    }
                },
                onCancel = { pending = null },
            )
        }
    }
}

@Composable
private fun SheetContent(
    contact: Contact,
    offers: List<OutgoingOffer>,
    busy: Boolean,
    codeShown: Boolean,
    onToggleCode: () -> Unit,
    onConfirmDevice: (ContactDevice) -> Unit,
    onVerifyAgain: (() -> Unit)?,
    onRemove: () -> Unit,
    onBlock: () -> Unit,
    onWithdraw: (String) -> Unit,
    onDismissOffer: (String) -> Unit,
) {
    val suspended = contact.state == ContactLinkState.Suspended
    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 32.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        item(key = "identity") { Identity(contact) }
        if (suspended || contact.needsVerification) {
            item(key = "attention") { AttentionCard(suspended, onVerifyAgain) }
        }
        item(key = "safety") { SafetyCodeCard(contact, codeShown, onToggleCode) }
        item(key = "devices") { DevicesCard(contact, busy, onConfirmDevice) }
        if (offers.isNotEmpty()) {
            item(key = "sent-title") { SentHeader() }
            items(offers.size, key = { offers[it].offerId }) { index ->
                OfferCard(offers[index], busy, onWithdraw, onDismissOffer)
            }
        }
        item(key = "end") { EndLink(contact, busy, onRemove, onBlock) }
    }
}

@Composable
private fun Identity(contact: Contact) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(16.dp)) {
        Avatar(contact.petname, size = 56.dp)
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            // What the contact says they are called: nothing verifies it, so it is shown as a claim and only when it adds something.
            if (ContactListLogic.fold(contact.presentedName.trim()) != ContactListLogic.fold(contact.petname.trim()) &&
                contact.presentedName.isNotBlank()
            ) {
                Text(
                    stringResource(R.string.contact_presents_as, contact.presentedName),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            contact.level?.let { LevelBadge(it) }
        }
    }
}

@Composable
private fun AttentionCard(suspended: Boolean, onVerifyAgain: (() -> Unit)?) {
    OutlinedCard(border = BorderStroke(1.dp, MaterialTheme.colorScheme.error), modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Icon(Icons.Outlined.ErrorOutline, contentDescription = null, tint = MaterialTheme.colorScheme.error)
                Text(
                    stringResource(if (suspended) R.string.contact_suspended_title else R.string.contact_needs_verification_title),
                    style = MaterialTheme.typography.titleMedium,
                    color = MaterialTheme.colorScheme.error,
                )
            }
            Text(
                stringResource(if (suspended) R.string.contact_suspended_body else R.string.contact_needs_verification_body),
                style = MaterialTheme.typography.bodyMedium,
            )
            if (onVerifyAgain != null) {
                Button(onClick = onVerifyAgain, modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.contact_verify_again)) }
            }
        }
    }
}

@Composable
private fun SafetyCodeCard(contact: Contact, shown: Boolean, onToggle: () -> Unit) {
    OutlinedCard(modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(stringResource(R.string.contact_safety_code), style = MaterialTheme.typography.titleMedium)
            Text(
                stringResource(R.string.contact_safety_code_hint),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            if (shown) {
                // Five groups of four digits, two lines of at most three groups, as they are read aloud.
                val groups = contact.safetyCode.groups()
                Text(
                    groups.chunked(SAFETY_GROUPS_PER_LINE).joinToString("\n") { it.joinToString(" ") },
                    style = MaterialTheme.typography.titleLarge,
                    fontFamily = FontFamily.Monospace,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            OutlinedButton(onClick = onToggle) { Text(stringResource(if (shown) R.string.action_hide else R.string.action_reveal)) }
        }
    }
}

@Composable
private fun DevicesCard(contact: Contact, busy: Boolean, onConfirm: (ContactDevice) -> Unit) {
    val suspended = contact.state == ContactLinkState.Suspended
    OutlinedCard(modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(stringResource(R.string.devices_title), style = MaterialTheme.typography.titleMedium)
            if (contact.devices.isEmpty()) {
                Text(
                    stringResource(R.string.contact_devices_none),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            contact.devices.forEachIndexed { index, device ->
                if (index > 0) HorizontalDivider()
                DeviceRow(device, canConfirm = !suspended && !busy, onConfirm = { onConfirm(device) })
            }
        }
    }
}

@Composable
private fun DeviceRow(device: ContactDevice, canConfirm: Boolean, onConfirm: () -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(device.fingerprint, style = MaterialTheme.typography.bodyLarge, fontFamily = FontFamily.Monospace)
        val toConfirm = device.capable && !device.confirmed
        Text(
            stringResource(
                when {
                    !device.capable -> R.string.contact_device_not_capable
                    device.confirmed -> R.string.contact_device_confirmed
                    else -> R.string.contact_device_unconfirmed
                },
            ),
            style = MaterialTheme.typography.bodySmall,
            color = if (toConfirm) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant,
        )
        if (toConfirm) {
            Text(
                stringResource(R.string.contact_device_confirm_help),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            // Disabled, not hidden, while an action runs or the link is suspended: the button does not jump in and out.
            Button(enabled = canConfirm, onClick = onConfirm) { Text(stringResource(R.string.contact_device_confirm)) }
        }
    }
}

@Composable
private fun SentHeader() {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Text(stringResource(R.string.contact_sent_title), style = MaterialTheme.typography.titleMedium)
        Text(
            stringResource(R.string.contact_sent_hint),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

@Composable
private fun OfferCard(
    offer: OutgoingOffer,
    busy: Boolean,
    onWithdraw: (String) -> Unit,
    onDismiss: (String) -> Unit,
) {
    val context = LocalContext.current
    OutlinedCard(modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            // The names of the files are content: they are shown here, on this device, and nowhere else.
            Text(offerTitle(offer), style = MaterialTheme.typography.bodyLarge, fontFamily = FontFamily.Monospace, maxLines = 2, overflow = TextOverflow.Ellipsis)
            val label = stringResource(OfferCards.label(offer))
            val detail = when (offer.state) {
                OfferState.Pending, OfferState.Uploading ->
                    formatRemaining(offer.expiresAt)?.let { stringResource(R.string.expires_in, it) }
                OfferState.Accepted, OfferState.NotAccepted, OfferState.Failed -> formatTimestamp(context, offer.changedAt, Instant.now())
                OfferState.Withdrawn -> if (OfferCards.isBeingWithdrawn(offer)) null else formatTimestamp(context, offer.changedAt, Instant.now())
            }
            Text(
                if (detail != null) stringResource(R.string.contact_offer_state_detail, label, detail) else label,
                style = MaterialTheme.typography.bodySmall,
                color = if (offer.state == OfferState.Failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
            )
            when (OfferCards.action(offer)) {
                OfferAction.Withdraw -> OutlinedButton(enabled = !busy, onClick = { onWithdraw(offer.offerId) }) {
                    Text(stringResource(R.string.contact_offer_withdraw))
                }
                OfferAction.Dismiss -> TextButton(enabled = !busy, onClick = { onDismiss(offer.offerId) }) {
                    Text(stringResource(R.string.contact_offer_dismiss))
                }
                OfferAction.None -> Unit
            }
        }
    }
}

/** "name.pdf", "name.pdf + 2 more files", or "3 files · 4.2 MB" when this device does not know the names (an offer another device made). */
@Composable
private fun offerTitle(offer: OutgoingOffer): String {
    val context = LocalContext.current
    val first = OfferCards.firstName(offer)
    return when {
        first == null -> pluralStringResource(
            R.plurals.attachments_summary_files, offer.fileCount, offer.fileCount, formatFileSize(context, offer.totalBytes),
        )
        offer.fileCount > 1 -> stringResource(
            R.string.contact_offer_title_more,
            first,
            pluralStringResource(R.plurals.more_files, offer.fileCount - 1, offer.fileCount - 1),
        )
        else -> first
    }
}

@Composable
private fun EndLink(contact: Contact, busy: Boolean, onRemove: () -> Unit, onBlock: () -> Unit) {
    val danger = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error)
    Column(Modifier.fillMaxWidth()) {
        if (contact.blocked) {
            // The block is set on this device but the link is not closed at the relay yet (it was out of reach): blocking again is the retry. There is
            // no "Unblock" here, which would only undo a block that is half done.
            Text(
                stringResource(R.string.contact_blocked_pending),
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.error,
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp),
            )
        }
        TextButton(enabled = !busy, onClick = onBlock, colors = danger) { Text(stringResource(R.string.contact_block)) }
        TextButton(enabled = !busy, onClick = onRemove, colors = danger) { Text(stringResource(R.string.contact_remove)) }
    }
}

@Composable
private fun RenameDialog(current: String, onSave: (String) -> Unit, onCancel: () -> Unit) {
    var name by remember { mutableStateOf(current) }
    AlertDialog(
        onDismissRequest = onCancel,
        title = { Text(stringResource(R.string.contact_rename)) },
        text = {
            OutlinedTextField(
                value = name,
                onValueChange = { name = PetnameInput.clamp(it) },
                label = { Text(stringResource(R.string.contact_name_label)) },
                singleLine = true,
            )
        },
        confirmButton = {
            TextButton(enabled = PetnameInput.submitted(name) != null, onClick = { onSave(name) }) { Text(stringResource(R.string.action_save)) }
        },
        dismissButton = { TextButton(onClick = onCancel) { Text(stringResource(R.string.action_cancel)) } },
    )
}

@Composable
private fun ConfirmDialog(request: Pending, name: String, onConfirm: () -> Unit, onCancel: () -> Unit) {
    val title: String
    val body: String
    val action: String
    when (request) {
        is Pending.ConfirmDevice -> {
            title = stringResource(R.string.contact_confirm_device_title)
            body = stringResource(R.string.contact_confirm_device_body, name)
            action = stringResource(R.string.contact_action_confirm)
        }
        Pending.Remove -> {
            title = stringResource(R.string.contact_remove_title, name)
            body = stringResource(R.string.contact_remove_body)
            action = stringResource(R.string.contact_remove)
        }
        Pending.Block -> {
            title = stringResource(R.string.contact_block_title, name)
            body = stringResource(R.string.contact_block_body)
            action = stringResource(R.string.contact_block)
        }
        is Pending.Withdraw -> {
            title = stringResource(R.string.contact_withdraw_title)
            body = stringResource(R.string.contact_withdraw_body, name)
            action = stringResource(R.string.contact_offer_withdraw)
        }
    }
    val destructive = request == Pending.Remove || request == Pending.Block
    AlertDialog(
        onDismissRequest = onCancel,
        title = { Text(title) },
        text = { Text(body) },
        confirmButton = {
            TextButton(
                onClick = onConfirm,
                colors = if (destructive) ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error) else ButtonDefaults.textButtonColors(),
            ) { Text(action) }
        },
        dismissButton = { TextButton(onClick = onCancel) { Text(stringResource(R.string.action_cancel)) } },
    )
}

/** The 20 digits are five groups of four: read aloud three, then two. */
private const val SAFETY_GROUPS_PER_LINE = 3
