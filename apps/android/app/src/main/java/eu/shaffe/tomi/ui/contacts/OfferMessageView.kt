package eu.shaffe.tomi.ui.contacts

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import eu.shaffe.tomi.core.OfferMessage
import eu.shaffe.tomi.ui.render.RichMarkdownView
import eu.shaffe.tomi.ui.render.linkedText

/**
 * The message of an offer to or from a contact: its title, its link, then its text, rendered as the feed renders a text: Markdown when the
 * sender said it is ([OfferMessage.markdown]), plain text otherwise, keeping its line breaks and with the links written in it openable. Never
 * HTML: an offer carries none. Nothing when the message is empty. Shown on the request card (before consenting) and in the detail of a sent
 * offer, on this device only: the message is content and is never printed.
 */
@Composable
fun OfferMessageView(message: OfferMessage, modifier: Modifier = Modifier) {
    if (message.isEmpty) return
    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        message.title?.takeIf { it.isNotBlank() }?.let { title ->
            Text(title, style = MaterialTheme.typography.titleSmall)
        }
        message.url?.takeIf { it.isNotBlank() }?.let { url ->
            // An http(s) link, checked by the core; it opens in the browser like a link of a rendered text.
            Text(linkedText(url), style = MaterialTheme.typography.bodyMedium, maxLines = 3)
        }
        message.text?.takeIf { it.isNotEmpty() }?.let { text ->
            if (message.markdown) {
                RichMarkdownView(markdown = text, fallbackPlain = text, selectable = true, modifier = Modifier.fillMaxWidth())
            } else {
                SelectionContainer { Text(linkedText(text), style = MaterialTheme.typography.bodyMedium) }
            }
        }
    }
}
