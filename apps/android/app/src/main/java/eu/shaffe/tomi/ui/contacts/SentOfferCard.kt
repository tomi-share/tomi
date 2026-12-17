package eu.shaffe.tomi.ui.contacts

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedCard
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.OfferState
import eu.shaffe.tomi.core.OutgoingOffer
import eu.shaffe.tomi.ui.common.formatFileSize
import eu.shaffe.tomi.ui.common.formatRemaining
import eu.shaffe.tomi.ui.common.formatTimestamp
import eu.shaffe.tomi.ui.common.rememberNow
import eu.shaffe.tomi.ui.feed.ArchiveAction
import eu.shaffe.tomi.ui.feed.SwipeToArchive
import eu.shaffe.tomi.ui.feed.SwipeVisual
import eu.shaffe.tomi.ui.theme.TomiFonts
import java.time.Instant

/**
 * One offer sent to a contact, on the "Sent" list of that contact's sheet and in the "Sent to contacts" section of the feed. Compact: what names it
 * ([OfferCards.heading]), where it is (never what the recipient did with it: refused, ended, removed and blocked all read "Not accepted") and, when
 * [showRecipient] (the feed: the sheet is already that contact's), who it went to. A tap opens its detail ([SentOfferDetail]).
 *
 * "Withdraw" is a button while the recipient has not answered (it asks first). A finished offer ([OutgoingOffer.dismissable]) is deleted from this
 * device by the swipe the feed uses to archive an item, with the icon and the words of "Delete from this device"; the long press and the
 * accessibility actions offer the same. Local only: the recipient's copy is never touched.
 *
 * [recipientName] is what this person calls the contact (null when the contact is not known any more). The names of the files and the message are
 * content: shown here, on this device, and nowhere else.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun SentOfferCard(
    offer: OutgoingOffer,
    recipientName: String?,
    showRecipient: Boolean,
    busy: Boolean,
    onWithdraw: (String) -> Unit,
    onDismiss: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val context = LocalContext.current
    var confirmingWithdraw by remember { mutableStateOf(false) }
    var detail by remember { mutableStateOf(false) }
    var menu by remember { mutableStateOf(false) }
    val action = OfferCards.action(offer)
    val deletable = action == OfferAction.Dismiss && !busy
    val deleteLabel = stringResource(R.string.action_delete_local)
    val detailsLabel = stringResource(R.string.action_details)
    val delete = { onDismiss(offer.offerId) }

    SwipeToArchive(
        // Only a finished offer can be deleted from this device: the others do not swipe.
        action = if (deletable) ArchiveAction.Archive else null,
        onAction = { delete() },
        endVisual = SwipeVisual(Icons.Outlined.DeleteOutline, deleteLabel),
        modifier = modifier,
    ) {
        Box {
            OutlinedCard(
                modifier = Modifier
                    .fillMaxWidth()
                    .semantics {
                        // TalkBack cannot swipe: the deletion is also an action of the card.
                        customActions = buildList {
                            if (deletable) add(CustomAccessibilityAction(deleteLabel) { delete(); true })
                        }
                    }
                    .combinedClickable(
                        onClickLabel = detailsLabel,
                        onClick = { detail = true },
                        onLongClick = { menu = true },
                    ),
            ) {
                Column(Modifier.padding(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Row(verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        val heading = OfferCards.heading(offer)
                        Text(
                            headingText(offer, heading),
                            style = MaterialTheme.typography.bodyLarge,
                            fontFamily = if (heading is OfferHeading.File) FontFamily.Monospace else null,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        if (showRecipient && recipientName != null) {
                            Text(
                                stringResource(R.string.sent_offer_to, recipientName),
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                    Text(
                        stateLine(offer, context),
                        style = MaterialTheme.typography.bodySmall,
                        color = if (offer.state == OfferState.Failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    if (action == OfferAction.Withdraw) {
                        OutlinedButton(enabled = !busy, onClick = { confirmingWithdraw = true }) {
                            Text(stringResource(R.string.contact_offer_withdraw))
                        }
                    }
                }
            }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                DropdownMenuItem(
                    text = { Text(detailsLabel) },
                    leadingIcon = { Icon(Icons.Outlined.Info, contentDescription = null) },
                    onClick = {
                        menu = false
                        detail = true
                    },
                )
                if (deletable) {
                    DropdownMenuItem(
                        text = { Text(deleteLabel) },
                        leadingIcon = { Icon(Icons.Outlined.DeleteOutline, contentDescription = null) },
                        onClick = {
                            menu = false
                            delete()
                        },
                    )
                }
            }
        }
    }
    if (confirmingWithdraw) {
        AlertDialog(
            onDismissRequest = { confirmingWithdraw = false },
            title = { Text(stringResource(R.string.contact_withdraw_title)) },
            text = { Text(stringResource(R.string.contact_withdraw_body, recipientName ?: stringResource(R.string.sent_offer_unknown_contact))) },
            confirmButton = {
                TextButton(onClick = {
                    confirmingWithdraw = false
                    onWithdraw(offer.offerId)
                }) { Text(stringResource(R.string.contact_offer_withdraw)) }
            },
            dismissButton = { TextButton(onClick = { confirmingWithdraw = false }) { Text(stringResource(R.string.action_cancel)) } },
        )
    }
    if (detail) SentOfferDetail(offer, recipientName, onClose = { detail = false })
}

/** The state of the offer and, after it, how long it still waits or when it ended. */
@Composable
private fun stateLine(offer: OutgoingOffer, context: android.content.Context): String {
    val label = stringResource(OfferCards.label(offer))
    val detail = when (OfferCards.detail(offer)) {
        OfferDetail.ExpiresIn -> {
            val now = rememberNow(offer.expiresAt)
            formatRemaining(offer.expiresAt, now)?.let { stringResource(R.string.expires_in, it) }
        }
        OfferDetail.ChangedAt -> formatTimestamp(context, offer.changedAt, Instant.now())
        OfferDetail.None -> null
    }
    return if (detail != null) stringResource(R.string.contact_offer_state_detail, label, detail) else label
}

/**
 * "For you" (the title), "name.pdf + 2 more files", "3 files · 4.2 MB" (names unknown here), "Hidden content · 1 file · 2 MB", or "Text" for a
 * message this device knows nothing of.
 */
@Composable
private fun headingText(offer: OutgoingOffer, heading: OfferHeading): String {
    val context = LocalContext.current
    return when (heading) {
        is OfferHeading.Title -> heading.text
        is OfferHeading.File -> if (heading.more > 0) {
            stringResource(R.string.contact_offer_title_more, heading.name, pluralStringResource(R.plurals.more_files, heading.more, heading.more))
        } else {
            heading.name
        }
        is OfferHeading.Count -> pluralStringResource(
            R.plurals.attachments_summary_files, heading.files, heading.files, formatFileSize(context, offer.totalBytes),
        )
        is OfferHeading.Hidden -> {
            val hidden = stringResource(R.string.hidden_content)
            if (heading.files == 0) {
                hidden
            } else {
                hidden + " · " + pluralStringResource(
                    R.plurals.attachments_summary_files, heading.files, heading.files, formatFileSize(context, offer.totalBytes),
                )
            }
        }
        OfferHeading.Message -> stringResource(R.string.kind_text)
    }
}

/**
 * The detail of a sent offer, in a bottom sheet: who it went to, where it is and when, then what was sent (the message rendered as on the request
 * card, the files with their sizes when this device knows them). An offer another device of the person sent is known only in part here, and the
 * sheet says so. Read only: "Withdraw" stays on the card.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SentOfferDetail(offer: OutgoingOffer, recipientName: String?, onClose: () -> Unit) {
    val context = LocalContext.current
    ModalBottomSheet(onDismissRequest = onClose, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(
            Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(start = 24.dp, end = 24.dp, bottom = 32.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                stringResource(R.string.sent_offer_detail_title, recipientName ?: stringResource(R.string.sent_offer_unknown_contact)),
                style = MaterialTheme.typography.titleLarge,
            )
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(
                    stateLine(offer, context),
                    style = MaterialTheme.typography.bodyMedium,
                    color = if (offer.state == OfferState.Failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface,
                )
                Text(
                    stringResource(R.string.contact_offer_state_detail, stringResource(R.string.status_sent), formatTimestamp(context, offer.createdAt, Instant.now())),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
            if (offer.hidden) Text(stringResource(R.string.hidden_content), style = MaterialTheme.typography.bodyMedium)
            OfferMessageView(offer.message)
            val files = OfferCards.files(offer)
            if (files.isNotEmpty()) {
                Surface(shape = MaterialTheme.shapes.small, color = MaterialTheme.colorScheme.surfaceContainerHigh, modifier = Modifier.fillMaxWidth()) {
                    Column(Modifier.padding(horizontal = 12.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        files.forEach { (name, size) ->
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                Text(
                                    name,
                                    style = MaterialTheme.typography.bodyMedium,
                                    fontFamily = TomiFonts.mono,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.weight(1f),
                                )
                                size?.let {
                                    Text(formatFileSize(context, it), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                }
                            }
                        }
                    }
                }
            }
            if (offer.fileCount > 0 && files.size < offer.fileCount) {
                Text(
                    pluralStringResource(R.plurals.attachments_summary_files, offer.fileCount, offer.fileCount, formatFileSize(context, offer.totalBytes)),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (OfferCards.knownInPart(offer)) {
                Text(
                    stringResource(R.string.sent_offer_other_device),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}
