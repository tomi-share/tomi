package eu.shaffe.tomi.ui.contacts

import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.ContactException
import eu.shaffe.tomi.core.ContactFailure
import eu.shaffe.tomi.core.OfferState
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.IOException

/** Every failure of a contacts call has a message, and "not accepted" is one wording for everything the sender must not tell apart. */
class ContactMessagesTest {
    @Test
    fun `every failure has a message`() {
        for (failure in ContactFailure.entries) {
            assertTrue("no message for $failure", ContactMessages.of(failure) != 0)
        }
    }

    @Test
    fun `not accepted is one wording for a refusal and for an offer that ended`() {
        assertEquals(R.string.contacts_not_accepted, ContactMessages.of(ContactFailure.NotAccepted))
        assertEquals(R.string.contacts_not_accepted, ContactMessages.of(ContactFailure.OfferExpired))
        // The state of a sent offer says the very same thing.
        assertEquals(R.string.contacts_not_accepted, OfferCards.stateLabel(OfferState.NotAccepted))
    }

    @Test
    fun `no other failure reads like not accepted, and none tells removed, blocked or refused apart`() {
        val sameAsNotAccepted = ContactFailure.entries.filter { ContactMessages.of(it) == R.string.contacts_not_accepted }
        assertEquals(setOf(ContactFailure.NotAccepted, ContactFailure.OfferExpired), sameAsNotAccepted.toSet())
        // A removed or blocked contact reaches the sender as NotAccepted from the core: there is no other failure that stands for it.
        assertNotEquals(ContactMessages.of(ContactFailure.NotAccepted), ContactMessages.of(ContactFailure.ContactNotFound))
        assertNotEquals(ContactMessages.of(ContactFailure.NotAccepted), ContactMessages.of(ContactFailure.ContactBlocked))
        assertNotEquals(ContactMessages.of(ContactFailure.NotAccepted), ContactMessages.of(ContactFailure.Closed))
    }

    @Test
    fun `failures that mean the same thing to the person share a message, the others do not`() {
        assertEquals(ContactMessages.of(ContactFailure.ExchangeBusy), ContactMessages.of(ContactFailure.ChannelLimit))
        assertNotEquals(ContactMessages.of(ContactFailure.HiddenNotAllowed), ContactMessages.of(ContactFailure.FilesOnly))
        assertNotEquals(ContactMessages.of(ContactFailure.HiddenNotAllowed), ContactMessages.of(ContactFailure.HiddenNotSupported))
        assertEquals(ContactMessages.of(ContactFailure.Closed), ContactMessages.of(ContactFailure.OfferNotFound))
        assertNotEquals(ContactMessages.of(ContactFailure.Claimed), ContactMessages.of(ContactFailure.Closed))
        assertNotEquals(ContactMessages.of(ContactFailure.NotFinished), ContactMessages.of(ContactFailure.Closed))
        assertNotEquals(ContactMessages.of(ContactFailure.Suspended), ContactMessages.of(ContactFailure.NoConfirmedRecipient))
        // Devices are no longer confirmed by the person: no device that can receive yet is "not ready", as an older app is.
        assertEquals(ContactMessages.of(ContactFailure.NoConfirmedRecipient), ContactMessages.of(ContactFailure.RecipientNotCapable))
        assertNotEquals(ContactMessages.of(ContactFailure.WrongCode), ContactMessages.of(ContactFailure.InvalidCode))
    }

    @Test
    fun `a network failure says to check the connection, an unknown one is unexpected`() {
        assertEquals(R.string.snackbar_action_failed, ContactMessages.of(ContactFailure.Network))
        assertEquals(R.string.contacts_error_unexpected, ContactMessages.of(ContactFailure.Unexpected))
    }

    @Test
    fun `a contact exception says why, any other exception is unexpected`() {
        assertEquals(R.string.contacts_error_suspended, ContactMessages.of(ContactException(ContactFailure.Suspended)))
        assertEquals(R.string.contacts_error_unexpected, ContactMessages.of(IOException("boom")))
        assertEquals(R.string.contacts_error_unexpected, ContactMessages.of(IllegalStateException()))
    }
}
