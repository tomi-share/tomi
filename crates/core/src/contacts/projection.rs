//! The recipient's copy of an accepted offer (`spec/contacts-v1.md` §7.4).
//!
//! Accepting an offer builds a **new, ordinary format-1 item** on the accepting device. [`project`]
//! writes its payload **only from an allowlist**: nothing the sender sent is copied except the
//! sanitised file names and sizes, and every identifier, key and time is the recipient's own.
//!
//! | Field | Value |
//! |---|---|
//! | `id` | the new item id, chosen by the recipient: never the offer id |
//! | `source_device` | the **accepting** device's own id |
//! | `created_at` | the local time of the import |
//! | `attachments[i]` | new `blob_id`, new `key` and `nonce_prefix`; `name` sanitised; `mime` from the fixed table by the sanitised extension; `size`; `thumbnail` only the one this device made (`ImportedFile::thumbnail`), never the sender's |
//! | `provenance` | `{"kind":"contact","space_id","offer_id","name":<petname>,"level","at"}` |
//! | `expires_at` | absent, unless the user chose to keep for `keep_secs`: then `now + keep_secs`, computed here |
//! | `title` | the message's title, sanitised (`sanitize_title`) |
//! | `text` | the message's text, sanitised (`sanitize_text`): `plain`, and `markdown` with `source_format: "markdown"` when the sender said so; never `html` |
//! | `url` | the message's link (`http` or `https`) |
//!
//! Dropped, never read as authority and never written: `secret`, `read_policy`, `expires_at`,
//! `source_device`, `audience`, `thumbnail`, `html`, `mime` and every unknown field. The reader of the manifest (`read_manifest`) does not even keep them, so this function
//! could not copy one if it tried: the item is not secret and has the default read policy.
//!
//! The result goes through the ordinary parser ([`Item`]), which keeps the payload bytes in
//! `raw_payload`: `provenance` is an additive field that format-1 readers preserve
//! (`format-v1.md` §5.4.4).

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde_json::json;
use zeroize::Zeroizing;

use crate::crypto::{format_uuid, parse_uuid, KEY_LEN, NONCE_PREFIX_LEN};
use crate::error::{CoreError, Result};
use crate::item::Item;

use super::names::{mime_for, sanitize_name};
use super::offer::OpenedOffer;
use super::statements::VerificationLevel;
use super::{JSON_INT_MAX, PETNAME_MAX_BYTES};
use crate::item::Thumbnail;

/// The new attachment of one file: what the recipient's device re-encrypted it under.
#[derive(Clone)]
pub struct ImportedFile {
    /// The new blob id (UUID) in the recipient's own space. Never the sender's.
    pub blob_id: String,
    /// The new file key `FK'`.
    pub key: Zeroizing<[u8; KEY_LEN]>,
    /// The new STREAM nonce prefix.
    pub nonce_prefix: [u8; NONCE_PREFIX_LEN],
    /// A thumbnail the **recipient's** device made from the decrypted file (§7.4). Never the
    /// sender's: a manifest carries none.
    pub thumbnail: Option<Thumbnail>,
}

/// Everything the recipient chooses for the new item (§7.4).
#[derive(Clone)]
pub struct LocalImport {
    /// Random UUID v4 chosen **by the recipient** at claim time (`crate::new_item_id`).
    pub new_item_id: String,
    /// The `device_id` of the **accepting** device.
    pub device_id: String,
    /// Local time of the import (milliseconds): `created_at`, and the base of the optional expiry.
    pub now_ms: u64,
    /// One per file of the manifest, in order.
    pub files: Vec<ImportedFile>,
    /// What the user calls the contact **at that time**.
    pub petname: String,
    /// The level of the link at that time.
    pub level: VerificationLevel,
    /// The user chose "keep for `keep_secs`" at acceptance: `expires_at = now + keep_secs`.
    pub apply_keep: bool,
}

/// Builds the recipient's new item from an opened offer (§7.4), through the allowlist.
///
/// The size of each attachment is the manifest's: it is the length the STREAM decryption
/// authenticates (the relay's blob size was checked against it, and the decryptor refuses any other
/// length), so a file that decrypts is exactly that long.
///
/// Errors (`invalid_input`): the new item id is not a canonical UUID or is the offer id, the number
/// of imported files differs from the manifest's, a new blob id is not a UUID, is repeated or is one
/// of the sender's, the device id or a time is out of range.
pub fn project(opened: &OpenedOffer, local: &LocalImport) -> Result<Item> {
    let offer_id = format_uuid(&opened.offer_id);
    let new_id = parse_uuid(&local.new_item_id, "new item id")?;
    if new_id == opened.offer_id {
        return Err(CoreError::input("the item id is never the offer id"));
    }
    if local.files.len() != opened.manifest.files.len() {
        return Err(CoreError::input("one imported file per file of the offer"));
    }
    if local.petname.len() > PETNAME_MAX_BYTES {
        return Err(CoreError::input("petname above 255 bytes"));
    }
    if local.now_ms > JSON_INT_MAX {
        return Err(CoreError::input("import time above 2^53 - 1"));
    }
    let mut seen = Vec::with_capacity(local.files.len());
    let mut attachments = Vec::with_capacity(local.files.len());
    for (sent, imported) in opened.manifest.files.iter().zip(&local.files) {
        let blob_id = parse_uuid(&imported.blob_id, "new blob id")?;
        // New and unique, and none of the sender's blob ids (not only the one at the same index).
        if opened.manifest.files.iter().any(|f| f.blob_id == blob_id) || seen.contains(&blob_id) {
            return Err(CoreError::input("a new blob id is new and unique"));
        }
        seen.push(blob_id);
        let name = sanitize_name(&sent.name);
        attachments.push(json!({
            "blob_id": imported.blob_id,
            "mime": mime_for(&name),
            "name": name,
            "size": sent.size,
            "key": B64.encode(*imported.key),
            "nonce_prefix": B64.encode(imported.nonce_prefix),
        }));
        if let (Some(t), Some(last)) = (&imported.thumbnail, attachments.last_mut()) {
            last["thumbnail"] = json!({ "mime": t.mime, "data": B64.encode(&t.data) });
        }
    }
    let mut item = json!({
        "id": local.new_item_id,
        "source_device": local.device_id,
        "created_at": local.now_ms,
        "attachments": attachments,
        "provenance": {
            "kind": "contact",
            "space_id": format_uuid(&opened.sender_space),
            "offer_id": offer_id,
            "name": local.petname,
            "level": local.level.provenance(),
            "at": local.now_ms,
        },
    });
    let m = &opened.manifest.message;
    if let Some(t) = &m.title {
        item["title"] = json!(t);
    }
    if let Some(t) = &m.text {
        item["text"] = if m.markdown {
            json!({"plain": t, "markdown": t, "source_format": "markdown"})
        } else {
            json!({"plain": t, "source_format": "plain"})
        };
    }
    if let Some(u) = &m.url {
        item["url"] = json!(u);
    }
    if let (true, Some(keep)) = (local.apply_keep, opened.manifest.keep_secs) {
        item["expires_at"] = json!(local.now_ms.saturating_add(keep.saturating_mul(1000)));
    }
    let json = Zeroizing::new(serde_json::to_vec(&item).map_err(|_| CoreError::Internal {
        reason: "json serialization failed".into(),
    })?);
    // The ordinary parser: it checks the ids, the device id and the keys, and keeps the payload.
    Item::from_json(&json, &local.new_item_id).map_err(|e| match e {
        CoreError::MalformedPayload { reason } => CoreError::input(format!("new item: {reason}")),
        other => other,
    })
}
