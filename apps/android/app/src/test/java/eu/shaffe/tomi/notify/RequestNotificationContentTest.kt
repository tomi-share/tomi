package eu.shaffe.tomi.notify

import eu.shaffe.tomi.R
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/**
 * What the "New request" notification may say and offer: two fixed strings, the same on the lock screen, no button, and a tap that only opens
 * the Requests screen. No Android type is needed: the content is a resource id and the builder is read as source (the unit tests of Gradle run
 * from the module directory).
 */
class RequestNotificationContentTest {
    private val main = File("src/main")

    private fun source(path: String): String {
        val file = File(main, path)
        assertTrue("$path must be readable (the test runs from app/)", file.isFile)
        return file.readText().replace("\r\n", "\n")
    }

    /** The text of `<string name="...">` in every language shipped, by folder name. */
    private fun everyLanguage(name: String): Map<String, String> {
        val res = File(main, "res")
        assertTrue("res must be readable", res.isDirectory)
        val folders = res.listFiles { f -> f.isDirectory && (f.name == "values" || f.name.startsWith("values-")) }.orEmpty()
        assertTrue("the 15 languages are there", folders.size >= 15)
        return folders.mapNotNull { folder ->
            val xml = File(folder, "strings.xml").takeIf { it.isFile }?.readText()?.replace("\r\n", "\n") ?: return@mapNotNull null
            Regex("""<string name="$name">([^<]*)</string>""").find(xml)?.let { folder.name to it.groupValues[1] }
        }.toMap()
    }

    // --- The fixed content -------------------------------------------------------------------------------------------------

    @Test
    fun theTitleAndTheTextAreTheFixedResources() {
        assertEquals(R.string.notif_request_title, RequestNotificationContent.TITLE)
        assertEquals(R.string.notif_request_text, RequestNotificationContent.TEXT)
    }

    @Test
    fun theLockScreenShowsTheSameTwoLines() {
        assertEquals(RequestNotificationContent.TITLE, RequestNotificationContent.PUBLIC_TITLE)
        assertEquals(RequestNotificationContent.TEXT, RequestNotificationContent.PUBLIC_TEXT)
    }

    @Test
    fun theNotificationHasNoButtonNotEvenRefuse() {
        assertEquals(0, RequestNotificationContent.ACTION_BUTTONS)
        val builder = source("java/eu/shaffe/tomi/notify/RequestNotifications.kt")
        assertFalse("no addAction", builder.contains("addAction"))
        assertFalse("no Action.Builder", builder.contains("Action.Builder"))
        assertFalse("no remote input", builder.contains("RemoteInput"))
    }

    @Test
    fun theNotificationIsBuiltFromTheFixedContentAndNothingElse() {
        val builder = source("java/eu/shaffe/tomi/notify/RequestNotifications.kt")
        // Every text goes through RequestNotificationContent: no other string resource, no literal, no argument of a request.
        assertFalse("no other string resource", Regex("""R\.string\.""").containsMatchIn(builder))
        assertFalse("no getString with an argument", Regex("""getString\([^)]*,""").containsMatchIn(builder))
        assertFalse("no request in the builder", builder.contains("ContactRequest") || builder.contains("RequestPreview"))
        assertFalse("no style that carries a body", builder.contains("BigTextStyle") || builder.contains("InboxStyle"))
        // The text is posted under one fixed id: it replaces itself instead of stacking, and never says how many.
        assertTrue(builder.contains("RequestNotificationContent.NOTIFICATION_ID"))
    }

    @Test
    fun theTapOpensTheMainActivityWithAnExplicitIntentAndTheInternalAction() {
        assertEquals("eu.shaffe.tomi.action.OPEN_REQUESTS", RequestNotificationContent.ACTION_OPEN_REQUESTS)
        val builder = source("java/eu/shaffe/tomi/notify/RequestNotifications.kt")
        assertTrue("explicit intent", builder.contains("Intent(context, MainActivity::class.java)"))
        assertTrue(builder.contains("setAction(RequestNotificationContent.ACTION_OPEN_REQUESTS)"))
        assertTrue("immutable", builder.contains("FLAG_IMMUTABLE"))
        // No data: nothing of a request travels in the intent.
        assertFalse(builder.contains("setData") || builder.contains("putExtra"))
    }

    @Test
    fun theIdIsNotTheOneOfTheItemSummaryNorOfAnItem() {
        assertNotEquals(IncomingNotifications.SUMMARY_ID, RequestNotificationContent.NOTIFICATION_ID)
    }

    // --- The words, in every language ---------------------------------------------------------------------------------------

    @Test
    fun noLanguageNamesAnythingInTheTitleTheTextOrTheChannel() {
        for (key in listOf("notif_request_title", "notif_request_text", "channel_requests", "channel_requests_desc")) {
            val texts = everyLanguage(key)
            assertEquals("$key is translated in all 15 languages", 15, texts.size)
            texts.forEach { (folder, text) ->
                assertTrue("$key in $folder is not empty", text.isNotBlank())
                // No argument (a name, a file, a size, a count) and no digit: the notification is generic.
                assertFalse("$key in $folder has a placeholder", text.contains('%'))
                assertFalse("$key in $folder has a digit", text.any { it.isDigit() })
            }
        }
    }

    // --- The channel -------------------------------------------------------------------------------------------------------

    @Test
    fun theChannelIsDefaultImportancePrivateOnTheLockScreenAndHasNoBadge() {
        assertEquals("contact_requests", NotificationChannels.REQUESTS)
        val channels = source("java/eu/shaffe/tomi/notify/NotificationChannels.kt")
        val block = channels.substringAfter("NotificationChannel(REQUESTS").substringBefore("channel(context, SECRETS")
        assertTrue(block.contains("IMPORTANCE_DEFAULT"))
        assertTrue(block.contains("lockscreenVisibility = NotificationCompat.VISIBILITY_PRIVATE"))
        assertTrue(block.contains("setShowBadge(false)"))
        assertTrue(block.contains("R.string.channel_requests_desc"))
    }

    @Test
    fun theChannelIsNotOneOfTheOthers() {
        val ids = listOf(
            NotificationChannels.LINKS, NotificationChannels.TEXT, NotificationChannels.FILES, NotificationChannels.SECRETS,
            NotificationChannels.DEVICES, NotificationChannels.REQUESTS,
        )
        assertEquals(ids.size, ids.toSet().size)
    }
}
