//! Building and opening an offer (`spec/contacts-v1.md` §6).
//!
//! An offer is one transfer of files from a device of one person to the confirmed, contact-capable
//! devices of another. It is a **separate object** from a format-1 item: its own magic `TOFR`, its
//! own format number, its own labels. The relay sees the clear header (who deposits to whom) and
//! nothing else; the sender's signature is **inside** the sealed payload.
//!
//! ```text
//!  0   4   "TOFR"
//!  4   4   u32be(offer_format = 1)
//!  8  16   offer_id          24  16  sender_space_id        40  16  recipient_space_id
//! 56   1   n_rec (1 … 20)
//! 57  136·n_rec   n_rec × ( recipient_ed_pk (32) ‖ sealed_ck (104) )     sorted, no duplicate
//!  …  24   payload_nonce
//!  …   m   payload_ct = XC_Seal(CK, payload_nonce, AAD_payload, padded_plain)
//! ```
//!
//! [`build_offer`] seals the content key `CK` once per recipient device (an ephemeral X25519 key and
//! the recipient's, HKDF with the `key-transport` label) and the payload once. [`open_offer`] runs
//! the checks of §6.7 **in the order of the specification**, because the first one that fails fixes
//! the stable code: a relay that lies about a blob is `offer_blob_mismatch` even if the offer is
//! also old or already answered.
//!
//! The files themselves are STREAM blobs (`format-v1.md` §6) under the file keys of the manifest and
//! the chunk AAD of [`offer_chunk_aad`]: [`offer_chunk_encryptor`] and
//! [`OpenedOffer::chunk_decryptor`] are the two ends. The message, if any, is one more blob after the
//! files, encrypted the same way ([`OpenedOffer::message_decryptor`]). Pure code: no database, no network, no clock
//! (the caller gives `now_ms` and the [`Ledger`]).

use x25519_dalek::{PublicKey as XPublic, StaticSecret};
use zeroize::Zeroizing;

use crate::crypto::{
    aead_open, aead_seal, hkdf_key, labels, random_array, random_key, sha256, to_array, Writer,
    KEY_LEN, NONCE_LEN, NONCE_PREFIX_LEN,
};
use crate::device::{verify_signature, DeviceKeys};
use crate::envelope::{pad_payload, unpad_payload};
use crate::error::{ContactError, CoreError, Result};
use crate::format::{encrypted_attachment_len, TAG_LEN};
use crate::stream::{ChunkDecryptor, ChunkEncryptor};

use super::device_set::{AcceptedEntry, AcceptedSet};
use super::ledger::Ledger;
use super::manifest::{
    blob_list, check_manifest_input, read_manifest, write_manifest, OfferMessage,
};
use super::names::sanitize_name;
use super::{
    Manifest, ManifestFile, MessageBlob, JSON_INT_MAX, MANIFEST_PADDED_MAX, MAX_RECIPIENT_DEVICES,
    OFFER_ENVELOPE_MAX, OFFER_FORMAT, OFFER_MAGIC, OFFER_TTL_SECS,
};

/// Bytes of the clear header up to `n_rec` (§6.2).
const HEADER_LEN: usize = 57;
/// One recipient entry: `recipient_ed_pk (32) ‖ sealed_ck (104)`.
const RECIPIENT_ENTRY_LEN: usize = 136;
/// `E_pub (32) ‖ nonce (24) ‖ XC_Seal(CK) (48)`.
const SEALED_CK_LEN: usize = 104;
/// `sender_ed_pk (32) ‖ u64be(created_at_ms) ‖ signature (64)`, then the manifest.
const PLAIN_PREFIX_LEN: usize = 32 + 8 + 64;
/// A `created_at` may be at most this far in the future (§6.1).
const FUTURE_SKEW_MS: u64 = 60 * 60 * 1000;
/// An offer older than its lifetime plus this is stale (§6.1).
const STALE_MARGIN_MS: u64 = 24 * 60 * 60 * 1000;

fn contact(e: ContactError) -> CoreError {
    CoreError::Contact(e)
}

fn malformed() -> CoreError {
    contact(ContactError::OfferMalformed)
}

/// A fixed-size array out of a slice whose length the caller has already checked.
fn arr<const N: usize>(bytes: &[u8]) -> Result<[u8; N]> {
    <[u8; N]>::try_from(bytes).map_err(|_| malformed())
}

// ---------------------------------------------------------------------------
// Labels, AAD, signed bytes
// ---------------------------------------------------------------------------

fn aad_key_transport(
    sender_space: &[u8; 16],
    recipient_space: &[u8; 16],
    offer_id: &[u8; 16],
    recipient_ed: &[u8; 32],
) -> Vec<u8> {
    let mut w = Writer::labeled(labels::OFFER_AAD_KEY_TRANSPORT);
    w.bytes(sender_space)
        .bytes(recipient_space)
        .bytes(offer_id)
        .bytes(recipient_ed);
    w.finish()
}

fn aad_payload(
    offer_id: &[u8; 16],
    sender_space: &[u8; 16],
    recipient_space: &[u8; 16],
) -> Vec<u8> {
    let mut w = Writer::labeled(labels::OFFER_AAD_PAYLOAD);
    w.u32(OFFER_FORMAT)
        .bytes(offer_id)
        .bytes(sender_space)
        .bytes(recipient_space);
    w.finish()
}

/// `AAD_chunk` of file `index` of an offer (§6.6): `"tomi/offer/v1/aad/chunk" ‖ 0x00 ‖
/// u32be(offer_format) ‖ uuid16(offer_id) ‖ u32be(index)`.
pub fn offer_chunk_aad(offer_id: &[u8; 16], index: u32) -> Vec<u8> {
    let mut w = Writer::labeled(labels::OFFER_AAD_CHUNK);
    w.u32(OFFER_FORMAT).bytes(offer_id).u32(index);
    w.finish()
}

fn transport_key(
    shared: &[u8; 32],
    ephemeral_public: &[u8; 32],
    recipient_x: &[u8; 32],
) -> Result<Zeroizing<[u8; KEY_LEN]>> {
    let mut salt = [0u8; 64];
    salt[..32].copy_from_slice(ephemeral_public);
    salt[32..].copy_from_slice(recipient_x);
    hkdf_key(Some(&salt), shared, labels::OFFER_HKDF_KEY_TRANSPORT)
}

/// `SHA-256("tomi/offer/v1/hash" ‖ 0x00 ‖ manifest_json)` (§6.5).
fn offer_hash(manifest: &[u8]) -> [u8; 32] {
    sha256(&[labels::OFFER_HASH, &[0], manifest])
}

/// The bytes the sending device signs (§6.5).
#[allow(clippy::too_many_arguments)]
fn offer_tbs(
    sender_space: &[u8; 16],
    recipient_space: &[u8; 16],
    sender_anchor: &[u8; 32],
    recipient_anchor: &[u8; 32],
    offer_id: &[u8; 16],
    sender_ed: &[u8; 32],
    created_at_ms: u64,
    hash: &[u8; 32],
    blobs: &[([u8; 16], u64)],
) -> Result<Vec<u8>> {
    let count = u32::try_from(blobs.len()).map_err(|_| malformed())?;
    let mut w = Writer::labeled(labels::OFFER_SIG_OFFER);
    w.u32(OFFER_FORMAT)
        .bytes(sender_space)
        .bytes(recipient_space)
        .bytes(sender_anchor)
        .bytes(recipient_anchor)
        .bytes(offer_id)
        .bytes(sender_ed)
        .u64(created_at_ms)
        .bytes(hash)
        .u32(count);
    for (id, size) in blobs {
        w.bytes(id).u64(*size);
    }
    Ok(w.finish())
}

// ---------------------------------------------------------------------------
// Files: the STREAM ends
// ---------------------------------------------------------------------------

/// Encryptor of file `index` of the offer `offer_id`, with a fresh random file key and nonce prefix.
/// `finalize` gives what [`ManifestFile::from_finalized`] needs.
pub fn offer_chunk_encryptor(offer_id: &[u8; 16], index: u32) -> Result<ChunkEncryptor> {
    Ok(ChunkEncryptor::with_aad(
        offer_chunk_aad(offer_id, index),
        random_key()?,
        random_array()?,
    ))
}

/// Same with a given key and prefix (known-answer tests only: reusing a key breaks confidentiality).
#[doc(hidden)]
pub fn offer_chunk_encryptor_with(
    offer_id: &[u8; 16],
    index: u32,
    key: &[u8; KEY_LEN],
    nonce_prefix: &[u8; NONCE_PREFIX_LEN],
) -> ChunkEncryptor {
    ChunkEncryptor::with_aad(
        offer_chunk_aad(offer_id, index),
        Zeroizing::new(*key),
        *nonce_prefix,
    )
}

// ---------------------------------------------------------------------------
// Building (§6.2 to §6.5)
// ---------------------------------------------------------------------------

/// What the sender knows about the offer it builds.
#[derive(Debug, Clone)]
pub struct OfferInput {
    pub offer_id: [u8; 16],
    pub sender_space: [u8; 16],
    pub recipient_space: [u8; 16],
    /// The anchor of the sender's own space, as the recipient pinned it.
    pub sender_anchor: [u8; 32],
    /// The anchor of the recipient, as the sender pinned it.
    pub recipient_anchor: [u8; 32],
    /// The sender's clock, in milliseconds (signed: it is the time the recipient checks).
    pub created_at_ms: u64,
    /// 0 to 32 files, in the order of the blob list. Their blobs are already encrypted with
    /// [`offer_chunk_encryptor`]; `size` is the plaintext size. None only with a message.
    pub files: Vec<ManifestFile>,
    /// The blob of the message sent with the files, or alone (§6.6): the last of the blob list,
    /// encrypted with [`offer_chunk_encryptor`] at index `files.len()` from
    /// [`encode_message`](super::encode_message).
    pub message: Option<MessageBlob>,
    /// The sender's suggestion to keep the files (1 to 2 592 000 seconds).
    pub keep_secs: Option<u64>,
    /// A hidden offer (§7.6): the files and the message are written as `hidden_files` and
    /// `hidden_message`. The caller gives only recipients that read it
    /// ([`AcceptedEntry::receives_hidden`]).
    pub hidden: bool,
}

/// A device of the recipient an offer is sealed to. Taken from the sender's **accepted, confirmed,
/// contact-capable** entries (§3.4), never from a relay response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OfferRecipient {
    pub ed25519: [u8; 32],
    pub x25519: [u8; 32],
}

impl From<&AcceptedEntry> for OfferRecipient {
    fn from(e: &AcceptedEntry) -> Self {
        Self {
            ed25519: e.ed25519,
            x25519: e.x25519,
        }
    }
}

/// The recipients of an offer: the confirmed, contact-capable entries of an accepted set (§3.4).
pub fn recipients_of(set: &AcceptedSet) -> Vec<OfferRecipient> {
    set.recipients().map(OfferRecipient::from).collect()
}

/// Matches the blobs the relay lists for an offer to the blobs of its manifest (the files, then the
/// message: [`Manifest::blobs`]) **by blob id**, and returns the size of each in **manifest order**:
/// the `relay_blob_sizes` [`open_offer`] wants (the order the signature binds, §6.5). The relay lists an offer's blobs in no defined order
/// (`api-v1.md` §4.15.4), so a recipient never relies on it.
///
/// The two sets must be **equal**: a blob the manifest names that the relay does not list, a blob the
/// relay lists that the manifest does not name, and an id listed twice (on either side) are
/// `offer_blob_mismatch` (§6.6). The sizes are not judged here: [`open_offer`] compares them with the
/// plaintext sizes of the manifest.
pub fn match_blobs(
    manifest_blobs: &[([u8; 16], u64)],
    relay_blobs: &[([u8; 16], u64)],
) -> Result<Vec<u64>> {
    let mismatch = || contact(ContactError::OfferBlobMismatch);
    if manifest_blobs.len() != relay_blobs.len() {
        return Err(mismatch());
    }
    let mut listed = std::collections::BTreeMap::new();
    for (id, size) in relay_blobs {
        if listed.insert(*id, *size).is_some() {
            return Err(mismatch());
        }
    }
    let mut sizes = Vec::with_capacity(manifest_blobs.len());
    for (id, _) in manifest_blobs {
        // Taken out: an id the manifest repeats is not there the second time.
        sizes.push(listed.remove(id).ok_or_else(mismatch)?);
    }
    if !listed.is_empty() {
        return Err(mismatch());
    }
    Ok(sizes)
}

/// An offer ready to be deposited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltOffer {
    /// The envelope: at most 16 384 bytes.
    pub envelope: Vec<u8>,
    /// The size of each blob on the relay, in the order of the manifest: what the recipient will
    /// be told by the relay and what the signature binds.
    pub blob_sizes: Vec<u64>,
}

/// The randomness of one offer: drawn from the OS by [`build_offer`].
struct OfferRandomness {
    ck: Zeroizing<[u8; KEY_LEN]>,
    ephemeral_secrets: Vec<Zeroizing<[u8; 32]>>,
    nonces: Vec<[u8; NONCE_LEN]>,
    payload_nonce: [u8; NONCE_LEN],
}

impl OfferRandomness {
    fn draw(recipients: usize) -> Result<Self> {
        let mut ephemeral_secrets = Vec::with_capacity(recipients);
        let mut nonces = Vec::with_capacity(recipients);
        for _ in 0..recipients {
            ephemeral_secrets.push(Zeroizing::new(random_array()?));
            nonces.push(random_array()?);
        }
        Ok(Self {
            ck: random_key()?,
            ephemeral_secrets,
            nonces,
            payload_nonce: random_array()?,
        })
    }
}

/// Fixed randomness, to rebuild the exact envelopes of `spec/vectors/contacts-v1/offer.json`.
///
/// **Never use outside tests**: a content key or a nonce used twice breaks confidentiality. Not part
/// of the UniFFI surface.
#[doc(hidden)]
#[derive(Clone)]
pub struct OfferKat {
    pub ck: [u8; KEY_LEN],
    /// One per recipient, **in the order the recipients are given** (not the sorted order).
    pub ephemeral_secrets: Vec<[u8; 32]>,
    pub nonces: Vec<[u8; NONCE_LEN]>,
    pub payload_nonce: [u8; NONCE_LEN],
    /// A raw manifest text, signed and sealed as it is, with none of the sender-side checks (the
    /// hostile manifests of the negative vectors). The blob list of the signature still comes from
    /// `OfferInput::files`.
    pub manifest_override: Option<String>,
}

/// Builds the envelope of an offer to `recipients`, signed by `signer`, with fresh randomness.
///
/// Errors: [`ContactError::NoConfirmedRecipient`] (no recipient),
/// [`ContactError::TooManyRecipientDevices`] (more than 20), [`ContactError::OfferTooLarge`] (the
/// manifest does not fit 12 288 bytes padded, or the envelope 16 384), `invalid_input` for a
/// duplicate recipient, an unusable X25519 key or a manifest outside the limits of §6.6 (the same
/// the reader enforces). Hidden content goes with [`OfferInput::hidden`] only: an ordinary send refuses it
/// before it gets here ([`ContactError::SecretNotAllowed`]).
pub fn build_offer(
    input: &OfferInput,
    recipients: &[OfferRecipient],
    signer: &DeviceKeys,
) -> Result<BuiltOffer> {
    let rnd = OfferRandomness::draw(recipients.len())?;
    build(input, recipients, signer, &rnd, None)
}

/// [`build_offer`] with fixed randomness (see [`OfferKat`]).
#[doc(hidden)]
pub fn build_offer_with(
    input: &OfferInput,
    recipients: &[OfferRecipient],
    signer: &DeviceKeys,
    kat: &OfferKat,
) -> Result<BuiltOffer> {
    let rnd = OfferRandomness {
        ck: Zeroizing::new(kat.ck),
        ephemeral_secrets: kat
            .ephemeral_secrets
            .iter()
            .map(|s| Zeroizing::new(*s))
            .collect(),
        nonces: kat.nonces.clone(),
        payload_nonce: kat.payload_nonce,
    };
    build(
        input,
        recipients,
        signer,
        &rnd,
        kat.manifest_override.as_deref(),
    )
}

fn build(
    input: &OfferInput,
    recipients: &[OfferRecipient],
    signer: &DeviceKeys,
    rnd: &OfferRandomness,
    manifest_override: Option<&str>,
) -> Result<BuiltOffer> {
    if recipients.is_empty() {
        return Err(contact(ContactError::NoConfirmedRecipient));
    }
    if recipients.len() > MAX_RECIPIENT_DEVICES {
        return Err(contact(ContactError::TooManyRecipientDevices));
    }
    if rnd.ephemeral_secrets.len() != recipients.len() || rnd.nonces.len() != recipients.len() {
        return Err(CoreError::input(
            "one ephemeral key and nonce per recipient",
        ));
    }
    if input.created_at_ms > JSON_INT_MAX {
        return Err(CoreError::input("created_at above 2^53 - 1"));
    }
    let manifest = match manifest_override {
        Some(text) => Zeroizing::new(text.to_owned()),
        None => {
            check_manifest_input(&input.files, input.message.as_ref(), input.keep_secs)?;
            write_manifest(
                &input.files,
                input.message.as_ref(),
                input.keep_secs,
                input.hidden,
            )?
        }
    };

    // The signature binds the blob list (the files, then the message) with the exact sizes the
    // relay will report.
    let blobs: Vec<([u8; 16], u64)> = blob_list(&input.files, input.message.as_ref())
        .into_iter()
        .map(|(id, size)| (id, encrypted_attachment_len(size)))
        .collect();
    let blob_sizes: Vec<u64> = blobs.iter().map(|(_, s)| *s).collect();
    let sender_ed = signer.ed_public();
    let tbs = offer_tbs(
        &input.sender_space,
        &input.recipient_space,
        &input.sender_anchor,
        &input.recipient_anchor,
        &input.offer_id,
        &sender_ed,
        input.created_at_ms,
        &offer_hash(manifest.as_bytes()),
        &blobs,
    )?;
    let signature = signer.sign(&tbs);

    let mut plain = Zeroizing::new(Vec::with_capacity(PLAIN_PREFIX_LEN + manifest.len() + 1));
    plain.extend_from_slice(&sender_ed);
    plain.extend_from_slice(&input.created_at_ms.to_be_bytes());
    plain.extend_from_slice(&signature);
    plain.extend_from_slice(manifest.as_bytes());
    let padded = Zeroizing::new(pad_payload(&plain));
    if manifest_override.is_none() && padded.len() > MANIFEST_PADDED_MAX {
        return Err(contact(ContactError::OfferTooLarge));
    }

    // One sealed content key per recipient device, sorted by Ed25519 key.
    let mut order: Vec<usize> = (0..recipients.len()).collect();
    order.sort_by_key(|&i| recipients[i].ed25519);
    if order
        .windows(2)
        .any(|w| recipients[w[0]].ed25519 == recipients[w[1]].ed25519)
    {
        return Err(CoreError::input("a recipient device is listed twice"));
    }

    let mut envelope = Vec::with_capacity(
        HEADER_LEN + RECIPIENT_ENTRY_LEN * recipients.len() + NONCE_LEN + padded.len() + TAG_LEN,
    );
    envelope.extend_from_slice(OFFER_MAGIC);
    envelope.extend_from_slice(&OFFER_FORMAT.to_be_bytes());
    envelope.extend_from_slice(&input.offer_id);
    envelope.extend_from_slice(&input.sender_space);
    envelope.extend_from_slice(&input.recipient_space);
    envelope.push(
        u8::try_from(recipients.len())
            .map_err(|_| contact(ContactError::TooManyRecipientDevices))?,
    );
    for i in order {
        let r = &recipients[i];
        let eph = StaticSecret::from(*rnd.ephemeral_secrets[i]);
        let eph_pub = XPublic::from(&eph).to_bytes();
        let shared = eph.diffie_hellman(&XPublic::from(r.x25519));
        if !shared.was_contributory() {
            return Err(CoreError::input("recipient x25519 key has small order"));
        }
        let k = transport_key(shared.as_bytes(), &eph_pub, &r.x25519)?;
        let sealed = aead_seal(
            &k,
            &rnd.nonces[i],
            &aad_key_transport(
                &input.sender_space,
                &input.recipient_space,
                &input.offer_id,
                &r.ed25519,
            ),
            &*rnd.ck,
        )?;
        envelope.extend_from_slice(&r.ed25519);
        envelope.extend_from_slice(&eph_pub);
        envelope.extend_from_slice(&rnd.nonces[i]);
        envelope.extend_from_slice(&sealed);
    }
    envelope.extend_from_slice(&rnd.payload_nonce);
    envelope.extend_from_slice(&aead_seal(
        &rnd.ck,
        &rnd.payload_nonce,
        &aad_payload(&input.offer_id, &input.sender_space, &input.recipient_space),
        &padded,
    )?);
    if envelope.len() > OFFER_ENVELOPE_MAX {
        return Err(contact(ContactError::OfferTooLarge));
    }
    Ok(BuiltOffer {
        envelope,
        blob_sizes,
    })
}

// ---------------------------------------------------------------------------
// Opening (§6.7)
// ---------------------------------------------------------------------------

/// A device of the sender the link accepts (an entry of the **accepted** device set).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkSender {
    pub ed25519: [u8; 32],
    /// The user (or the exchange) confirmed this device (§3.4): an offer from an unconfirmed one
    /// carries a warning that cannot be skipped.
    pub confirmed: bool,
}

/// What a recipient device knows about the link an offer arrived on.
#[derive(Debug, Clone)]
pub struct OfferLink {
    /// The space of the contact (the sender).
    pub sender_space: [u8; 16],
    /// This device's own space.
    pub recipient_space: [u8; 16],
    /// The anchor of the sender, as pinned by this link.
    pub sender_anchor: [u8; 32],
    /// This person's own anchor for the link (what the sender pinned and the signature binds).
    pub recipient_anchor: [u8; 32],
    /// The entries of the accepted device set of the sender.
    pub senders: Vec<LinkSender>,
}

impl OfferLink {
    /// The link as the accepted set of the contact states it.
    pub fn new(
        sender_space: [u8; 16],
        recipient_space: [u8; 16],
        sender_anchor: [u8; 32],
        recipient_anchor: [u8; 32],
        accepted: &AcceptedSet,
    ) -> Self {
        Self {
            sender_space,
            recipient_space,
            sender_anchor,
            recipient_anchor,
            senders: accepted
                .entries
                .iter()
                .map(|e| LinkSender {
                    ed25519: e.ed25519,
                    confirmed: e.confirmed,
                })
                .collect(),
        }
    }
}

/// An offer that passed every check of §6.7: a **request** the user may accept or refuse.
#[derive(Clone)]
pub struct OpenedOffer {
    pub offer_id: [u8; 16],
    pub sender_space: [u8; 16],
    pub recipient_space: [u8; 16],
    /// The device that signed it.
    pub sender_device: [u8; 32],
    /// Whether that device is confirmed; `false` is "from a new device of ..." on the request sheet.
    pub sender_confirmed: bool,
    /// The sender's signed clock.
    pub created_at_ms: u64,
    pub manifest: Manifest,
    /// The size of each blob on the relay (signed), the files then the message.
    pub blob_sizes: Vec<u64>,
}

// Never prints names or keys.
impl std::fmt::Debug for OpenedOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenedOffer")
            .field("files", &self.manifest.files.len())
            .field("message", &self.manifest.message.is_some())
            .field("hidden", &self.manifest.hidden)
            .field("sender_confirmed", &self.sender_confirmed)
            .finish_non_exhaustive()
    }
}

/// What exists before the user consents (§7.1): sanitised names, sizes, count, total, the suggested
/// `keep_secs`, the sanitised message. No file byte, no declared type, no thumbnail, no HTML.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferPreview {
    /// A hidden offer (§7.6). The rest is what the core keeps (sealed) until the answer: a screen is
    /// told only how many files there are, their total size and whether one is a program.
    pub hidden: bool,
    /// The title, text and link, sanitised ([`decode_message`](super::decode_message)): read from
    /// the blob of the message by the caller, which downloads it.
    pub message: OfferMessage,
    /// Sanitised (`sanitize_name`).
    pub names: Vec<String>,
    pub sizes: Vec<u64>,
    pub count: usize,
    pub total_bytes: u64,
    pub keep_secs: Option<u64>,
    pub sender_confirmed: bool,
}

impl OpenedOffer {
    /// The preview of the request (§6.7 step 8, §7.1), with the message read from its blob (empty
    /// for an offer that has none).
    pub fn preview(&self, message: OfferMessage) -> OfferPreview {
        OfferPreview {
            hidden: self.manifest.hidden,
            message,
            names: self
                .manifest
                .files
                .iter()
                .map(|f| sanitize_name(&f.name))
                .collect(),
            sizes: self.manifest.files.iter().map(|f| f.size).collect(),
            count: self.manifest.files.len(),
            total_bytes: self.manifest.files.iter().map(|f| f.size).sum(),
            keep_secs: self.manifest.keep_secs,
            sender_confirmed: self.sender_confirmed,
        }
    }

    /// Decryptor of the blob of file `index`, under its file key and the offer chunk AAD (§6.6).
    /// Feed it the downloaded blob and call `finalize`: any authentication failure rejects the file.
    pub fn chunk_decryptor(&self, index: u32) -> Result<ChunkDecryptor> {
        let file = usize::try_from(index)
            .ok()
            .and_then(|i| self.manifest.files.get(i))
            .ok_or_else(|| CoreError::input("no such file in the offer"))?;
        ChunkDecryptor::with_aad(
            offer_chunk_aad(&self.offer_id, index),
            file.key.clone(),
            file.nonce_prefix,
            file.size,
        )
    }

    /// Decryptor of the blob of the message, under its key and the offer chunk AAD of index
    /// `files.len()` (§6.6); `None` when the offer has no message. Feed it the downloaded blob, call
    /// `finalize`, then [`decode_message`](super::decode_message): any authentication failure or a
    /// size other than the manifest's rejects the offer.
    pub fn message_decryptor(&self) -> Result<Option<ChunkDecryptor>> {
        let Some(m) = &self.manifest.message else {
            return Ok(None);
        };
        let index = u32::try_from(self.manifest.files.len())
            .map_err(|_| CoreError::input("too many files"))?;
        Ok(Some(ChunkDecryptor::with_aad(
            offer_chunk_aad(&self.offer_id, index),
            m.key.clone(),
            m.nonce_prefix,
            m.size,
        )?))
    }

    /// The size of the blob of the message on the relay (signed), if there is one.
    pub fn message_blob(&self) -> Option<([u8; 16], u64)> {
        let m = self.manifest.message.as_ref()?;
        Some((m.blob_id, *self.blob_sizes.get(self.manifest.files.len())?))
    }
}

/// Opens an offer on a recipient device, in the order of §6.7.
///
/// `relay_blob_sizes` are the sizes the relay reports for the blobs, in order. `ledger` is the
/// ledger of the link.
///
/// **Unauthenticated refusals.** Only the checks of step 6 (`offer_sender_unknown`, then the
/// signature) vouch for who sent the offer. Every error returned **before** them
/// (`offer_malformed`, `offer_unsupported`, `offer_not_for_link`, `offer_not_for_me`,
/// `offer_decryption_failed`, `offer_secret_refused`, `offer_blob_mismatch`, `offer_stale`,
/// `offer_replayed`) can be produced by the relay, or by anybody able to deposit, without the
/// contact having sent anything. The caller MUST NOT enter such an offer in the [`Ledger`], publish
/// an `OfferOutcome` for it, or attribute the refusal to the contact: it is shown as coming from
/// the relay or from an unknown sender and is not remembered. A ledger entry or an outcome is made
/// only for an offer that opened (`Ok`) or was refused by the user after its signature verified.
///
/// Errors are [`ContactError`]s (`offer_malformed`, `offer_unsupported`,
/// `offer_not_for_link`, `offer_not_for_me`, `offer_decryption_failed`, `offer_secret_refused`,
/// `offer_blob_mismatch`, `offer_stale`, `offer_replayed`, `offer_sender_unknown`,
/// `offer_signature_invalid`): the offer is never imported and stays listed as refused locally.
pub fn open_offer(
    envelope: &[u8],
    relay_blob_sizes: &[u64],
    link: &OfferLink,
    me: &DeviceKeys,
    now_ms: u64,
    ledger: &Ledger,
) -> Result<OpenedOffer> {
    open(
        envelope,
        RelayBlobs::Sizes(relay_blob_sizes),
        link,
        me,
        now_ms,
        ledger,
    )
}

/// [`open_offer`] for a recipient that has the relay's listing of the blobs as the relay gave it
/// (`GET /v1/contacts/inbox`): `(blob_id, size)` pairs **in no defined order** (`api-v1.md`
/// §4.15.4). The manifest is read first, and the listing is matched to it by blob id
/// ([`match_blobs`]) before anything else is judged: a blob the relay lists that the manifest does
/// not name, one it leaves out, or an id listed twice is `offer_blob_mismatch`, in the place of §6.7
/// where the sizes are compared. Same checks, same order, same errors as [`open_offer`], which
/// stays the entry the vectors use.
pub fn open_offer_listed(
    envelope: &[u8],
    relay_blobs: &[([u8; 16], u64)],
    link: &OfferLink,
    me: &DeviceKeys,
    now_ms: u64,
    ledger: &Ledger,
) -> Result<OpenedOffer> {
    open(
        envelope,
        RelayBlobs::Listed(relay_blobs),
        link,
        me,
        now_ms,
        ledger,
    )
}

/// The relay's blob list, in the form the caller has it.
enum RelayBlobs<'a> {
    /// Sizes in the order of the manifest (the signature's order).
    Sizes(&'a [u64]),
    /// `(blob_id, size)` in any order: matched to the manifest by id.
    Listed(&'a [([u8; 16], u64)]),
}

fn open(
    envelope: &[u8],
    relay_blobs: RelayBlobs<'_>,
    link: &OfferLink,
    me: &DeviceKeys,
    now_ms: u64,
    ledger: &Ledger,
) -> Result<OpenedOffer> {
    // 1. Size, magic, format, then the two spaces.
    if envelope.len() > OFFER_ENVELOPE_MAX
        || envelope.len() < HEADER_LEN
        || &envelope[..4] != OFFER_MAGIC
    {
        return Err(malformed());
    }
    if u32::from_be_bytes(arr(&envelope[4..8])?) != OFFER_FORMAT {
        return Err(contact(ContactError::OfferUnsupported));
    }
    let offer_id: [u8; 16] = arr(&envelope[8..24])?;
    let sender_space: [u8; 16] = arr(&envelope[24..40])?;
    let recipient_space: [u8; 16] = arr(&envelope[40..56])?;
    if sender_space != link.sender_space || recipient_space != link.recipient_space {
        return Err(contact(ContactError::OfferNotForLink));
    }

    // 2. The recipient list: 1 to 20, sorted, no duplicate, and this device is in it.
    let n = usize::from(envelope[56]);
    if !(1..=MAX_RECIPIENT_DEVICES).contains(&n)
        || envelope.len() < HEADER_LEN + RECIPIENT_ENTRY_LEN * n + NONCE_LEN + TAG_LEN
    {
        return Err(malformed());
    }
    let entry = |k: usize| &envelope[HEADER_LEN + RECIPIENT_ENTRY_LEN * k..][..RECIPIENT_ENTRY_LEN];
    if !(1..n).all(|k| entry(k - 1)[..32] < entry(k)[..32]) {
        return Err(malformed());
    }
    let my_ed = me.ed_public();
    let mine = (0..n)
        .map(entry)
        .find(|e| e[..32] == my_ed)
        .ok_or_else(|| contact(ContactError::OfferNotForMe))?;

    // 3. The content key, then the payload.
    let decryption_failed = || contact(ContactError::OfferDecryptionFailed);
    let sealed = &mine[32..];
    debug_assert_eq!(sealed.len(), SEALED_CK_LEN);
    let ephemeral_public: [u8; 32] = arr(&sealed[..32])?;
    let nonce: [u8; NONCE_LEN] = arr(&sealed[32..56])?;
    let shared = me
        .x_agree(&ephemeral_public)
        .ok_or_else(decryption_failed)?;
    let k = transport_key(&shared, &ephemeral_public, &me.x_public())?;
    let ck = Zeroizing::new(
        aead_open(
            &k,
            &nonce,
            &aad_key_transport(&sender_space, &recipient_space, &offer_id, &my_ed),
            &sealed[56..],
        )
        .map_err(|_| decryption_failed())?,
    );
    let ck: Zeroizing<[u8; KEY_LEN]> =
        Zeroizing::new(to_array(&ck, "content key").map_err(|_| decryption_failed())?);
    let payload_at = HEADER_LEN + RECIPIENT_ENTRY_LEN * n;
    let payload_nonce: [u8; NONCE_LEN] = arr(&envelope[payload_at..payload_at + NONCE_LEN])?;
    let padded = Zeroizing::new(
        aead_open(
            &ck,
            &payload_nonce,
            &aad_payload(&offer_id, &sender_space, &recipient_space),
            &envelope[payload_at + NONCE_LEN..],
        )
        .map_err(|_| decryption_failed())?,
    );
    if padded.len() > MANIFEST_PADDED_MAX {
        return Err(malformed());
    }
    let plain = unpad_payload(&padded).map_err(|_| malformed())?;

    // 4. The sender, the time, the signature bytes and the manifest (allowlist reader).
    if plain.len() < PLAIN_PREFIX_LEN + 2 {
        return Err(malformed());
    }
    let sender_ed: [u8; 32] = arr(&plain[..32])?;
    let created_at_ms = u64::from_be_bytes(arr(&plain[32..40])?);
    let signature = &plain[40..PLAIN_PREFIX_LEN];
    let manifest_bytes = &plain[PLAIN_PREFIX_LEN..];
    let manifest = read_manifest(manifest_bytes)?;

    // The blob list of the relay is the manifest's, with the sizes that follow from it. The
    // reference checks this right after the manifest, before the clock and the ledger.
    let matched;
    let relay_blob_sizes: &[u64] = match relay_blobs {
        RelayBlobs::Sizes(sizes) => sizes,
        RelayBlobs::Listed(listed) => {
            matched = match_blobs(&manifest.blobs(), listed)?;
            &matched
        }
    };
    let manifest_blobs = manifest.blobs();
    if relay_blob_sizes.len() != manifest_blobs.len()
        || manifest_blobs
            .iter()
            .zip(relay_blob_sizes)
            .any(|((_, plain), size)| *size != encrypted_attachment_len(*plain))
    {
        return Err(contact(ContactError::OfferBlobMismatch));
    }

    // 5. The window of `created_at`, then the ledger.
    if created_at_ms > now_ms.saturating_add(FUTURE_SKEW_MS)
        || created_at_ms
            .saturating_add(OFFER_TTL_SECS * 1000)
            .saturating_add(STALE_MARGIN_MS)
            < now_ms
    {
        return Err(contact(ContactError::OfferStale));
    }
    if ledger.contains(&offer_id, now_ms) {
        return Err(contact(ContactError::OfferReplayed));
    }

    // 6. The signing device is in the accepted set of the sender, and its signature verifies.
    let sender = link
        .senders
        .iter()
        .find(|s| s.ed25519 == sender_ed)
        .ok_or_else(|| contact(ContactError::OfferSenderUnknown))?;
    let blobs: Vec<([u8; 16], u64)> = manifest_blobs
        .iter()
        .zip(relay_blob_sizes)
        .map(|((id, _), s)| (*id, *s))
        .collect();
    let tbs = offer_tbs(
        &sender_space,
        &recipient_space,
        &link.sender_anchor,
        &link.recipient_anchor,
        &offer_id,
        &sender_ed,
        created_at_ms,
        &offer_hash(manifest_bytes),
        &blobs,
    )?;
    verify_signature(&sender_ed, &tbs, signature)
        .map_err(|_| contact(ContactError::OfferSignatureInvalid))?;

    // 7. A request.
    Ok(OpenedOffer {
        offer_id,
        sender_space,
        recipient_space,
        sender_device: sender_ed,
        sender_confirmed: sender.confirmed,
        created_at_ms,
        manifest,
        blob_sizes: relay_blob_sizes.to_vec(),
    })
}
