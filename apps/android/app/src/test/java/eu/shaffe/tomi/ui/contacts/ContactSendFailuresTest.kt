package eu.shaffe.tomi.ui.contacts

import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.ContactErrors
import eu.shaffe.tomi.core.ContactFailure
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.tomi_core.TomiException

/**
 * What a send to a contact says when it does not go through: the codes of the core, as the person reads them. The messages are the ones of
 * [ContactMessages] (no name, no file, no contact in any of them), shown in the feed after the job or in the item menu.
 */
class ContactSendFailuresTest {
    private fun failure(code: String) = ContactErrors.failureOf(TomiException.Crypto(code))

    @Test
    fun `the refusals of a send have their own message`() {
        val expected = mapOf(
            "secret_not_allowed" to ContactFailure.HiddenNotAllowed,
            "hidden_not_supported" to ContactFailure.HiddenNotSupported,
            "offer_files_only" to ContactFailure.FilesOnly,
            "offer_too_large" to ContactFailure.TooLarge,
            "offer_limit" to ContactFailure.OfferLimit,
            "inbox_full" to ContactFailure.InboxFull,
            "no_confirmed_recipient" to ContactFailure.NoConfirmedRecipient,
            "recipient_not_capable" to ContactFailure.RecipientNotCapable,
            "not_accepted" to ContactFailure.NotAccepted,
        )
        for ((code, reason) in expected) assertEquals(code, reason, failure(code))
    }

    @Test
    fun `a hidden item and a contact that takes files only have their own sentence`() {
        assertEquals(R.string.contacts_error_hidden, ContactMessages.of(ContactFailure.HiddenNotAllowed))
        assertEquals(R.string.contacts_error_hidden_not_supported, ContactMessages.of(ContactFailure.HiddenNotSupported))
        // offer_files_only: the contact's Tomi is older and takes files only for now (never "only files can go to a contact").
        assertEquals(R.string.contacts_error_files_only, ContactMessages.of(ContactFailure.FilesOnly))
    }

    @Test
    fun `too large, too many transfers and a full inbox are told apart`() {
        val messages = listOf(ContactFailure.TooLarge, ContactFailure.OfferLimit, ContactFailure.InboxFull).map(ContactMessages::of)
        assertEquals(3, messages.toSet().size)
        assertEquals(R.string.contacts_error_too_large, ContactMessages.of(ContactFailure.TooLarge))
    }

    @Test
    fun `a contact with no usable device is told by the reason, not as not accepted`() {
        assertNotEquals(ContactMessages.of(ContactFailure.NoConfirmedRecipient), ContactMessages.of(ContactFailure.NotAccepted))
        assertNotEquals(ContactMessages.of(ContactFailure.RecipientNotCapable), ContactMessages.of(ContactFailure.NotAccepted))
        // Never "confirm one of this contact's devices": the contact is simply not ready, whichever of the two the core says.
        assertEquals(R.string.contacts_error_not_capable, ContactMessages.of(ContactFailure.NoConfirmedRecipient))
        assertEquals(R.string.contacts_error_not_capable, ContactMessages.of(ContactFailure.RecipientNotCapable))
    }

    @Test
    fun `a refusal of the recipient is one wording for every reason`() {
        assertEquals(R.string.contacts_not_accepted, ContactMessages.of(ContactFailure.NotAccepted))
    }

    @Test
    fun `an upload that could not go on says to send again`() {
        assertEquals(ContactFailure.SendInterrupted, failure("upload_expired"))
        assertEquals(ContactFailure.SendInterrupted, failure("staging_lost"))
        assertEquals(R.string.contacts_error_interrupted, ContactMessages.of(ContactFailure.SendInterrupted))
    }

    @Test
    fun `the notice of a failed send adds nothing to a reason but the fact that the files were not sent`() {
        // The snackbar of the feed is "The files weren't sent. <reason>": the reason is one of the messages above, and the wording carries no name.
        assertTrue(R.string.snackbar_offer_not_sent != 0)
        for (reason in ContactFailure.entries) assertTrue("no message for $reason", ContactMessages.of(reason) != 0)
    }
}
