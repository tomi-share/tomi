package eu.shaffe.tomi.core

import uniffi.tomi_core.TomiException

/**
 * What the Rust core throws for a contacts call, as the UI understands it (crates/core/src/ffi/contacts.rs, "Errors"). No error variant is
 * new: every contacts failure is a `Crypto { code }` with the stable string of the core's `ContactError`; the failures of the network, the
 * storage and the relay keep their variants. The exchange keeps the codes of the pairing (`pairing_expired`...), which are the same here.
 *
 * The messages of the exceptions built here never carry a name, a path or a code: the original exception is kept as the cause.
 */
internal object ContactErrors {
    private val byCode: Map<String, ContactFailure> = mapOf(
        "contacts_unavailable" to ContactFailure.Unavailable,
        "presented_name_required" to ContactFailure.PresentedNameRequired,
        "exchange_busy" to ContactFailure.ExchangeBusy,
        "pairing_expired" to ContactFailure.Expired,
        "pairing_taken" to ContactFailure.Taken,
        "pairing_cancelled" to ContactFailure.Cancelled,
        // Deliberately the same as a wrong code (spec 11.1).
        "pairing_failed" to ContactFailure.WrongCode,
        "pairing_unsupported" to ContactFailure.UpdateRequired,
        "self_link" to ContactFailure.SelfLink,
        "device_set_too_large" to ContactFailure.TooManyDevices,
        "too_many_recipient_devices" to ContactFailure.TooManyDevices,
        "contact_blocked" to ContactFailure.ContactBlocked,
        "full_code_required" to ContactFailure.FullCodeRequired,
        // One answer for a removed, blocked or unknown contact, a refusal and an offer that ended: the sender never learns which.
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

    /**
     * [invalidInput] is what an `InvalidInput` means for the call: an unreadable code for [RealContacts.join], an unexpected state
     * ("not the moment", an unknown item, a keep time out of range...) anywhere else.
     */
    fun failureOf(e: TomiException, invalidInput: ContactFailure = ContactFailure.Unexpected): ContactFailure = when (e) {
        is TomiException.Crypto -> byCode[e.code] ?: ContactFailure.Unexpected
        is TomiException.Network -> ContactFailure.Network
        is TomiException.Relay -> relayFailure(e.status.toInt(), e.code)
        // The reason is the Debug form of the core's `Blocked` ("UpdateRequired { .. }", "Revoked", "NotFound"...).
        is TomiException.Blocked -> if (e.reason.startsWith("UpdateRequired")) ContactFailure.UpdateRequired else ContactFailure.DeviceBlocked
        is TomiException.InvalidInput -> invalidInput
        is TomiException.Storage, is TomiException.Internal -> ContactFailure.Unexpected
    }

    private fun relayFailure(status: Int, code: String): ContactFailure = when {
        status == STATUS_RATE_LIMITED || status >= STATUS_SERVER_ERROR -> ContactFailure.Network
        code == "channel_limit" -> ContactFailure.ChannelLimit
        code == "update_required" || code == "format_unsupported" -> ContactFailure.UpdateRequired
        else -> ContactFailure.Unexpected
    }

    fun exception(e: TomiException, invalidInput: ContactFailure = ContactFailure.Unexpected): ContactException =
        ContactException(failureOf(e, invalidInput), e)

    private const val STATUS_RATE_LIMITED = 429
    private const val STATUS_SERVER_ERROR = 500
}
