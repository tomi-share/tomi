import Foundation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/ui/contacts/ContactMessages.kt.

/// What the person is told when a contacts call does not go through: the key of one message per `ContactFailure`, none of which names
/// a contact, a file or a code (the screens show them as feedback or in an alert).
///
/// The sender never learns why an offer did not arrive: a refusal, an offer that reached its end, a removed or a blocked contact all
/// read "Not accepted" (`ContactFailure.notAccepted`, `.offerExpired`), the same text as the state of a sent offer
/// (`contacts_not_accepted`). Do not add a message that tells them apart.
public enum ContactMessages {
    public static func key(of failure: ContactFailure) -> String {
        switch failure {
        case .unavailable: "contacts_error_unavailable"
        case .presentedNameRequired: "contacts_error_name_required"
        case .exchangeBusy, .channelLimit: "contacts_error_exchange_busy"
        case .expired: "contacts_error_expired"
        case .taken: "contacts_error_taken"
        case .cancelled: "contacts_error_cancelled"
        case .wrongCode: "contacts_error_wrong_code"
        case .updateRequired: "contacts_error_update_required"
        case .selfLink: "contacts_error_self_link"
        case .tooManyDevices: "contacts_error_too_many_devices"
        case .contactBlocked: "contacts_error_blocked"
        case .fullCodeRequired: "contacts_error_full_code"
        case .notAccepted, .offerExpired: "contacts_not_accepted"
        case .suspended: "contacts_error_suspended"
        case .noConfirmedRecipient, .recipientNotCapable: "contacts_error_not_capable"
        case .tooLarge: "contacts_error_too_large"
        case .offerLimit: "contacts_error_offer_limit"
        case .inboxFull: "contacts_error_inbox_full"
        case .hiddenNotAllowed: "contacts_error_hidden"
        case .hiddenNotSupported: "contacts_error_hidden_not_supported"
        case .filesOnly: "contacts_error_files_only"
        case .claimed: "contacts_error_claimed"
        case .closed, .offerNotFound: "contacts_error_offer_over"
        case .notFinished: "contacts_error_not_finished"
        case .fileInvalid: "contacts_error_file_invalid"
        case .contactNotFound: "contacts_error_not_found"
        case .sendInterrupted: "contacts_error_interrupted"
        case .network: "snackbar_action_failed"
        case .deviceBlocked: "contacts_error_device_blocked"
        case .invalidCode: "contacts_error_invalid_code"
        case .unexpected: "contacts_error_unexpected"
        }
    }

    /// The message of any failure of a contacts call: a `ContactFailure` says why, anything else is `ContactFailure.unexpected`.
    public static func key(of error: Error) -> String {
        if let failure = error as? ContactFailure { return key(of: failure) }
        return key(of: ContactFailure.unexpected)
    }
}
