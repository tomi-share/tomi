//! Contacts and direct offers (`spec/contacts-v1.md`).
//!
//! This module is the **pure** part of the contacts protocol: no database, no network, no clock. It
//! holds what must behave bit for bit the same on every device and in the relay:
//!
//! * [`device_set`]: the signed [`DeviceSet`] of a person's space (§3.2) and the rules that accept
//!   a new one from continuity of signatures ([`accept`], [`heal`], §3.3);
//! * [`statements`]: the three records a person's own devices synchronise (§5): [`LinkStatement`],
//!   [`OutgoingOffer`], [`OfferOutcome`], and the order in which link records converge;
//! * [`safety`]: the pin of a link and the safety code compared by the two people (§4.5);
//! * [`names`]: the sanitisation of file names and the fixed extension to MIME table (§7.1, §7.4);
//! * [`manifest`]: the allowlist reader of an offer's manifest (§6.6);
//! * [`offer`]: building and opening the sealed, signed offer envelope, in the order of §6.7
//!   ([`build_offer`], [`open_offer`]);
//! * [`ledger`]: the offers a device has answered, kept 30 days to refuse a replay (§7.3);
//! * [`projection`]: the recipient's new item built through the allowlist (§7.4).
//! * [`provenance`]: where an accepted item came from, read back from its payload (§7.4).
//!
//! The core is checked against `spec/vectors/contacts-v1/` by `tests/contacts_core.rs` and
//! `tests/contacts_offer.rs` (`tests/contacts_vectors.rs` checks the independent reference against
//! the same files). The contact exchange (§4) is the pure state machines of
//! [`crate::pairing::contact`], checked by `tests/contacts_exchange.rs`; the runtime that persists
//! links comes with the next steps of milestone 3.

pub mod device_set;
pub mod ledger;
pub mod manifest;
pub mod names;
pub mod offer;
pub mod projection;
pub mod provenance;
pub mod safety;
pub mod statements;

pub use device_set::{
    accept, device_set_tbs, heal, AcceptedEntry, AcceptedSet, DeviceSet, DeviceSetEntry,
    IgnoredReason, LinkTrust, SetOutcome, SuspendedReason, DEVICE_SET_MAX_ENTRIES, FLAGS_KNOWN,
    FLAG_CONTACT_CAPABLE, FLAG_HIDDEN_OFFER, FLAG_OFFER_MESSAGE,
};
pub use ledger::{Ledger, LedgerEntry, LEDGER_RETENTION_MS};
pub use manifest::{
    decode_message, encode_message, is_message_url, read_manifest, Manifest, ManifestFile,
    MessageBlob, OfferMessage, OfferText, KEEP_SECS_MAX, MANIFEST_NAME_MAX_BYTES,
};
pub use names::{
    is_executable_name, is_hidden_in_link, mime_for, sanitize_name, sanitize_text, sanitize_title,
    FALLBACK_FILE_NAME, FILE_NAME_MAX_BYTES,
};
pub use offer::{
    build_offer, match_blobs, offer_chunk_aad, offer_chunk_encryptor, open_offer,
    open_offer_listed, recipients_of, BuiltOffer, LinkSender, OfferInput, OfferLink, OfferPreview,
    OfferRecipient, OpenedOffer,
};
pub use projection::{item_overhead_max, project, ImportedFile, LocalImport};
pub use provenance::{provenance_of, ItemProvenance};
pub use safety::{pin, safety_code, PIN_LEN, SAFETY_CODE_DIGITS};
pub use statements::{
    link_winner, lww_cmp, LinkDevice, LinkRecord, LinkState, LinkStatement, OfferOutcome,
    OfferState, OutcomeKind, OutcomeRecord, OutgoingOffer, OutgoingOfferRecord, VerificationLevel,
};

pub use crate::error::ContactError;

/// Version byte of the contact exchange frames (`contacts-v1.md` §4.4, §2).
pub const CONTACT_VERSION: u8 = 0xC1;
/// Format number of an offer envelope (§6.2): an offer is a separate object from a format-1 item.
pub const OFFER_FORMAT: u32 = 1;
/// Magic of an offer envelope (§6.2).
pub const OFFER_MAGIC: &[u8; 4] = b"TOFR";

/// Largest offer envelope, in bytes (§6.1).
pub const OFFER_ENVELOPE_MAX: usize = 16_384;
/// Largest padded payload of an offer, in bytes (§6.1, §6.7 step 3).
pub const MANIFEST_PADDED_MAX: usize = 12_288;
/// Most recipient devices one offer is sealed to (§6.1).
pub const MAX_RECIPIENT_DEVICES: usize = 20;
/// Most files in one offer (§6.1): those of an item, which it becomes once accepted.
pub const MAX_OFFER_FILES: usize = crate::MAX_ITEM_FILES;
/// Most blobs one offer lists (§6.1): its files, and the blob of its message (§6.6).
pub const MAX_OFFER_BLOBS: usize = MAX_OFFER_FILES + 1;
/// Largest file of an offer, plaintext bytes (§6.1).
pub const MAX_OFFER_FILE_BYTES: u64 = crate::MAX_ITEM_FILE_BYTES;
/// Largest offer, plaintext bytes (§6.1).
pub const MAX_OFFER_BYTES: u64 = crate::MAX_ITEM_FILES_BYTES;
/// Lifetime of an offer at the relay, in seconds (§6.1).
pub const OFFER_TTL_SECS: u64 = 604_800;

/// Largest wire form of a synchronised record: it must fit an item state (§5).
pub const STATEMENT_WIRE_MAX: usize = 2_047;
/// Most devices of a peer a link record can carry (§5.1); more is `device_set_too_large`.
pub const LINK_MAX_DEVICES: usize = 32;
/// Longest petname in a link record, in bytes (§5.1).
pub const PETNAME_MAX_BYTES: usize = 255;
/// Longest presented name in a link record, in bytes (§5.1).
pub const PRESENTED_NAME_MAX_BYTES: usize = 128;
/// Longest first file name in an outgoing offer record, in bytes (§5.2).
pub const FIRST_NAME_MAX_BYTES: usize = 128;

/// Counters and times of every statement are bounded by `2^53 - 1` so that they order the same way
/// on every platform (`format-v1.md` §8.8.1).
pub(crate) const JSON_INT_MAX: u64 = (1 << 53) - 1;
