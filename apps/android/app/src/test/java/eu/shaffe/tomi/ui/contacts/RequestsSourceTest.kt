package eu.shaffe.tomi.ui.contacts

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/**
 * What the Requests screen must never contain, checked as text (like the code screen of the exchange): a preview of a file nobody agreed to
 * receive, an "accept all", a way to keep or send a name somewhere else. The unit tests of Gradle run from the module directory.
 */
class RequestsSourceTest {
    private val root = File("src/main/java/eu/shaffe/tomi/ui/contacts")

    private fun source(name: String): String {
        assertTrue("the test must run from the module directory (app/)", root.isDirectory)
        // Normalised: a checkout with CRLF line endings must read the same text.
        return File(root, name).readText().replace("\r\n", "\n")
    }

    private val files = listOf("RequestsScreen.kt", "RequestsViewModel.kt", "RequestLogic.kt")

    @Test
    fun noPreviewNoThumbnailNoDecodingOfAnUntrustedFile() {
        // Nothing was downloaded, and an untrusted image is not decoded for somebody who has not agreed (docs/contacts-direct-sharing.md 5).
        val forbidden = listOf(
            "BitmapFactory", "ImageBitmap", "AsyncImage", "painterResource(", "attachmentUri", "ImageDecoder", "MarkdownBlocks", "HtmlSanitizer",
            "WebView", "ContentResolver", "RenderModes", "ImageViewer",
        )
        for (name in files) for (word in forbidden) assertFalse("$name mentions $word", source(name).contains(word))
    }

    @Test
    fun thereIsNoAcceptAll() {
        // Acceptance is per transfer, by rule: one call per request, none that takes the list.
        val viewModel = source("RequestsViewModel.kt")
        assertFalse(Regex("""fun accept\w*\(\s*\w+\s*:\s*(List|Set|Collection)""").containsMatchIn(viewModel))
        assertFalse(viewModel.contains("acceptAll") || viewModel.contains("AcceptAll"))
        assertFalse(viewModel.contains("forEach") && viewModel.contains("core.accept"))
        val screen = source("RequestsScreen.kt")
        assertFalse(screen.contains("accept_all") || screen.contains("acceptAll"))
    }

    @Test
    fun noAutoAccept() {
        // The only call that imports something is the one of the button, from a function that takes one id.
        val viewModel = source("RequestsViewModel.kt")
        assertTrue(Regex("""core\.accept\(""").findAll(viewModel).count() == 1)
        assertTrue(viewModel.contains("fun accept(offerId: String)"))
        assertFalse("no init block that answers anything", Regex("""init\s*\{""").containsMatchIn(viewModel))
    }

    @Test
    fun aNameIsNeverKeptSentOrPrinted() {
        val keeping = Regex("""rememberSaveable\s*[({]|\bLog\.[a-z]\(|\.printStackTrace\(|\bprintln\(|Timber""")
        val leaving = listOf("Clipboard", "ClipData", "ShareCompat", "ACTION_SEND", "createChooser", "SavedStateHandle", "startActivity")
        for (name in files) {
            assertFalse("$name keeps or prints", keeping.containsMatchIn(source(name)))
            for (word in leaving) assertFalse("$name mentions $word", source(name).contains(word))
        }
    }

    @Test
    fun theWarningsHaveNoDismissAndNoSkip() {
        val screen = source("RequestsScreen.kt")
        val warningCard = screen.substringAfter("private fun WarningCard").substringBefore("@Composable\nprivate fun Note")
        assertTrue(warningCard.isNotBlank())
        for (word in listOf("onDismiss", "clickable", "IconButton", "TextButton", "Button(")) {
            assertFalse("a warning offers $word", warningCard.contains(word))
        }
    }
}
