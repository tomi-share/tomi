package eu.shaffe.tomi.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertSame
import org.junit.Test
import uniffi.tomi_core.TomiException

/** What the core throws for a contacts call, as the UI understands it (ContactErrors.kt; the codes are `ContactError::code` of the core). */
class ContactErrorsTest {
    private fun failure(code: String) = ContactErrors.failureOf(TomiException.Crypto(code))

    private val expected = mapOf(
        "contacts_unavailable" to ContactFailure.Unavailable,
        "presented_name_required" to ContactFailure.PresentedNameRequired,
        "exchange_busy" to ContactFailure.ExchangeBusy,
        "pairing_expired" to ContactFailure.Expired,
        "pairing_taken" to ContactFailure.Taken,
        "pairing_cancelled" to ContactFailure.Cancelled,
        "pairing_failed" to ContactFailure.WrongCode,
        "pairing_unsupported" to ContactFailure.UpdateRequired,
        "self_link" to ContactFailure.SelfLink,
        "device_set_too_large" to ContactFailure.TooManyDevices,
        "too_many_recipient_devices" to ContactFailure.TooManyDevices,
        "contact_blocked" to ContactFailure.ContactBlocked,
        "full_code_required" to ContactFailure.FullCodeRequired,
        "not_accepted" to ContactFailure.NotAccepted,
        "contact_suspended" to ContactFailure.Suspended,
        "no_confirmed_recipient" to ContactFailure.NoConfirmedRecipient,
        "recipient_not_capable" to ContactFailure.RecipientNotCapable,
        "offer_too_large" to ContactFailure.TooLarge,
        "offer_limit" to ContactFailure.OfferLimit,
        "inbox_full" to ContactFailure.InboxFull,
        "secret_not_allowed" to ContactFailure.HiddenNotAllowed,
        "hidden_not_supported" to ContactFailure.HiddenNotSupported,
        "offer_files_only" to ContactFailure.FilesOnly,
        "offer_claimed" to ContactFailure.Claimed,
        "offer_closed" to ContactFailure.Closed,
        "offer_not_finished" to ContactFailure.NotFinished,
        "offer_expired" to ContactFailure.OfferExpired,
        "offer_not_found" to ContactFailure.OfferNotFound,
        "offer_file_invalid" to ContactFailure.FileInvalid,
        "contact_not_found" to ContactFailure.ContactNotFound,
        "upload_expired" to ContactFailure.SendInterrupted,
        "staging_lost" to ContactFailure.SendInterrupted,
    )

    @Test
    fun everyCodeOfTheCoreHasItsFailure() {
        expected.forEach { (code, reason) -> assertEquals(code, reason, failure(code)) }
    }

    @Test
    fun aCodeTheAppDoesNotKnowIsUnexpected() {
        // The refusals of the core about a received offer (a hostile sender's) are never a message of their own, nor an unknown future code.
        listOf("offer_malformed", "offer_signature_invalid", "relay_not_configured", "something_new", "").forEach {
            assertEquals(it, ContactFailure.Unexpected, failure(it))
        }
    }

    @Test
    fun notAcceptedIsTheSingleAnswerForARefusalAndForAnOfferThatEnded() {
        // One code of the core, one failure of the app, and no other code leads to it: the sender never learns which it was.
        assertEquals(ContactFailure.NotAccepted, failure("not_accepted"))
        assertEquals(listOf("not_accepted"), expected.filterValues { it == ContactFailure.NotAccepted }.keys.toList())
        assertEquals(1, ContactFailure.entries.count { it.name.contains("NotAccepted") })
    }

    @Test
    fun theNetworkAndTheTemporaryRefusalsOfTheRelayAreNetwork() {
        assertEquals(ContactFailure.Network, ContactErrors.failureOf(TomiException.Network("down")))
        assertEquals(ContactFailure.Network, ContactErrors.failureOf(relayError(429, "rate_limited")))
        assertEquals(ContactFailure.Network, ContactErrors.failureOf(relayError(500, "internal")))
        assertEquals(ContactFailure.Network, ContactErrors.failureOf(relayError(503, "unavailable")))
    }

    @Test
    fun theRefusalsOfTheRelayThatHaveAMessage() {
        assertEquals(ContactFailure.ChannelLimit, ContactErrors.failureOf(relayError(409, "channel_limit")))
        assertEquals(ContactFailure.UpdateRequired, ContactErrors.failureOf(relayError(426, "update_required")))
        assertEquals(ContactFailure.UpdateRequired, ContactErrors.failureOf(relayError(400, "format_unsupported")))
        assertEquals(ContactFailure.Unexpected, ContactErrors.failureOf(relayError(403, "forbidden")))
        // The codes of the pairing that mean nothing for a contact are not mapped to a message of the pairing.
        assertEquals(ContactFailure.Unexpected, ContactErrors.failureOf(relayError(409, "too_many_devices")))
    }

    @Test
    fun aBlockedDeviceIsBlockedUnlessTheRelayWantsAnUpdate() {
        assertEquals(ContactFailure.DeviceBlocked, ContactErrors.failureOf(TomiException.Blocked("Revoked")))
        assertEquals(ContactFailure.DeviceBlocked, ContactErrors.failureOf(TomiException.Blocked("NotFound")))
        assertEquals(ContactFailure.UpdateRequired, ContactErrors.failureOf(TomiException.Blocked("UpdateRequired { .. }")))
    }

    @Test
    fun anInvalidInputIsWhatTheCallSaysItIs() {
        val e = TomiException.InvalidInput("no")
        assertEquals(ContactFailure.Unexpected, ContactErrors.failureOf(e))
        assertEquals(ContactFailure.InvalidCode, ContactErrors.failureOf(e, invalidInput = ContactFailure.InvalidCode))
    }

    @Test
    fun storageAndInternalFailuresAreUnexpected() {
        assertEquals(ContactFailure.Unexpected, ContactErrors.failureOf(TomiException.Storage("disk")))
        assertEquals(ContactFailure.Unexpected, ContactErrors.failureOf(TomiException.Internal("panic")))
    }

    @Test
    fun theExceptionKeepsTheCoresExceptionAsItsCauseAndNeverItsCode() {
        val cause = TomiException.Crypto("contact_not_found")
        val e = ContactErrors.exception(cause)
        assertSame(cause, e.cause)
        assertEquals(ContactFailure.ContactNotFound, e.reason)
        assertEquals("contacts failed: ContactNotFound", e.message)
        assertFalse(e.message!!.contains("contact_not_found"))
        assertFalse(e.toString().contains("contact_not_found"))
    }
}
