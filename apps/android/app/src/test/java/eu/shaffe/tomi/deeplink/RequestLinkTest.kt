package eu.shaffe.tomi.deeplink

import eu.shaffe.tomi.core.TestLinkReader
import eu.shaffe.tomi.notify.RequestNotificationContent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Test

/**
 * The tap on the "New request" notification opens the Requests screen, and only that notification can say so: the command is the action of
 * an intent the app made itself, not a word of the `tomi-share://` language (any web page can write a link, `DeepLinkParser`).
 */
class RequestLinkTest {
    private fun parse(raw: String?) = DeepLinkParser.parse(raw, TestLinkReader)

    @Test
    fun theActionOfTheNotificationOpensTheRequests() {
        assertEquals(DeepLink.Requests, InternalLinks.fromAction(RequestNotificationContent.ACTION_OPEN_REQUESTS))
    }

    @Test
    fun anyOtherActionIsNothing() {
        assertNull(InternalLinks.fromAction(null))
        assertNull(InternalLinks.fromAction(""))
        assertNull(InternalLinks.fromAction("android.intent.action.VIEW"))
        assertNull(InternalLinks.fromAction("android.intent.action.MAIN"))
        assertNull(InternalLinks.fromAction(RequestNotificationContent.ACTION_OPEN_REQUESTS.uppercase()))
        assertNull(InternalLinks.fromAction(RequestNotificationContent.ACTION_OPEN_REQUESTS + "x"))
    }

    @Test
    fun noLinkEverParsesToTheRequestsCommand() {
        val attempts = listOf(
            "tomi-share://requests",
            "tomi-share://request",
            "tomi-share://open/requests",
            "tomi-share://open?screen=requests",
            "tomi-share://item/requests",
            "tomi-share://" + RequestNotificationContent.ACTION_OPEN_REQUESTS,
            "tomi-share://send?text=" + RequestNotificationContent.ACTION_OPEN_REQUESTS,
            RequestNotificationContent.ACTION_OPEN_REQUESTS,
            "https://relay.example.org/requests",
            "https://relay.example.org/l/requests",
            "eu.shaffe.tomi://requests",
        )
        for (raw in attempts) assertNotEquals(raw, DeepLink.Requests, parse(raw))
    }

    @Test
    fun theUrlSchemeStillOnlyKnowsItsOwnWords() {
        assertEquals(DeepLink.Open, parse("tomi-share://open"))
        assertNull(parse("tomi-share://requests"))
    }
}
