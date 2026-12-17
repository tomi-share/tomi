package eu.shaffe.tomi.ui.contacts

import androidx.annotation.StringRes
import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.ContactException
import eu.shaffe.tomi.core.ContactFailure

/**
 * What the person is told when a contacts call does not go through: one message per [ContactFailure], none of which names a contact, a file
 * or a code (the screens show them in a snackbar or a dialog).
 *
 * The sender never learns why an offer did not arrive: a refusal, an offer that reached its end, a removed or a blocked contact all read
 * "Not accepted" ([ContactFailure.NotAccepted], [ContactFailure.OfferExpired]), the same text as the state of a sent offer
 * ([R.string.contacts_not_accepted]). Do not add a message that tells them apart.
 */
object ContactMessages {
    @StringRes
    fun of(failure: ContactFailure): Int = when (failure) {
        ContactFailure.Unavailable -> R.string.contacts_error_unavailable
        ContactFailure.PresentedNameRequired -> R.string.contacts_error_name_required
        ContactFailure.ExchangeBusy, ContactFailure.ChannelLimit -> R.string.contacts_error_exchange_busy
        ContactFailure.Expired -> R.string.contacts_error_expired
        ContactFailure.Taken -> R.string.contacts_error_taken
        ContactFailure.Cancelled -> R.string.contacts_error_cancelled
        ContactFailure.WrongCode -> R.string.contacts_error_wrong_code
        ContactFailure.UpdateRequired -> R.string.contacts_error_update_required
        ContactFailure.SelfLink -> R.string.contacts_error_self_link
        ContactFailure.TooManyDevices -> R.string.contacts_error_too_many_devices
        ContactFailure.ContactBlocked -> R.string.contacts_error_blocked
        ContactFailure.FullCodeRequired -> R.string.contacts_error_full_code
        ContactFailure.NotAccepted, ContactFailure.OfferExpired -> R.string.contacts_not_accepted
        ContactFailure.Suspended -> R.string.contacts_error_suspended
        // Devices are no longer confirmed by the person: a contact with no device that can receive yet is simply not ready.
        ContactFailure.NoConfirmedRecipient, ContactFailure.RecipientNotCapable -> R.string.contacts_error_not_capable
        ContactFailure.TooLarge -> R.string.contacts_error_too_large
        ContactFailure.OfferLimit -> R.string.contacts_error_offer_limit
        ContactFailure.InboxFull -> R.string.contacts_error_inbox_full
        ContactFailure.HiddenNotAllowed -> R.string.contacts_error_hidden
        ContactFailure.HiddenNotSupported -> R.string.contacts_error_hidden_not_supported
        ContactFailure.FilesOnly -> R.string.contacts_error_files_only
        ContactFailure.Claimed -> R.string.contacts_error_claimed
        ContactFailure.Closed, ContactFailure.OfferNotFound -> R.string.contacts_error_offer_over
        ContactFailure.NotFinished -> R.string.contacts_error_not_finished
        ContactFailure.FileInvalid -> R.string.contacts_error_file_invalid
        ContactFailure.ContactNotFound -> R.string.contacts_error_not_found
        ContactFailure.SendInterrupted -> R.string.contacts_error_interrupted
        ContactFailure.Network -> R.string.snackbar_action_failed
        ContactFailure.DeviceBlocked -> R.string.contacts_error_device_blocked
        ContactFailure.InvalidCode -> R.string.contacts_error_invalid_code
        ContactFailure.Unexpected -> R.string.contacts_error_unexpected
    }

    /** The message of any failure of a contacts call: a [ContactException] says why, anything else is [ContactFailure.Unexpected]. */
    @StringRes
    fun of(failure: Throwable): Int = if (failure is ContactException) of(failure.reason) else of(ContactFailure.Unexpected)
}
