import Foundation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/core/ContactErrors.kt.

/// What the Rust core throws for a contacts call, as the UI understands it (crates/core/src/ffi/contacts.rs, "Errors"). No error
/// variant is new: every contacts failure is a `Crypto { code }` with the stable string of the core's `ContactError`; the failures of
/// the network, the storage and the relay keep their variants. The exchange keeps the codes of the pairing (`pairing_expired`...),
/// which are the same here.
///
/// The failures built here never carry a name, a path or a code.
public enum ContactErrors {
    private static let byCode: [String: ContactFailure] = [
        "contacts_unavailable": .unavailable,
        "presented_name_required": .presentedNameRequired,
        "exchange_busy": .exchangeBusy,
        "pairing_expired": .expired,
        "pairing_taken": .taken,
        "pairing_cancelled": .cancelled,
        // Deliberately the same as a wrong code (spec 11.1).
        "pairing_failed": .wrongCode,
        "pairing_unsupported": .updateRequired,
        "self_link": .selfLink,
        "device_set_too_large": .tooManyDevices,
        "too_many_recipient_devices": .tooManyDevices,
        "contact_blocked": .contactBlocked,
        "full_code_required": .fullCodeRequired,
        // One answer for a removed, blocked or unknown contact, a refusal and an offer that ended: the sender never learns which.
        "not_accepted": .notAccepted,
        "contact_suspended": .suspended,
        "no_confirmed_recipient": .noConfirmedRecipient,
        "recipient_not_capable": .recipientNotCapable,
        "offer_too_large": .tooLarge,
        "offer_limit": .offerLimit,
        "inbox_full": .inboxFull,
        "secret_not_allowed": .hiddenNotAllowed,
        "hidden_not_supported": .hiddenNotSupported,
        "offer_files_only": .filesOnly,
        "offer_claimed": .claimed,
        "offer_closed": .closed,
        "offer_not_finished": .notFinished,
        "offer_expired": .offerExpired,
        "offer_not_found": .offerNotFound,
        "offer_file_invalid": .fileInvalid,
        "contact_not_found": .contactNotFound,
        "upload_expired": .sendInterrupted,
        "staging_lost": .sendInterrupted,
    ]

    /// `invalidInput` is what an `InvalidInput` means for the call: an unreadable code for `ContactsCore.join`, an unexpected state
    /// ("not the moment", an unknown item, a keep time out of range...) anywhere else.
    public static func failure(of error: TomiCoreError, invalidInput: ContactFailure = .unexpected) -> ContactFailure {
        switch error.kind {
        case let .crypto(code): return byCode[code] ?? .unexpected
        case .network: return .network
        case let .relay(status, code): return relayFailure(status: status, code: code)
        // The reason is the Debug form of the core's `Blocked` ("UpdateRequired { .. }", "Revoked", "NotFound"...).
        case .blocked: return error.reason.hasPrefix("UpdateRequired") ? .updateRequired : .deviceBlocked
        case .invalidInput: return invalidInput
        case .storage, .internal: return .unexpected
        }
    }

    private static func relayFailure(status: Int, code: String) -> ContactFailure {
        if status == 429 || status >= 500 { return .network }
        switch code {
        case "channel_limit": return .channelLimit
        case "update_required", "format_unsupported": return .updateRequired
        default: return .unexpected
        }
    }

    /// Errors after which a call is left as it was ("call again"): network, storage, relay 429 or 5xx.
    public static func isTransient(_ error: TomiCoreError) -> Bool { PairingErrors.isTransient(error) }
}
