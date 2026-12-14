package eu.shaffe.tomi.ui

import org.junit.Assert.assertEquals
import org.junit.Test

class ScreenTransitionsTest {
    @Test
    fun `a screen opened from the feed is one level deeper, both ways`() {
        for (route in listOf(Routes.CONTACTS, Routes.ITEM, Routes.DEVICES, Routes.REQUESTS, Routes.CODE)) {
            assertEquals(route, ScreenMotion.Level, motionBetween(Routes.FEED, route))
            assertEquals(route, ScreenMotion.Level, motionBetween(route, Routes.FEED))
        }
        assertEquals(ScreenMotion.Level, motionBetween(Routes.CONTACTS, Routes.CONTACT))
    }

    @Test
    fun `the send screen moves like any other screen, from the feed or from a contact`() {
        assertEquals(ScreenMotion.Level, motionBetween(Routes.FEED, Routes.SEND))
        assertEquals(ScreenMotion.Level, motionBetween(Routes.SEND, Routes.FEED))
        assertEquals(ScreenMotion.Level, motionBetween(Routes.CONTACT, Routes.SEND))
        assertEquals(ScreenMotion.Level, motionBetween(Routes.SEND, Routes.CONTACT))
    }

    @Test
    fun `the image viewer only fades, also towards the detail of its item`() {
        assertEquals(ScreenMotion.Fade, motionBetween(Routes.FEED, Routes.VIEWER))
        assertEquals(ScreenMotion.Fade, motionBetween(Routes.VIEWER, Routes.FEED))
        assertEquals(ScreenMotion.Fade, motionBetween(Routes.VIEWER, Routes.ITEM))
    }

    @Test
    fun `an unknown route falls back to the level motion`() {
        assertEquals(ScreenMotion.Level, motionBetween(null, Routes.FEED))
    }
}
