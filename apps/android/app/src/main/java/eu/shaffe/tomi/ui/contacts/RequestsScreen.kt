package eu.shaffe.tomi.ui.contacts

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.ExpandLess
import androidx.compose.material.icons.outlined.ExpandMore
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedCard
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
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
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.ContactRequest
import eu.shaffe.tomi.core.RequestStatus
import eu.shaffe.tomi.ui.common.TomiSnackbarHost
import eu.shaffe.tomi.ui.common.formatFileSize
import eu.shaffe.tomi.ui.common.formatRemaining
import eu.shaffe.tomi.ui.common.formatTimestamp
import eu.shaffe.tomi.ui.common.rememberNow
import eu.shaffe.tomi.ui.common.screenContentPadding
import eu.shaffe.tomi.ui.common.showFeedback
import eu.shaffe.tomi.ui.common.tomiContentInsets
import eu.shaffe.tomi.ui.theme.TomiFonts
import eu.shaffe.tomi.ui.theme.TomiTheme
import java.time.Instant

/**
 * The requests: what contacts offered to send, and nothing of it before the person agrees. Newest first, the first pending request expanded and
 * the others collapsed; every transfer is accepted or refused on its own card (there is no "accept all"). A card shows the sender, the message
 * (title, link, text: never HTML), the names and sizes of the files, the count and the total, how long the request lives and what the sender
 * suggests about keeping the copies, with the warnings that cannot be dismissed. No preview of a file and no thumbnail: no file was downloaded,
 * and the core read only the capped envelope. Of hidden content the card says that it is hidden, the number of files and their size, nothing else.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun RequestsScreen(viewModel: RequestsViewModel, onBack: () -> Unit) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val snackbar = remember { SnackbarHostState() }
    val resources = LocalResources.current
    // The request whose sender the person is about to block (confirmed first, like the button of a contact's page).
    var blocking by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(viewModel) {
        viewModel.failures.collect { snackbar.showFeedback(resources.getString(it.message)) }
    }

    Scaffold(
        containerColor = MaterialTheme.colorScheme.background,
        topBar = {
            TopAppBar(
                colors = TopAppBarDefaults.topAppBarColors(containerColor = MaterialTheme.colorScheme.background),
                title = { Text(stringResource(R.string.requests_title)) },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Outlined.ArrowBack, contentDescription = stringResource(R.string.action_back))
                    }
                },
                actions = {
                    if (state.pendingCount > 0) {
                        Surface(
                            shape = MaterialTheme.shapes.large,
                            color = MaterialTheme.colorScheme.primaryContainer,
                            contentColor = MaterialTheme.colorScheme.onPrimaryContainer,
                            modifier = Modifier.padding(end = 12.dp),
                        ) {
                            Text(
                                pluralStringResource(R.plurals.contacts_requests_pending, state.pendingCount, state.pendingCount),
                                style = MaterialTheme.typography.labelLarge,
                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp),
                            )
                        }
                    }
                },
            )
        },
        snackbarHost = { TomiSnackbarHost(snackbar) },
        contentWindowInsets = tomiContentInsets,
    ) { padding ->
        Column(Modifier.screenContentPadding(padding).fillMaxSize()) {
            if (state.loaded) {
                RequestList(
                    state = state,
                    onExpand = viewModel::expand,
                    onKeep = viewModel::setKeep,
                    onAccept = viewModel::accept,
                    onRefuse = viewModel::refuse,
                    onBlock = { blocking = it },
                    onDismiss = viewModel::dismiss,
                )
            }
        }
    }

    blocking?.let { offerId ->
        val card = state.open.firstOrNull { it.request.offerId == offerId }
        // The request went away meanwhile (answered elsewhere, expired): nothing to block from here.
        if (card == null) {
            blocking = null
        } else {
            val name = card.request.from?.petname.orEmpty()
            AlertDialog(
                onDismissRequest = { blocking = null },
                title = { Text(stringResource(R.string.contact_block_title, name)) },
                text = { Text(stringResource(R.string.contact_block_body)) },
                confirmButton = {
                    TextButton(
                        onClick = {
                            blocking = null
                            viewModel.block(offerId)
                        },
                        colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error),
                    ) { Text(stringResource(R.string.contact_block)) }
                },
                dismissButton = { TextButton(onClick = { blocking = null }) { Text(stringResource(R.string.action_cancel)) } },
            )
        }
    }
}

@Composable
private fun RequestList(
    state: RequestsUiState,
    onExpand: (String) -> Unit,
    onKeep: (String, Boolean) -> Unit,
    onAccept: (String) -> Unit,
    onRefuse: (String) -> Unit,
    onBlock: (String) -> Unit,
    onDismiss: (String) -> Unit,
) {
    LazyColumn(
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 32.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        item(key = "intro") {
            Text(
                stringResource(R.string.requests_intro),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        if (state.open.isEmpty() && state.answered.isEmpty()) {
            item(key = "empty") {
                Text(
                    stringResource(R.string.requests_empty),
                    style = MaterialTheme.typography.bodyLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(vertical = 24.dp),
                )
            }
        }
        items(state.open, key = { it.request.offerId }) { card ->
            if (card.expanded) {
                ExpandedRequest(
                    card = card,
                    onKeep = { onKeep(card.request.offerId, it) },
                    onAccept = { onAccept(card.request.offerId) },
                    onRefuse = { onRefuse(card.request.offerId) },
                    onBlock = { onBlock(card.request.offerId) },
                )
            } else {
                CollapsedRequest(card.request, onClick = { onExpand(card.request.offerId) })
            }
        }
        if (state.answered.isNotEmpty()) {
            item(key = "answered-title") {
                Text(
                    stringResource(R.string.requests_answered_title),
                    style = MaterialTheme.typography.titleMedium,
                    modifier = Modifier.padding(top = 12.dp),
                )
            }
            items(state.answered, key = { it.offerId }) { request -> AnsweredRequest(request, onDismiss = { onDismiss(request.offerId) }) }
        }
        item(key = "limits") {
            Text(
                stringResource(R.string.requests_limits, RequestLogic.MAX_PENDING_PER_CONTACT, RequestLogic.OFFER_LIFETIME_DAYS),
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 4.dp, vertical = 8.dp),
            )
        }
    }
}

/** The name this person gave the sender, or "Unknown sender" for a request that could not be attributed. */
@Composable
private fun senderName(request: ContactRequest): String = request.from?.petname ?: stringResource(R.string.requests_sender_unknown)

/**
 * "2 files · 4.1 MB", or "Text" for a message without files, after "Hidden content" when it is hidden (which says nothing of a message: whether there
 * is one is not known before the acceptance). The names are never part of a line that is not the file list.
 */
@Composable
private fun countAndSize(request: ContactRequest): String {
    val count = request.preview?.fileCount ?: 0
    val hidden = if (RequestLogic.isHidden(request)) stringResource(R.string.hidden_content) else null
    if (count == 0) return hidden ?: stringResource(R.string.kind_text)
    val total = formatFileSize(LocalContext.current, request.preview?.totalBytes ?: 0L)
    return listOfNotNull(hidden, pluralStringResource(R.plurals.attachments_summary_files, count, count, total)).joinToString(" · ")
}

/** "when it came · expires in 7 days": the expiry only while there is time left. */
@Composable
private fun whenAndExpiry(request: ContactRequest): String {
    val context = LocalContext.current
    val now = rememberNow(request.expiresAt)
    val left = formatRemaining(request.expiresAt, now)
    return listOfNotNull(
        formatTimestamp(context, request.receivedAt, now),
        left?.let { stringResource(R.string.expires_in, it) },
    ).joinToString(" · ")
}

@Composable
private fun CollapsedRequest(request: ContactRequest, onClick: () -> Unit) {
    val warned = RequestLogic.warnings(request).isNotEmpty()
    OutlinedCard(modifier = Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = onClick)) {
        Row(
            Modifier.heightIn(min = 64.dp).padding(horizontal = 16.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Avatar(request.from?.petname.orEmpty().ifEmpty { "?" })
            Column(Modifier.weight(1f)) {
                Text(senderName(request), style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(
                    listOf(countAndSize(request), whenAndExpiry(request)).joinToString(" · "),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (warned) {
                Icon(
                    Icons.Outlined.ErrorOutline,
                    contentDescription = stringResource(R.string.requests_has_warning),
                    tint = TomiTheme.colors.warning,
                    modifier = Modifier.size(20.dp),
                )
            }
            Icon(Icons.Outlined.ExpandMore, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun ExpandedRequest(
    card: RequestCardState,
    onKeep: (Boolean) -> Unit,
    onAccept: () -> Unit,
    onRefuse: () -> Unit,
    onBlock: () -> Unit,
) {
    val request = card.request
    val name = senderName(request)
    val files = request.preview?.files.orEmpty()
    OutlinedCard(modifier = Modifier.fillMaxWidth().animateContentSize()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Avatar(request.from?.petname.orEmpty().ifEmpty { "?" })
                Column(Modifier.weight(1f)) {
                    Text(
                        when {
                            RequestLogic.isHidden(request) -> stringResource(R.string.requests_wants_to_send_hidden, name)
                            files.isEmpty() -> stringResource(R.string.requests_wants_to_send_message, name)
                            else -> pluralStringResource(R.plurals.requests_wants_to_send, files.size, files.size, name)
                        },
                        style = MaterialTheme.typography.titleMedium,
                    )
                    Text(
                        listOf(countAndSize(request), whenAndExpiry(request)).joinToString(" · "),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Icon(Icons.Outlined.ExpandLess, contentDescription = null, tint = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            request.from?.level?.let { LevelBadge(it) }

            // The warnings come with the buttons: there is no way to dismiss them, and no button that skips them.
            card.warnings.forEach { WarningCard(it) }

            if (RequestLogic.isHidden(request)) Text(stringResource(R.string.requests_hidden_note), style = MaterialTheme.typography.bodyMedium)

            // What came with the files: the title, the link, then the text (Markdown only when the sender said so), as the feed shows them.
            // Nothing for hidden content: the core gives no message and no name before the acceptance.
            request.preview?.message?.let { OfferMessageView(it) }

            if (files.isNotEmpty()) FileList(files.map { it.name to it.size })

            // Shown only when the sender suggested a keep time. The sender never imposes an expiry: unticked, the copies never expire.
            request.preview?.keepSuggestion?.let { suggestion ->
                val base = remember { Instant.now() }
                val label = formatRemaining(base.plus(suggestion), base).orEmpty()
                Row(
                    Modifier
                        .fillMaxWidth()
                        .toggleable(value = card.keep, enabled = !card.working, role = Role.Switch, onValueChange = onKeep),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Column(Modifier.weight(1f)) {
                        Text(stringResource(R.string.requests_keep_title, label), style = MaterialTheme.typography.bodyMedium)
                        Text(
                            stringResource(R.string.requests_keep_help, name),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Switch(checked = card.keep, onCheckedChange = null, enabled = !card.working)
                }
            }

            if (request.status == RequestStatus.Accepting || card.working) {
                Text(stringResource(R.string.requests_accepting), style = MaterialTheme.typography.bodySmall)
                LinearProgressIndicator(Modifier.fillMaxWidth())
            }
            if (request.handledElsewhere) {
                Note(stringResource(R.string.requests_handled_elsewhere))
            }
            if (card.contactSuspended) {
                Note(stringResource(R.string.requests_suspended_note, name), error = true)
            }

            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.fillMaxWidth()) {
                OutlinedButton(onClick = onRefuse, enabled = card.canRefuse, modifier = Modifier.weight(1f).heightIn(min = 48.dp)) {
                    Text(stringResource(R.string.requests_refuse))
                }
                Button(onClick = onAccept, enabled = card.canAccept, modifier = Modifier.weight(1f).heightIn(min = 48.dp)) {
                    Text(stringResource(R.string.requests_accept))
                }
            }
            if (request.from != null) {
                TextButton(
                    onClick = onBlock,
                    enabled = card.canBlock,
                    colors = ButtonDefaults.textButtonColors(contentColor = MaterialTheme.colorScheme.error),
                    modifier = Modifier.align(Alignment.CenterHorizontally),
                ) { Text(stringResource(R.string.requests_block, name)) }
            }
        }
    }
}

/** The files, names and sizes, in the order of the offer. A program is marked. Names are content: on this screen and nowhere else. */
@Composable
private fun FileList(files: List<Pair<String, Long>>) {
    val context = LocalContext.current
    Surface(shape = MaterialTheme.shapes.small, color = MaterialTheme.colorScheme.surfaceContainerHigh, modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(horizontal = 12.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            files.forEach { (fileName, size) ->
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (RequestLogic.isProgram(fileName)) {
                        Icon(
                            Icons.Outlined.ErrorOutline,
                            contentDescription = stringResource(R.string.requests_program_tag),
                            tint = TomiTheme.colors.warning,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                    Text(
                        fileName,
                        style = MaterialTheme.typography.bodyMedium,
                        fontFamily = TomiFonts.mono,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                    Text(
                        formatFileSize(context, size),
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
    }
}

@Composable
private fun WarningCard(warning: RequestWarning) {
    val text = when (warning) {
        RequestWarning.UnknownSender -> stringResource(R.string.requests_warn_unknown_sender)
        RequestWarning.Executable -> stringResource(R.string.requests_warn_executable)
    }
    Surface(
        shape = MaterialTheme.shapes.small,
        color = MaterialTheme.colorScheme.surface,
        border = BorderStroke(1.dp, TomiTheme.colors.warning),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(Modifier.padding(12.dp), verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Icon(Icons.Outlined.ErrorOutline, contentDescription = null, tint = TomiTheme.colors.warning)
            Text(text, style = MaterialTheme.typography.bodyMedium)
        }
    }
}

@Composable
private fun Note(text: String, error: Boolean = false) {
    Text(
        text,
        style = MaterialTheme.typography.bodySmall,
        color = if (error) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
    )
}

@Composable
private fun AnsweredRequest(request: ContactRequest, onDismiss: () -> Unit) {
    val context = LocalContext.current
    val line = stringResource(RequestLogic.answeredLabel(RequestLogic.answeredLine(request)))
    OutlinedCard(modifier = Modifier.fillMaxWidth()) {
        Row(
            Modifier.heightIn(min = 64.dp).padding(start = 16.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Avatar(request.from?.petname.orEmpty().ifEmpty { "?" })
            Column(Modifier.weight(1f)) {
                Text(senderName(request), style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(
                    stringResource(R.string.contact_offer_state_detail, line, formatTimestamp(context, request.receivedAt, Instant.now())),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            TextButton(onClick = onDismiss) { Text(stringResource(R.string.contact_offer_dismiss)) }
        }
    }
}
