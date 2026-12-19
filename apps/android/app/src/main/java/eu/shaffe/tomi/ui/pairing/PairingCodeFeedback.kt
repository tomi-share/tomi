package eu.shaffe.tomi.ui.pairing

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.material3.AssistChip
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.LinkReader
import eu.shaffe.tomi.core.PairingCodeCheck
import eu.shaffe.tomi.ui.theme.TomiFonts

/**
 * Under the field where a pairing code is typed: what the core says about it (one calm line, said politely to a screen reader) and the words
 * of the list that fit the letters being typed, one tap to take one ([PairingCodeHelp]). Help only: the field and the button keep their own
 * rules. [skipLinks]: a link in the text is read elsewhere (the contact exchange also takes contact links), so it is not judged here.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun PairingCodeFeedback(
    code: String,
    onCodeChange: (String) -> Unit,
    links: LinkReader,
    modifier: Modifier = Modifier,
    skipLinks: Boolean = false,
    enabled: Boolean = true,
) {
    val check = remember(code, skipLinks) { PairingCodeHelp.check(code, links, skipLinks) }
    val words = remember(code) { PairingCodeHelp.suggestions(code, links) }
    val message = PairingCodeHelp.message(check)
    if (message == null && words.isEmpty()) return
    Column(modifier, verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (message != null) {
            Text(
                stringResource(message),
                style = MaterialTheme.typography.bodyMedium,
                color = if (PairingCodeHelp.isGood(check)) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.error,
                modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            )
        }
        if (words.isNotEmpty()) {
            Text(
                stringResource(R.string.pair_suggestions_label),
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                for (word in words) {
                    AssistChip(
                        onClick = { onCodeChange(PairingCodeHelp.complete(code, word)) },
                        label = { Text(word, fontFamily = TomiFonts.mono) },
                        enabled = enabled,
                    )
                }
            }
        }
    }
}
