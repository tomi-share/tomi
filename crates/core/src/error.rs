//! Error type of the crate.
//!
//! Flat enum with simple payloads so that it maps 1:1 to a UniFFI error later.
//! Messages never contain plaintext, keys or other secret material.

/// Every fallible operation of `tomi-core` returns this error.
///
/// Rule for clients (spec §9.3): whatever the variant, an item that fails to open is
/// **kept** and displayed as unreadable ("illisible"); it is never deleted or skipped.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CoreError {
    /// The envelope announces a `format` this build cannot read.
    #[error("unsupported format {format} (this build reads {min}..={max})")]
    UnsupportedFormat { format: u32, min: u32, max: u32 },
    /// The binary envelope is structurally invalid (length, padding...).
    #[error("malformed envelope: {reason}")]
    MalformedEnvelope { reason: String },
    /// The decrypted payload is not a valid v1 item (bad JSON, missing field...).
    #[error("malformed payload: {reason}")]
    MalformedPayload { reason: String },
    /// A signed statement (device certificate, rotation, tombstone...) is malformed.
    #[error("malformed statement: {reason}")]
    MalformedStatement { reason: String },
    /// AEAD authentication failed: wrong key, wrong AAD, or tampered ciphertext.
    #[error("decryption failed")]
    DecryptionFailed,
    /// The envelope was sealed under another space key epoch than the key provided.
    #[error("key epoch mismatch: envelope {envelope}, key {key}")]
    KeyEpochMismatch { envelope: u32, key: u32 },
    /// The item id inside the envelope or payload differs from the expected one.
    #[error("item id mismatch")]
    ItemIdMismatch,
    /// A caller-provided argument is invalid (length, encoding...).
    #[error("invalid input: {reason}")]
    InvalidInput { reason: String },
    /// An Ed25519 signature does not verify.
    #[error("invalid signature")]
    InvalidSignature,
    /// The statement belongs to another space.
    #[error("space mismatch")]
    SpaceMismatch,
    /// The signer is not a trusted member of the space.
    #[error("untrusted signer")]
    UntrustedSigner,
    /// The device concerned has been revoked.
    #[error("revoked device")]
    RevokedDevice,
    /// A known device is presented with a different X25519 key.
    #[error("conflicting key for a known device")]
    KeyConflict,
    /// A key rotation does not follow the current epoch.
    #[error("key epoch out of order: expected {expected}, got {got}")]
    EpochOutOfOrder { expected: u32, got: u32 },
    /// This device is neither a recipient nor revoked in a key rotation.
    #[error("this device is not a recipient of the key rotation")]
    NotARecipient,
    /// The attachment stream ended before its last chunk.
    #[error("attachment stream truncated")]
    StreamTruncated,
    /// Data was supplied after the last chunk of an attachment stream.
    #[error("attachment stream has trailing data")]
    StreamTrailingData,
    /// The attachment stream object was already finalized.
    #[error("attachment stream already finalized")]
    StreamFinalized,
    /// A history transfer index ended without its final `end` line.
    #[error("history transfer index is incomplete")]
    HistoryIncomplete,
    /// The event id inside an item-state envelope differs from the announced one.
    #[error("event id mismatch")]
    EventIdMismatch,
    /// The operating system random generator failed.
    #[error("random generator unavailable")]
    Randomness,
    /// Unexpected internal state (e.g. poisoned lock).
    #[error("internal error: {reason}")]
    Internal { reason: String },
    /// The local database or the local files failed (runtime layer).
    #[error("storage error: {reason}")]
    Storage { reason: String },
    /// The relay could not be reached or answered garbage (runtime layer). Retry later.
    #[error("network error: {reason}")]
    Network { reason: String },
    /// The relay refused a request with a stable API code (`api-v1.md` §2.5).
    #[error("relay error {status}: {code}")]
    Relay { status: u16, code: String },
    /// The device cannot talk to the relay until the user acts (revoked, app too old...).
    #[error("device blocked: {reason}")]
    Blocked { reason: String },
    /// The pairing session failed: wrong code, unexpected or malformed frame, refused batch
    /// (`pairing-v1.md` §11.1, §11.5). Deliberately without detail: the causes of a wrong
    /// code must stay indistinguishable for the user and in the logs.
    #[error("pairing failed")]
    PairingFailed,
    /// The pairing code or its channel expired (`pairing-v1.md` §11.3).
    #[error("pairing expired")]
    PairingExpired,
    /// Another device already claimed this pairing code.
    #[error("pairing code already used")]
    PairingTaken,
    /// The other device, or the user, cancelled the pairing.
    #[error("pairing cancelled")]
    PairingCancelled,
    /// The other device speaks a pairing version, or uses a critical field, this build does
    /// not know (`pairing-v1.md` §6.2, §7.4).
    #[error("pairing unsupported: update Tomi on both devices")]
    PairingUnsupported,
    /// No relay is configured: the app was built without a default relay and the user has not
    /// given one yet (a link, a QR code or the "Relais" field). Nothing was sent.
    #[error("no relay configured")]
    RelayNotConfigured,
    /// Writing the file would leave less than `EngineConfig::min_free_disk_bytes` free. Nothing
    /// was written and nothing is lost: retry once some space is freed.
    #[error("not enough free disk space")]
    InsufficientSpace,
    /// A contacts or direct-offer failure (`spec/contacts-v1.md`), with its own stable code.
    #[error("contact: {0}")]
    Contact(ContactError),
}

impl CoreError {
    /// Stable machine-readable code, used by the test vectors (`expected_error`)
    /// and usable by clients for localisation.
    pub fn code(&self) -> &'static str {
        match self {
            CoreError::UnsupportedFormat { .. } => "unsupported_format",
            CoreError::MalformedEnvelope { .. } => "malformed_envelope",
            CoreError::MalformedPayload { .. } => "malformed_payload",
            CoreError::MalformedStatement { .. } => "malformed_statement",
            CoreError::DecryptionFailed => "decryption_failed",
            CoreError::KeyEpochMismatch { .. } => "key_epoch_mismatch",
            CoreError::ItemIdMismatch => "item_id_mismatch",
            CoreError::InvalidInput { .. } => "invalid_input",
            CoreError::InvalidSignature => "invalid_signature",
            CoreError::SpaceMismatch => "space_mismatch",
            CoreError::UntrustedSigner => "untrusted_signer",
            CoreError::RevokedDevice => "revoked_device",
            CoreError::KeyConflict => "key_conflict",
            CoreError::EpochOutOfOrder { .. } => "epoch_out_of_order",
            CoreError::NotARecipient => "not_a_recipient",
            CoreError::StreamTruncated => "stream_truncated",
            CoreError::StreamTrailingData => "stream_trailing_data",
            CoreError::StreamFinalized => "stream_finalized",
            CoreError::HistoryIncomplete => "history_incomplete",
            CoreError::EventIdMismatch => "event_id_mismatch",
            CoreError::Randomness => "randomness",
            CoreError::Internal { .. } => "internal",
            CoreError::Storage { .. } => "storage",
            CoreError::Network { .. } => "network",
            CoreError::Relay { .. } => "relay",
            CoreError::Blocked { .. } => "blocked",
            CoreError::PairingFailed => "pairing_failed",
            CoreError::PairingExpired => "pairing_expired",
            CoreError::PairingTaken => "pairing_taken",
            CoreError::PairingCancelled => "pairing_cancelled",
            CoreError::PairingUnsupported => "pairing_unsupported",
            CoreError::RelayNotConfigured => "relay_not_configured",
            CoreError::InsufficientSpace => "insufficient_space",
            CoreError::Contact(e) => e.code(),
        }
    }

    pub(crate) fn input(reason: impl Into<String>) -> Self {
        CoreError::InvalidInput {
            reason: reason.into(),
        }
    }

    pub(crate) fn envelope(reason: impl Into<String>) -> Self {
        CoreError::MalformedEnvelope {
            reason: reason.into(),
        }
    }

    pub(crate) fn payload(reason: impl Into<String>) -> Self {
        CoreError::MalformedPayload {
            reason: reason.into(),
        }
    }

    pub(crate) fn statement(reason: impl Into<String>) -> Self {
        CoreError::MalformedStatement {
            reason: reason.into(),
        }
    }
}

/// Failures specific to contacts and direct offers (`spec/contacts-v1.md`). Each one has a stable
/// code ([`ContactError::code`]); the codes already defined for statements (`malformed_statement`,
/// `invalid_signature`, `space_mismatch`, `untrusted_signer`) keep their [`CoreError`] variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContactError {
    /// The offer envelope or its payload is structurally invalid (§6.7 steps 1 to 4).
    OfferMalformed,
    /// The offer has an `offer_format` this build does not know: kept, update the app.
    OfferUnsupported,
    /// The offer is not between the two spaces of the link it arrived on.
    OfferNotForLink,
    /// This device is not among the recipient devices of the offer.
    OfferNotForMe,
    /// The content key or the payload of the offer does not open.
    OfferDecryptionFailed,
    /// The manifest declares `secret` other than absent, null or false.
    OfferSecretRefused,
    /// The blob list of the manifest does not match what the relay reports.
    OfferBlobMismatch,
    /// `created_at` of the offer is outside the accepted window.
    OfferStale,
    /// The offer id is already in the ledger of the link.
    OfferReplayed,
    /// The sending device is not in the accepted device set of the sender.
    OfferSenderUnknown,
    /// The sender's signature over the offer does not verify.
    OfferSignatureInvalid,
    /// The sender cannot fit the offer in the envelope.
    OfferTooLarge,
    /// More confirmed contact-capable recipient devices than one offer can carry.
    TooManyRecipientDevices,
    /// No recipient device is both confirmed and contact-capable.
    NoConfirmedRecipient,
    /// A hidden (secret) item or draft is refused by the ordinary sends (it goes by the hidden send,
    /// `contacts-v1.md` §7.6), and an "after reading" one by every send.
    SecretNotAllowed,
    /// None of the contact's devices reads a hidden offer yet (`contacts-v1.md` §7.6). It is never sent
    /// unhidden instead.
    HiddenNotSupported,
    /// A link to one's own space.
    SelfLink,
    /// The peer has more devices than a link record can hold.
    DeviceSetTooLarge,
    /// The link is suspended: nothing is sent to or accepted from that contact.
    ContactSuspended,
    /// No such contact.
    ContactNotFound,
    /// The relay does not offer contacts, or this device cannot use them.
    ContactsUnavailable,
    /// A remote re-verification needs the full safety code, not only the six digits.
    FullCodeRequired,
    /// A new exchange with a contact the user blocked (`block` = remove + a local flag).
    ContactBlocked,
    /// Another contact exchange is already running on this device (one at a time).
    ExchangeBusy,
    /// No name to present was set: an exchange shows the other person a name this person chose,
    /// never the name of a device (`contacts-v1.md` §3.2).
    PresentedNameRequired,
    /// The offer was not accepted: the link is removed, blocked, unknown or not active at the relay.
    /// **One answer for all of them**, so that the sender never learns which (`contacts-v1.md`
    /// §7.5, `api-v1.md` §4.15.3).
    NotAccepted,
    /// The relay refused at once: the recipient has no contact-capable device (`409
    /// recipient_not_capable`).
    RecipientNotCapable,
    /// Too many offers wait on this link (`409 offer_limit`).
    OfferLimit,
    /// The recipient's inbox budget is full (`507 inbox_full`).
    InboxFull,
    /// The recipient is accepting the offer right now: a withdrawal is too late (`409
    /// offer_claimed`).
    OfferClaimed,
    /// The offer is already closed: received, refused, expired or withdrawn (`409 offer_closed`).
    OfferClosed,
    /// No such offer: sent from this person's devices, or received on this one.
    OfferNotFound,
    /// A sent offer cannot be cleared from the list yet: it is still being uploaded, waits for an
    /// answer, or its withdrawal is not settled at the relay. Withdraw it first, or wait. An app
    /// shows the last case as "being withdrawn"; the settling is done by a sync on a relay that
    /// offers contacts, so on a relay without them such an offer stays blocked.
    OfferNotFinished,
    /// The offer reached its lifetime (7 days) before it was accepted.
    OfferExpired,
    /// A file of the offer does not authenticate under the keys and the size the signed manifest
    /// gives: the offer is rejected locally and never imported (`contacts-v1.md` §7.4).
    OfferFileInvalid,
    /// Offers carry files only in v1 (`contacts-v1.md` §6.6): no text, link or note.
    OfferFilesOnly,
    /// An offer stayed `uploading` for more than a day and was given up. Kept in the diagnostic of the
    /// device; nothing of it is sent.
    UploadExpired,
    /// The encrypted files or the keys of an offer being sent are gone from this device (the offer
    /// cannot go on). Kept in the diagnostic only.
    StagingLost,
}

impl ContactError {
    /// Stable machine-readable code (vectors, clients, localisation).
    pub fn code(self) -> &'static str {
        match self {
            ContactError::OfferMalformed => "offer_malformed",
            ContactError::OfferUnsupported => "offer_unsupported",
            ContactError::OfferNotForLink => "offer_not_for_link",
            ContactError::OfferNotForMe => "offer_not_for_me",
            ContactError::OfferDecryptionFailed => "offer_decryption_failed",
            ContactError::OfferSecretRefused => "offer_secret_refused",
            ContactError::OfferBlobMismatch => "offer_blob_mismatch",
            ContactError::OfferStale => "offer_stale",
            ContactError::OfferReplayed => "offer_replayed",
            ContactError::OfferSenderUnknown => "offer_sender_unknown",
            ContactError::OfferSignatureInvalid => "offer_signature_invalid",
            ContactError::OfferTooLarge => "offer_too_large",
            ContactError::TooManyRecipientDevices => "too_many_recipient_devices",
            ContactError::NoConfirmedRecipient => "no_confirmed_recipient",
            ContactError::SecretNotAllowed => "secret_not_allowed",
            ContactError::HiddenNotSupported => "hidden_not_supported",
            ContactError::SelfLink => "self_link",
            ContactError::DeviceSetTooLarge => "device_set_too_large",
            ContactError::ContactSuspended => "contact_suspended",
            ContactError::ContactNotFound => "contact_not_found",
            ContactError::ContactsUnavailable => "contacts_unavailable",
            ContactError::FullCodeRequired => "full_code_required",
            ContactError::ContactBlocked => "contact_blocked",
            ContactError::ExchangeBusy => "exchange_busy",
            ContactError::PresentedNameRequired => "presented_name_required",
            ContactError::NotAccepted => "not_accepted",
            ContactError::RecipientNotCapable => "recipient_not_capable",
            ContactError::OfferLimit => "offer_limit",
            ContactError::InboxFull => "inbox_full",
            ContactError::OfferClaimed => "offer_claimed",
            ContactError::OfferClosed => "offer_closed",
            ContactError::OfferNotFound => "offer_not_found",
            ContactError::OfferNotFinished => "offer_not_finished",
            ContactError::OfferExpired => "offer_expired",
            ContactError::OfferFileInvalid => "offer_file_invalid",
            ContactError::OfferFilesOnly => "offer_files_only",
            ContactError::UploadExpired => "upload_expired",
            ContactError::StagingLost => "staging_lost",
        }
    }
}

impl std::fmt::Display for ContactError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

/// Result alias used throughout the crate.
pub type Result<T> = std::result::Result<T, CoreError>;
