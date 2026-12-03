package eu.shaffe.tomi.ui.contacts

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedCard
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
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
import java.time.Instant

/**
 * One offer sent to a contact, on the "Sent" list of that contact's sheet and in the "Sent to contacts" section of the feed. It says where the
 * offer is (never what the recipient did with the files: refused, ended, removed and blocked all read "Not accepted"), and offers "Withdraw" while
 * the recipient has not answered and "Clear" once it is over ([OfferCards.action], from what the core says). Both ask first.
 *
 * [recipientName] is what this person calls the contact (null when the contact is not known any more); it is shown as "to <name>" only when
 * [showRecipient] (the feed: the sheet is already that contact's). The names of the files are content: shown here, on this device, and nowhere else.
 */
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
    var confirming by remember { mutableStateOf<OfferAction?>(null) }
    OutlinedCard(modifier = modifier.fillMaxWidth()) {
        Column(Modifier.padding(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    offerTitle(offer),
                    style = MaterialTheme.typography.bodyLarge,
                    fontFamily = FontFamily.Monospace,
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
            val label = stringResource(OfferCards.label(offer))
            val detail = when (OfferCards.detail(offer)) {
                OfferDetail.ExpiresIn -> {
                    val now = rememberNow(offer.expiresAt)
                    formatRemaining(offer.expiresAt, now)?.let { stringResource(R.string.expires_in, it) }
                }
                OfferDetail.ChangedAt -> formatTimestamp(context, offer.changedAt, Instant.now())
                OfferDetail.None -> null
            }
            Text(
                if (detail != null) stringResource(R.string.contact_offer_state_detail, label, detail) else label,
                style = MaterialTheme.typography.bodySmall,
                color = if (offer.state == OfferState.Failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
            )
            when (val action = OfferCards.action(offer)) {
                OfferAction.Withdraw -> OutlinedButton(enabled = !busy, onClick = { confirming = action }) {
                    Text(stringResource(R.string.contact_offer_withdraw))
                }
                OfferAction.Dismiss -> TextButton(enabled = !busy, onClick = { confirming = action }) {
                    Text(stringResource(R.string.contact_offer_dismiss))
                }
                OfferAction.None -> Unit
            }
        }
    }
    when (confirming) {
        OfferAction.Withdraw -> AlertDialog(
            onDismissRequest = { confirming = null },
            title = { Text(stringResource(R.string.contact_withdraw_title)) },
            text = { Text(stringResource(R.string.contact_withdraw_body, recipientName ?: stringResource(R.string.sent_offer_unknown_contact))) },
            confirmButton = {
                TextButton(onClick = {
                    confirming = null
                    onWithdraw(offer.offerId)
                }) { Text(stringResource(R.string.contact_offer_withdraw)) }
            },
            dismissButton = { TextButton(onClick = { confirming = null }) { Text(stringResource(R.string.action_cancel)) } },
        )
        // Local only: the card goes from this device. What the other person accepted is theirs, and nothing is sent to them.
        OfferAction.Dismiss -> AlertDialog(
            onDismissRequest = { confirming = null },
            title = { Text(stringResource(R.string.sent_offer_clear_title)) },
            text = { Text(stringResource(R.string.sent_offer_clear_body)) },
            confirmButton = {
                TextButton(onClick = {
                    confirming = null
                    onDismiss(offer.offerId)
                }) { Text(stringResource(R.string.contact_offer_dismiss)) }
            },
            dismissButton = { TextButton(onClick = { confirming = null }) { Text(stringResource(R.string.action_cancel)) } },
        )
        else -> Unit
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
