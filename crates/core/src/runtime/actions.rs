//! What the apps do: send, delete, read, pin, list (`spec/pin-contract.md`, Kotlin
//! `TomiCore`). Everything here is local first; the network follows through the outbox.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::contacts::provenance::provenance_of_item;
use crate::crypto::{new_blob_id, new_item_id};
use crate::envelope::seal_item;
use crate::error::{CoreError, Result};
use crate::format::{encrypted_attachment_len, PaddingLevel, CHUNK_CIPHERTEXT_SIZE, CHUNK_SIZE};
use crate::item::{Attachment, Item, ItemText, ReadPolicy, SourceFormat, Thumbnail};
use crate::keyring::SPACE_KEY_MAX_AGE_MS;
use crate::runtime::diagnostics::Domain;
use crate::runtime::engine::{
    jitter_i64, lock, revoked_for_list, set_key_unsettled, Active, BlobGate, Blocked, Crypto,
    Engine, SyncReport, FEATURE_PUSH_LISTED, SPACE_KEY_RETRY_KEY, SPACE_KEY_SINCE_KEY,
};
use crate::runtime::outbox::StepErr;
use crate::runtime::padding::{open_stream, pad_copy};
use crate::runtime::store::{
    cache_file_name, encrypted_file_name, BlobUpload, DeviceRow, DeviceState, FileRow, FileState,
    ItemOrigin, ItemRow, ItemStatus, NewOp, OpKind, SendStatus, CACHE_DIR,
};
use crate::runtime::transfer::LanSource;
use crate::runtime::transport::{ApiProblem, Limits, RelayError};
use crate::stream::{ChunkDecryptor, ChunkEncryptor};
use crate::{DevicePublic, UnreadableReason};

/// What became of one rotation.
enum RotationTry {
    Posted,
    /// Another member did it, or the device to revoke already was.
    NothingToDo,
    /// By the relay (`epoch_conflict`, `device_set_mismatch`...).
    Refused(Box<ApiProblem>),
}

// ---------------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------------

// The Debug impls of this file's content-carrying types never print content (title, text,
// url, file names, paths, thumbnails): a `{:?}` in a log must not leak a secret (AGENTS.md
// golden rule 3; same policy as `Item` in item.rs).

/// Text of a draft; `plain` is always required.
#[derive(Clone, PartialEq, Eq)]
pub struct DraftText {
    pub plain: String,
    pub html: Option<String>,
    pub markdown: Option<String>,
    pub source_format: SourceFormat,
}

impl std::fmt::Debug for DraftText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DraftText")
            .field("source_format", &self.source_format)
            .field("has_html", &self.html.is_some())
            .field("has_markdown", &self.markdown.is_some())
            .finish_non_exhaustive()
    }
}

/// A file staged by the app; the core reads it before `enqueue` returns.
#[derive(Clone, PartialEq, Eq)]
pub struct DraftAttachment {
    pub path: String,
    pub name: String,
    pub mime: String,
    pub thumbnail: Option<Thumbnail>,
}

impl std::fmt::Debug for DraftAttachment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DraftAttachment")
            .field("has_thumbnail", &self.thumbnail.is_some())
            .finish_non_exhaustive()
    }
}

/// What the UI hands over to send.
#[derive(Clone, PartialEq, Eq)]
pub struct OutgoingDraft {
    /// Item id chosen by the caller (UUID v4) so a retry is idempotent; generated if `None`.
    pub id: Option<String>,
    pub title: Option<String>,
    pub text: Option<DraftText>,
    pub url: Option<String>,
    pub attachments: Vec<DraftAttachment>,
    pub secret: bool,
    pub expires_at_ms: Option<i64>,
    pub read_policy: ReadPolicy,
}

impl std::fmt::Debug for OutgoingDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutgoingDraft")
            .field("id", &self.id)
            .field("has_title", &self.title.is_some())
            .field("has_text", &self.text.is_some())
            .field("has_url", &self.url.is_some())
            .field("attachments", &self.attachments.len())
            .field("secret", &self.secret)
            .field("expires_at_ms", &self.expires_at_ms)
            .field("read_policy", &self.read_policy)
            .finish()
    }
}

/// Longest time [`Engine::enqueue_held`] keeps an item away from the outbox.
pub const MAX_SEND_HOLD_MS: u32 = 60_000;

/// Start of the `invalid_input` reason of [`Engine::enqueue`] when the files of the draft do not
/// fit the limits the relay announced (`api-v1.md` §2.8): too many files, a file too large, or
/// too much in all. Stable, so that an app can tell it from the other refusals and say so; the
/// rest of the reason is for the logs. Nothing is queued or written then.
pub const TOO_LARGE_FOR_RELAY: &str = "too_large_for_relay";

fn too_large_for_relay(what: &str) -> CoreError {
    CoreError::input(format!("{TOO_LARGE_FOR_RELAY}: {what}"))
}

/// The files of a draft against the limits of the relay, from their sizes on the disk, before a
/// byte is encrypted: the number of files, each blob, and their sum.
fn check_files_fit(sizes: &[u64], limits: &Limits) -> Result<()> {
    if u64::try_from(sizes.len()).unwrap_or(u64::MAX) > limits.max_blobs_per_item {
        return Err(too_large_for_relay(
            "more files than the relay takes in one item",
        ));
    }
    let mut total = 0u64;
    for size in sizes {
        let wire = encrypted_attachment_len(*size);
        if wire > limits.max_blob_bytes {
            return Err(too_large_for_relay(
                "attachment larger than the relay limit",
            ));
        }
        total = total.saturating_add(wire);
    }
    if total > limits.max_item_blob_bytes {
        return Err(too_large_for_relay(
            "files larger in all than the relay limit",
        ));
    }
    Ok(())
}

/// Result of [`Engine::dispatch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchOutcome {
    /// The relay accepted the item.
    Sent,
    /// No network or a temporary relay error: retry later.
    RetryLater,
    /// The item no longer exists locally.
    NotFound,
    /// The relay refused it for good, or it expired before sending.
    Failed,
}

// ---------------------------------------------------------------------------
// Views
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, Eq)]
pub struct AttachmentView {
    /// Position of the attachment in the payload, stable for the life of the item: what
    /// [`Engine::attachment_path`] and [`Engine::delete_attachment`] take. It is the index in
    /// `attachments` as long as no attachment was removed; a removed one is not listed, so
    /// the following ones keep their slot.
    pub slot: u32,
    pub name: String,
    pub mime: String,
    pub size: u64,
    pub thumbnail: Option<Thumbnail>,
    /// Absolute path of the decrypted copy while it is in the cache (until the item goes
    /// away or [`Engine::purge_plaintext_cache`]). `None` otherwise: call
    /// [`Engine::attachment_path`], which decrypts the local encrypted copy on demand (or
    /// downloads it first).
    pub local_path: Option<String>,
    /// `false` when the file cannot be fetched any more (not transferred, purged).
    pub available: bool,
}

impl std::fmt::Debug for AttachmentView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AttachmentView")
            .field("slot", &self.slot)
            .field("size", &self.size)
            .field("has_thumbnail", &self.thumbnail.is_some())
            .field("has_local_path", &self.local_path.is_some())
            .field("available", &self.available)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub enum ItemContentView {
    Readable {
        title: Option<String>,
        text: Option<DraftText>,
        url: Option<String>,
        attachments: Vec<AttachmentView>,
        secret: bool,
    },
    Unreadable {
        reason: UnreadableReason,
    },
}

impl std::fmt::Debug for ItemContentView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ItemContentView::Readable {
                title,
                text,
                url,
                attachments,
                secret,
            } => f
                .debug_struct("Readable")
                .field("has_title", &title.is_some())
                .field("has_text", &text.is_some())
                .field("has_url", &url.is_some())
                .field("attachments", &attachments.len())
                .field("secret", secret)
                .finish(),
            ItemContentView::Unreadable { reason } => f
                .debug_struct("Unreadable")
                .field("reason", reason)
                .finish(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryState {
    Queued,
    Sent,
    Delivered,
    ExpiredBeforeDelivery,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryView {
    pub device_id: String,
    pub device_name: String,
    pub state: DeliveryState,
}

/// One item of the feed. A secret keeps its content here: the UI masks it until the user
/// reveals it (spec `format-v1.md` §5.4.5), and must never index or log it.
#[derive(Clone, PartialEq, Eq)]
pub struct ItemView {
    pub id: String,
    pub content: ItemContentView,
    pub source_device_id: String,
    pub source_device_name: String,
    pub created_at_ms: i64,
    pub expires_at_ms: Option<i64>,
    pub read_policy: ReadPolicy,
    pub read: bool,
    pub origin: ItemOrigin,
    pub send_status: Option<SendStatus>,
    pub deliveries: Vec<DeliveryView>,
    pub pinned: bool,
    /// Time of the decision to pin, null when not pinned.
    pub pinned_at_ms: Option<i64>,
    /// Archived on all devices (`spec/archive-contract.md`). Pin and archive are exclusive at
    /// display: a pinned item is never reported archived, even if both registers say so.
    pub archived: bool,
    /// Time of the decision to archive, null when not archived (or shown pinned).
    pub archived_at_ms: Option<i64>,
    /// The contact this item came from, when it was made by accepting an offer
    /// (`spec/contacts-v1.md` §7.4), hidden or not. `None` for every other item and for one this
    /// build cannot read. The name is the one the person gave the contact **when they accepted**.
    pub provenance: Option<crate::contacts::ItemProvenance>,
}

// `content` is masked by its own Debug; device names are metadata, not content. The provenance
// carries the name of a contact: only whether there is one is printed.
impl std::fmt::Debug for ItemView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ItemView")
            .field("id", &self.id)
            .field("content", &self.content)
            .field("source_device_id", &self.source_device_id)
            .field("created_at_ms", &self.created_at_ms)
            .field("expires_at_ms", &self.expires_at_ms)
            .field("read_policy", &self.read_policy)
            .field("read", &self.read)
            .field("origin", &self.origin)
            .field("send_status", &self.send_status)
            .field("deliveries", &self.deliveries.len())
            .field("pinned", &self.pinned)
            .field("pinned_at_ms", &self.pinned_at_ms)
            .field("archived", &self.archived)
            .field("archived_at_ms", &self.archived_at_ms)
            .field("has_provenance", &self.provenance.is_some())
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceView {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub state: DeviceState,
    pub last_seen_at_ms: Option<i64>,
    pub is_this_device: bool,
}

/// State of the space as the app shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpaceStatus {
    Active,
    Revoked,
    UpdateRequired,
    /// `NotFound`: the relay does not find the space or this device (`401` twice,
    /// `409 space_not_initialized`). Not a proof of anything: nothing is erased, the relay is
    /// asked again (`api-v1.md` §7.2, §7.9).
    NotFound,
    /// Blocked for another reason (format limited by another device).
    Blocked(String),
}

struct ViewContext {
    names: HashMap<String, String>,
    verified_peers: Vec<(String, String)>,
}

impl ViewContext {
    fn from_devices(devices: Vec<DeviceRow>, self_device_id: &str) -> Self {
        let mut names = HashMap::with_capacity(devices.len());
        let mut verified_peers = Vec::new();
        for d in devices {
            if d.device_id != self_device_id && d.state == DeviceState::Verified {
                verified_peers.push((d.device_id.clone(), d.name.clone()));
            }
            names.insert(d.device_id, d.name);
        }
        Self {
            names,
            verified_peers,
        }
    }
}

impl Engine {
    // -----------------------------------------------------------------------
    // Reading
    // -----------------------------------------------------------------------

    /// Feed, newest first. Items past their explicit expiration are not returned.
    pub fn list_items(&self) -> Result<Vec<ItemView>> {
        let now = self.clock.now_ms();
        let server_now = self.server_now_ms();
        self.read_crypto(|c, a| {
            self.store.read(|db| {
                let rows = db.non_expired_items(now)?;
                if rows.is_empty() {
                    return Ok(Vec::new());
                }
                let ctx = ViewContext::from_devices(db.devices()?, &a.device_id);
                let mut file_states = db.all_file_states()?;
                let mut receipts = db.all_delivered_receipts()?;
                let mut out = Vec::with_capacity(rows.len());
                for row in rows {
                    let files = file_states.remove(&row.item_id).unwrap_or_default();
                    let delivered = receipts.remove(&row.item_id);
                    out.push(self.view_of(
                        c,
                        a,
                        &ctx,
                        row,
                        &files,
                        delivered.as_ref(),
                        server_now,
                    )?);
                }
                Ok(out)
            })
        })
    }

    /// One item of the feed. Like [`list_items`](Self::list_items), an item past its explicit
    /// expiration is not returned, even while its erasure is still to come.
    pub fn get_item(&self, item_id: &str) -> Result<Option<ItemView>> {
        let now = self.clock.now_ms();
        let server_now = self.server_now_ms();
        self.read_crypto(|c, a| {
            self.store.read(|db| match db.item(item_id)? {
                Some(row) if row.payload_expires_at_ms.is_some_and(|t| now >= t) => Ok(None),
                Some(row) => {
                    let ctx = ViewContext::from_devices(db.devices()?, &a.device_id);
                    let files = if row.status == ItemStatus::Readable {
                        db.file_states(&row.item_id)?
                    } else {
                        Vec::new()
                    };
                    let delivered = if row.origin == ItemOrigin::Sent {
                        Some(db.delivered_receipt_devices(&row.item_id)?)
                    } else {
                        None
                    };
                    Ok(Some(self.view_of(
                        c,
                        a,
                        &ctx,
                        row,
                        &files,
                        delivered.as_ref(),
                        server_now,
                    )?))
                }
                None => Ok(None),
            })
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn view_of(
        &self,
        c: &Crypto,
        a: &Active,
        ctx: &ViewContext,
        row: ItemRow,
        files: &[(u32, FileState)],
        delivered_to: Option<&HashSet<String>>,
        server_now: i64,
    ) -> Result<ItemView> {
        let (content, expires_at_ms, read_policy, provenance) = match (row.status, &row.sealed) {
            (ItemStatus::Readable, Some(sealed)) => {
                let item = a.lsk.open_item(sealed, &row.item_id)?;
                let removed = item.removed_slots();
                let provenance = provenance_of_item(&item);
                let attachments = item
                    .attachments
                    .into_iter()
                    .enumerate()
                    .filter(|(i, _)| !removed.iter().any(|s| *s as usize == *i))
                    .map(|(i, att)| {
                        let f = files.iter().find(|(idx, _)| usize::try_from(*idx) == Ok(i));
                        let local = f
                            .filter(|(_, state)| *state == FileState::Done)
                            .map(|(idx, _)| {
                                self.store.file_path(&cache_file_name(&row.item_id, *idx))
                            })
                            .filter(|p| p.exists())
                            .map(|p| p.to_string_lossy().into_owned());
                        AttachmentView {
                            slot: u32::try_from(i).unwrap_or(u32::MAX),
                            name: att.name,
                            mime: att.mime,
                            size: att.size,
                            thumbnail: att.thumbnail,
                            local_path: local,
                            available: f.is_none_or(|(_, state)| *state != FileState::Unavailable),
                        }
                    })
                    .collect();
                (
                    ItemContentView::Readable {
                        title: item.title,
                        text: item.text.map(|t| DraftText {
                            plain: t.plain,
                            html: t.html,
                            markdown: t.markdown,
                            source_format: t.source_format,
                        }),
                        url: item.url,
                        attachments,
                        secret: item.secret,
                    },
                    item.expires_at_ms,
                    item.read_policy,
                    provenance,
                )
            }
            (ItemStatus::Unreadable(reason), _) => (
                ItemContentView::Unreadable { reason },
                None,
                ReadPolicy::UntilExpiry,
                None,
            ),
            _ => {
                return Err(CoreError::Storage {
                    reason: "readable item without local record".into(),
                })
            }
        };
        let deliveries = if row.origin == ItemOrigin::Sent {
            ctx.verified_peers
                .iter()
                .map(|(device_id, device_name)| {
                    let delivered = delivered_to.is_some_and(|set| set.contains(device_id));
                    let state = match row.send_status {
                        Some(SendStatus::Queued) | None => DeliveryState::Queued,
                        Some(SendStatus::Failed) => DeliveryState::Failed,
                        Some(SendStatus::ExpiredBeforeSend) => DeliveryState::ExpiredBeforeDelivery,
                        Some(SendStatus::Sent) if delivered => DeliveryState::Delivered,
                        Some(SendStatus::Sent)
                            if row.relay_expires_at_ms.is_some_and(|t| server_now > t) =>
                        {
                            DeliveryState::ExpiredBeforeDelivery
                        }
                        Some(SendStatus::Sent) => DeliveryState::Sent,
                    };
                    DeliveryView {
                        device_id: device_id.clone(),
                        device_name: device_name.clone(),
                        state,
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        let pin = c.pins.state(&row.item_id).filter(|p| p.pinned);
        // A pin wins over an archive when both are set (concurrent decisions, spec §8.9.3).
        let archive = c
            .archives
            .state(&row.item_id)
            .filter(|a| a.archived && pin.is_none());
        let source_device_name = ctx
            .names
            .get(&row.sender_device_id)
            .cloned()
            .unwrap_or_else(|| "Appareil".to_owned());
        Ok(ItemView {
            id: row.item_id,
            content,
            source_device_id: row.sender_device_id,
            source_device_name,
            created_at_ms: row.created_at_ms,
            expires_at_ms,
            read_policy,
            read: row.read,
            origin: row.origin,
            send_status: row.send_status,
            deliveries,
            pinned: pin.is_some(),
            pinned_at_ms: pin.map(|p| i64::try_from(p.at_ms).unwrap_or(i64::MAX)),
            archived: archive.is_some(),
            archived_at_ms: archive.map(|a| i64::try_from(a.at_ms).unwrap_or(i64::MAX)),
            provenance,
        })
    }

    pub fn list_devices(&self) -> Result<Vec<DeviceView>> {
        let me = self.device_id()?;
        self.store.read(|db| {
            Ok(db
                .devices()?
                .into_iter()
                .map(|d| DeviceView {
                    is_this_device: d.device_id == me,
                    id: d.device_id,
                    name: d.name,
                    platform: d.platform,
                    state: d.state,
                    last_seen_at_ms: d.last_seen_at_ms,
                })
                .collect())
        })
    }

    pub fn local_device(&self) -> Result<DeviceView> {
        let me = self.device_id()?;
        self.store
            .read(|db| db.device(&me))?
            .map(|d| DeviceView {
                is_this_device: true,
                id: d.device_id,
                name: d.name,
                platform: d.platform,
                state: d.state,
                last_seen_at_ms: d.last_seen_at_ms,
            })
            .ok_or_else(|| CoreError::Internal {
                reason: "local device missing".into(),
            })
    }

    pub fn space_status(&self) -> SpaceStatus {
        match self.blocked() {
            None => SpaceStatus::Active,
            Some(Blocked::NotFound) => SpaceStatus::NotFound,
            Some(Blocked::Revoked) => SpaceStatus::Revoked,
            Some(Blocked::UpdateRequired { .. }) => SpaceStatus::UpdateRequired,
            Some(other) => SpaceStatus::Blocked(format!("{other:?}")),
        }
    }

    // -----------------------------------------------------------------------
    // Sending
    // -----------------------------------------------------------------------

    /// Stores the draft in the feed as queued and in the outbox, ready to be sent by
    /// [`dispatch`](Self::dispatch) / [`sync`](Self::sync). Attachments are read and
    /// encrypted before returning; the encrypted file is both the upload and the sender's
    /// own copy at rest (no plain copy is kept, `format-v1.md` §7.2).
    /// Idempotent for a given `draft.id`.
    pub fn enqueue(&self, draft: OutgoingDraft) -> Result<String> {
        self.enqueue_held(draft, 0)
    }

    /// [`enqueue`](Self::enqueue) for an app that offers "Undo" for `hold_ms` after the send:
    /// until then the item leaves only through [`dispatch`](Self::dispatch), which the app
    /// calls when its window is over. A [`sync`](Self::sync) that happens meanwhile (the
    /// doorbell, a wake, another send) leaves it queued, so
    /// [`cancel_if_queued`](Self::cancel_if_queued) still finds it. Once the time has passed
    /// it is an ordinary queued item: an app that died before its dispatch loses nothing.
    /// Bounded by [`MAX_SEND_HOLD_MS`]: a wrong value must not keep an item on the device.
    pub fn enqueue_held(&self, draft: OutgoingDraft, hold_ms: u32) -> Result<String> {
        let hold_ms = i64::from(hold_ms.min(MAX_SEND_HOLD_MS));
        let a = self.active()?;
        let id = match &draft.id {
            Some(id) => id.clone(),
            None => new_item_id()?,
        };
        crate::crypto::parse_uuid(&id, "item id")?;
        if self
            .store
            .read(|db| Ok(db.item_exists(&id)? || db.is_tombstoned(&id)?))?
        {
            return Ok(id);
        }
        let limits = self.limits();
        // Refused here, before a byte is encrypted, rather than by the relay once every blob is
        // uploaded (the item would then only be marked failed). The limits are those the relay
        // announced: one configured lower is followed, one configured higher takes more.
        let sizes = draft
            .attachments
            .iter()
            .map(|d| Ok(std::fs::metadata(&d.path)?.len()))
            .collect::<Result<Vec<u64>>>()?;
        check_files_fit(&sizes, &limits)?;
        let now = self.clock.now_ms();
        let mut attachments = Vec::new();
        let mut staged: Vec<BlobUpload> = Vec::new();
        let cleanup = |staged: &[BlobUpload], store: &crate::runtime::store::Store| {
            for b in staged {
                let _ = std::fs::remove_file(store.file_path(&b.path));
            }
        };
        for (idx, d) in draft.attachments.iter().enumerate() {
            let idx = u32::try_from(idx).map_err(|_| CoreError::input("too many attachments"))?;
            match self.stage_attachment(&id, idx, d, limits.max_blob_bytes) {
                Ok((att, up)) => {
                    attachments.push(att);
                    staged.push(up);
                }
                Err(e) => {
                    cleanup(&staged, &self.store);
                    return Err(e);
                }
            }
        }
        // Again on what was encrypted: a file may have grown since it was measured.
        let total = staged.iter().map(|b| b.size).fold(0, u64::saturating_add);
        if total > limits.max_item_blob_bytes {
            cleanup(&staged, &self.store);
            return Err(too_large_for_relay(
                "files larger in all than the relay limit",
            ));
        }
        if let Err(e) = self.pad_staged(&mut attachments, &mut staged, &limits) {
            cleanup(&staged, &self.store);
            return Err(e);
        }
        let item = Item {
            id: id.clone(),
            source_device: a.device_id.clone(),
            created_at_ms: now,
            expires_at_ms: draft.expires_at_ms,
            read_policy: draft.read_policy,
            secret: draft.secret,
            title: draft.title.clone(),
            text: draft.text.as_ref().map(|t| ItemText {
                plain: t.plain.clone(),
                html: t.html.clone(),
                markdown: t.markdown.clone(),
                source_format: t.source_format,
            }),
            url: draft.url.clone(),
            attachments,
            raw_payload: None,
        };
        let result =
            self.store_queued_item(&item, &staged, limits.max_envelope_bytes, now, hold_ms);
        if let Err(e) = result {
            cleanup(&staged, &self.store);
            return Err(e);
        }
        self.notify();
        Ok(id)
    }

    /// Hides the exact size of the files of a new item from the relay (`format-v1.md` §6.7), as
    /// far as its limits allow: files that fit without padding always leave.
    fn pad_staged(
        &self,
        attachments: &mut [Attachment],
        staged: &mut [BlobUpload],
        limits: &Limits,
    ) -> Result<()> {
        let sizes: Vec<u64> = attachments.iter().map(|a| a.size).collect();
        let level =
            PaddingLevel::fitting(&sizes, limits.max_blob_bytes, limits.max_item_blob_bytes);
        for (att, up) in attachments.iter_mut().zip(staged) {
            att.blob_size = pad_copy(&self.store.file_path(&up.path), level.blob_len(att.size))?;
            up.size = att.blob_len();
        }
        Ok(())
    }

    /// Stores an item this device makes in the feed as queued, with its files (already staged,
    /// encrypted, under `files/`), and queues its `SendItem` operation and blob uploads, in one
    /// transaction. The item is sealed under the current space key here. The caller removes its
    /// staged files if this fails. Shared by [`enqueue`](Self::enqueue) and the import of an offer
    /// accepted from a contact (`runtime::contacts::accept`).
    pub(crate) fn store_queued_item(
        &self,
        item: &Item,
        staged: &[BlobUpload],
        max_envelope_bytes: u64,
        now: i64,
        // The undo window of `enqueue_held`; 0 for an item that may leave at once.
        hold_ms: i64,
    ) -> Result<()> {
        let id = item.id.clone();
        self.with_crypto(|c, db, a| {
            let envelope = seal_item(item, c.ring.current()?)?;
            if u64::try_from(envelope.len()).unwrap_or(u64::MAX) > max_envelope_bytes {
                return Err(CoreError::input("item too large for the relay"));
            }
            let blobs = staged
                .iter()
                .map(|b| crate::runtime::transport::BlobRef {
                    blob_id: b.blob_id.clone(),
                    size: b.size,
                })
                .collect();
            let mut row = ItemRow {
                item_id: id.clone(),
                seq: 0,
                origin: ItemOrigin::Sent,
                sender_device_id: a.device_id.clone(),
                created_at_ms: now,
                received_at_ms: now,
                relay_expires_at_ms: None,
                key_epoch: c.ring.current_epoch(),
                status: ItemStatus::Readable,
                sealed: None,
                raw_envelope: None,
                payload_expires_at_ms: None,
                secret: false,
                read_policy: "until_expiry".into(),
                read: true,
                kept: false,
                blobs,
                ring: false,
                send_status: Some(SendStatus::Queued),
            };
            crate::runtime::engine::fill_readable(&mut row, item, a)?;
            db.put_item(&row)?;
            for (idx, (att, b)) in item.attachments.iter().zip(staged).enumerate() {
                db.put_file(&FileRow {
                    item_id: id.clone(),
                    idx: u32::try_from(idx).map_err(|_| CoreError::input("attachments"))?,
                    blob_id: Some(att.blob_id.clone()),
                    size: att.size,
                    // The key is the one of the sealed payload.
                    key: None,
                    nonce_prefix: None,
                    blob_size: None,
                    state: FileState::Done,
                    path: Some(b.path.clone()),
                })?;
            }
            let mut op = NewOp::new(OpKind::SendItem);
            op.item_id = Some(id.clone());
            op.payload = Some(envelope);
            if hold_ms > 0 {
                // Counted from here, not from `now`: encrypting the attachments took time, and
                // the window of the app starts when this call returns.
                op.not_before_ms = self.clock.now_ms().saturating_add(hold_ms);
            }
            let op_id = db.enqueue_op(&op, now)?;
            for b in staged {
                db.put_blob_upload("op", &op_id.to_string(), b)?;
            }
            Ok(())
        })
    }

    /// Encrypts `d.path` into the item's encrypted copy at rest, which is also the blob to
    /// upload (the plaintext is only ever in memory, one chunk at a time).
    fn stage_attachment(
        &self,
        item_id: &str,
        idx: u32,
        d: &DraftAttachment,
        max_blob_bytes: u64,
    ) -> Result<(Attachment, BlobUpload)> {
        let enc = ChunkEncryptor::new(item_id, idx)?;
        let blob_id = new_blob_id()?;
        let rel = encrypted_file_name(item_id, idx);
        let dest = self.store.file_path(&rel);
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut src = std::fs::File::open(&d.path)?;
        // Refuse before encrypting: a huge file must not be written to disk first and refused
        // afterwards. The check on the real size below stays (the file can still grow).
        if encrypted_attachment_len(src.metadata()?.len()) > max_blob_bytes {
            return Err(too_large_for_relay(
                "attachment larger than the relay limit",
            ));
        }
        let mut out = std::fs::File::create(&dest)?;
        let mut buf = zeroize::Zeroizing::new(vec![0u8; CHUNK_SIZE]);
        let written: Result<crate::stream::FinalizedAttachment> = (|| {
            let mut read_total: u64 = 0;
            loop {
                let n = read_full(&mut src, &mut buf)?;
                if n == 0 {
                    break;
                }
                // The file grew since the check above: stop at once, do not encrypt it all.
                read_total += n as u64;
                if encrypted_attachment_len(read_total) > max_blob_bytes {
                    return Err(too_large_for_relay(
                        "attachment larger than the relay limit",
                    ));
                }
                out.write_all(&enc.update(&buf[..n])?)?;
            }
            let fin = enc.finalize()?;
            out.write_all(&fin.ciphertext)?;
            out.sync_all()?;
            Ok(fin)
        })();
        let fin = match written {
            Ok(f) => f,
            Err(e) => {
                drop(out);
                let _ = std::fs::remove_file(&dest);
                return Err(e);
            }
        };
        let size = fin.size;
        let ct_len = encrypted_attachment_len(size);
        if ct_len > max_blob_bytes {
            drop(out);
            let _ = std::fs::remove_file(&dest);
            return Err(too_large_for_relay(
                "attachment larger than the relay limit",
            ));
        }
        Ok((
            Attachment {
                blob_id: blob_id.clone(),
                name: d.name.clone(),
                mime: d.mime.clone(),
                size,
                file_key: fin.file_key.to_vec(),
                nonce_prefix: fin.nonce_prefix,
                thumbnail: d.thumbnail.clone(),
                blob_size: None,
            },
            BlobUpload {
                blob_id,
                size: ct_len,
                path: rel,
            },
        ))
    }

    /// Tries to send one queued item now. Safe to repeat.
    pub fn dispatch(&self, item_id: &str) -> Result<DispatchOutcome> {
        for _round in 0..2 {
            // Not under a key the others may not hold (`api-v1.md` §7.5.1).
            if self.space_key_unsettled()? {
                match self.sync_to_send()? {
                    Some(r) if !r.offline && !r.already_running => {}
                    _ => return Ok(DispatchOutcome::RetryLater),
                }
            }
            {
                let _serial = self.serial(&self.dispatch_lock);
                let op = self
                    .store
                    .read(|db| db.ops_for_item(item_id))?
                    .into_iter()
                    .find(|o| o.kind == OpKind::SendItem);
                let Some(op) = op else {
                    return Ok(match self.store.read(|db| db.item(item_id))? {
                        Some(row) if row.origin == ItemOrigin::Sent => match row.send_status {
                            Some(SendStatus::Failed | SendStatus::ExpiredBeforeSend) => {
                                DispatchOutcome::Failed
                            }
                            _ => DispatchOutcome::Sent,
                        },
                        _ => DispatchOutcome::NotFound,
                    });
                };
                match self.ensure_session() {
                    Ok(()) => {}
                    Err(CoreError::Network { .. }) => return Ok(DispatchOutcome::RetryLater),
                    Err(CoreError::Relay { status, .. }) if status >= 500 || status == 429 => {
                        return Ok(DispatchOutcome::RetryLater)
                    }
                    Err(e) => return Err(e),
                }
                self.settle(&op)?;
            }
            if self
                .dirty_again
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                // Stale epoch: catch up with the log (rotation), then try once more.
                if self.sync_to_send()?.is_none() {
                    return Ok(DispatchOutcome::RetryLater);
                }
                continue;
            }
            break;
        }
        Ok(match self.store.read(|db| db.item(item_id))? {
            None => DispatchOutcome::NotFound,
            Some(row) => match row.send_status {
                Some(SendStatus::Sent) => DispatchOutcome::Sent,
                Some(SendStatus::Failed | SendStatus::ExpiredBeforeSend) => DispatchOutcome::Failed,
                _ => DispatchOutcome::RetryLater,
            },
        })
    }

    /// [`sync`](Self::sync) before an item is sent. `None`: the relay cannot answer now (`429`, `5xx`),
    /// the item stays queued.
    fn sync_to_send(&self) -> Result<Option<SyncReport>> {
        match self.sync() {
            Ok(r) => Ok(Some(r)),
            Err(CoreError::Relay { status, .. }) if status >= 500 || status == 429 => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Cancels an item that has not left the device (the "Undo" of the send banner). Atomic
    /// with [`dispatch`](Self::dispatch): never erases an item the relay already accepted.
    pub fn cancel_if_queued(&self, item_id: &str) -> Result<bool> {
        let _serial = self.serial(&self.dispatch_lock);
        let Some(row) = self.store.read(|db| db.item(item_id))? else {
            return Ok(false);
        };
        let has_op = self
            .store
            .read(|db| db.ops_for_item(item_id))?
            .iter()
            .any(|o| o.kind == OpKind::SendItem);
        if row.send_status != Some(SendStatus::Queued) || !has_op {
            return Ok(false);
        }
        self.remove_item_locally(item_id, false)?;
        self.notify();
        Ok(true)
    }

    // -----------------------------------------------------------------------
    // Deleting and reading
    // -----------------------------------------------------------------------

    /// Removes the item from this device only (a queued item is cancelled).
    pub fn delete_local(&self, item_id: &str) -> Result<()> {
        let _serial = self.serial(&self.dispatch_lock);
        self.remove_item_locally(item_id, true)?;
        self.notify();
        Ok(())
    }

    /// Deletes the local copy, its queued operations and staged blobs, its pin and archive;
    /// remembers the id so a replayed event does not bring it back.
    fn remove_item_locally(&self, item_id: &str, release_on_relay: bool) -> Result<()> {
        let now = self.clock.now_ms();
        let (files, staged) = self.with_crypto(|c, db, _a| {
            Self::remove_item_rows(c, db, item_id, release_on_relay, now)
        })?;
        self.erase_removed_files(files, staged);
        Ok(())
    }

    /// The database part of a local removal, inside the caller's transaction. Returns the
    /// files of the item and its staged blobs, for
    /// [`erase_removed_files`](Self::erase_removed_files) after the commit.
    pub(crate) fn remove_item_rows(
        c: &mut Crypto,
        db: &crate::runtime::store::Db<'_>,
        item_id: &str,
        release_on_relay: bool,
        now: i64,
    ) -> Result<(Vec<String>, Vec<BlobUpload>)> {
        let row = db.item(item_id)?;
        let mut staged = Vec::new();
        for op in db.ops_for_item(item_id)? {
            staged.extend(db.blob_uploads("op", &op.op_id.to_string())?);
            db.delete_blob_uploads("op", &op.op_id.to_string())?;
        }
        db.delete_ops_for_item(item_id)?;
        let files = db.delete_item(item_id)?;
        db.put_tombstone(item_id, now, false, now)?;
        c.pins.forget(item_id);
        db.delete_pin(item_id)?;
        c.archives.forget(item_id);
        db.delete_archive(item_id)?;
        c.reads.forget(item_id);
        db.delete_read(item_id)?;
        if let Some(row) = row {
            if release_on_relay && row.origin == ItemOrigin::Received {
                let mut op = NewOp::new(OpKind::Ack);
                op.item_id = Some(item_id.to_owned());
                op.flag = true;
                db.enqueue_op(&op, now)?;
            }
        }
        Ok((files, staged))
    }

    /// Erases from the disk (and the relay, for blobs already uploaded) what
    /// [`remove_item_rows`](Self::remove_item_rows) returned.
    pub(crate) fn erase_removed_files(&self, files: Vec<String>, staged: Vec<BlobUpload>) {
        for p in files {
            let _ = std::fs::remove_file(self.store.file_path(&p));
        }
        for b in staged {
            let _ = self.transport.delete_blob(&b.blob_id);
            let _ = std::fs::remove_file(self.store.file_path(&b.path));
        }
        self.store.truncate_wal_if_due(true);
    }

    /// Deletes everywhere: signed tombstone, local erasure now, relay purge and erasure on
    /// the other devices when the operation reaches the relay (replayed until it does).
    pub fn delete_everywhere(&self, item_id: &str) -> Result<()> {
        let _serial = self.serial(&self.dispatch_lock);
        let queued = self
            .store
            .read(|db| db.item(item_id))?
            .is_some_and(|r| r.send_status == Some(SendStatus::Queued));
        if queued {
            // Never left the device: a local removal is enough.
            self.remove_item_locally(item_id, false)?;
            self.notify();
            return Ok(());
        }
        let now = self.clock.now_ms();
        let staged = self.with_crypto(|c, db, a| {
            let t = a.keys.sign_tombstone(
                &a.space_id,
                item_id,
                u64::try_from(now).unwrap_or(0),
                crate::DeletionScope::Everywhere,
            )?;
            let files = Self::erase_item_everywhere(c, db, item_id, now)?;
            let mut op = NewOp::new(OpKind::Tombstone);
            op.item_id = Some(item_id.to_owned());
            op.payload = Some(t.to_bytes()?);
            db.enqueue_op(&op, now)?;
            Ok(files)
        })?;
        for p in staged {
            let _ = std::fs::remove_file(self.store.file_path(&p));
        }
        self.store.truncate_wal_if_due(true);
        self.notify();
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Read state (spec/read-contract.md)
    // -----------------------------------------------------------------------

    /// Marks the item read **on all devices** (`format-v1.md` §8.11): the space belongs to one
    /// person, what they have seen on one device is read on the others. Idempotent; unknown
    /// id: no effect; immediate local effect; the decision leaves through the outbox as an
    /// encrypted item state, so the network never fails it and the relay never learns it.
    ///
    /// It only marks: no acknowledgement, no release, no download, and it **never consumes**
    /// an "after first read" item, which it leaves untouched (the explicit act is
    /// [`consume`](Self::consume)). Does nothing for an unreadable item (nothing was read).
    /// Errors as [`pin`](Self::pin).
    pub fn mark_read(&self, item_id: &str) -> Result<()> {
        self.set_read(&[item_id], true, false)
    }

    /// The items merely stayed on screen: [`mark_read_many`](Self::mark_read_many), except
    /// that an item the person **marked unread** is left unread. Being displayed again must
    /// not undo that decision, on this device or on another: only a deliberate act does
    /// ([`mark_read`](Self::mark_read), [`consume`](Self::consume)).
    pub fn mark_seen(&self, item_ids: &[String]) -> Result<()> {
        self.set_read(item_ids, true, true)
    }

    /// Marks the item unread again on all devices. Same guarantees as
    /// [`mark_read`](Self::mark_read); also for an item this device sent.
    pub fn mark_unread(&self, item_id: &str) -> Result<()> {
        self.set_read(&[item_id], false, false)
    }

    /// [`mark_read`](Self::mark_read) for several items at once ("mark all as read", a screen
    /// of cards): one decision, hence one event, for every [`READ_MAX_ITEMS`] of them.
    ///
    /// [`READ_MAX_ITEMS`]: crate::READ_MAX_ITEMS
    pub fn mark_read_many(&self, item_ids: &[String]) -> Result<()> {
        self.set_read(item_ids, true, false)
    }

    /// The person opened, revealed, copied or shared the content: the explicit act of
    /// reading. An "after first read" item received from another device is consumed (erased
    /// everywhere, [`delete_everywhere`](Self::delete_everywhere)); any other item is marked
    /// read ([`mark_read`](Self::mark_read)). Does nothing for an unreadable item, nor for an
    /// "after first read" item this device sent (its author looking at it is not the reading
    /// it waits for).
    pub fn consume(&self, item_id: &str) -> Result<()> {
        let Some(meta) = self.store.read(|db| db.item_read_meta(item_id))? else {
            return Ok(());
        };
        if meta.status != ItemStatus::Readable {
            return Ok(());
        }
        if meta.after_first_read {
            if meta.origin == ItemOrigin::Sent {
                return Ok(());
            }
            return self.delete_everywhere(item_id);
        }
        if meta.read {
            return self.read_crypto(|_, _| Ok(()));
        }
        self.mark_read(item_id)
    }

    /// Signs, applies and queues the decision for the items of `item_ids` whose shown state is
    /// not `read` yet. Skipped: an unknown id, an unreadable item, an "after first read" item
    /// (it is never "read" while it exists) and, when the items were only `seen`, an item that
    /// a decision made unread.
    fn set_read<S: AsRef<str>>(&self, item_ids: &[S], read: bool, seen: bool) -> Result<()> {
        if item_ids.is_empty() {
            return self.read_crypto(|_, _| Ok(()));
        }
        let now = self.clock.now_ms();
        let changed = self.with_crypto_if(
            |c, db, _a| {
                let mut dedup =
                    (item_ids.len() > 1).then(|| HashSet::with_capacity(item_ids.len()));
                let mut ids = Vec::new();
                for raw in item_ids {
                    let id = raw.as_ref();
                    if let Some(set) = dedup.as_mut() {
                        if !set.insert(id) {
                            continue;
                        }
                    }
                    if seen && c.reads.state(id).is_some_and(|s| !s.read) {
                        continue;
                    }
                    let Some(meta) = db.item_read_meta(id)? else {
                        continue;
                    };
                    if meta.status == ItemStatus::Readable
                        && !meta.after_first_read
                        && meta.read != read
                    {
                        ids.push(id.to_owned());
                    }
                }
                Ok((!ids.is_empty()).then_some(ids))
            },
            |ids, c, db, a| {
                for lot in ids.chunks(crate::READ_MAX_ITEMS) {
                    Self::queue_read(c, db, a, lot, read, now)?;
                }
                Ok(())
            },
        )?;
        if changed.is_some() {
            self.notify();
        }
        Ok(())
    }

    /// Signs one read decision for `item_ids` (at most [`crate::READ_MAX_ITEMS`], whatever
    /// they show now), applies it locally and queues it.
    pub(crate) fn queue_read<S: AsRef<str>>(
        c: &mut Crypto,
        db: &crate::runtime::store::Db<'_>,
        a: &Active,
        item_ids: &[S],
        read: bool,
        now: i64,
    ) -> Result<()> {
        let out = c.reads.set_read_with_wire(
            &a.keys,
            &c.trust,
            c.ring.current()?,
            item_ids,
            read,
            u64::try_from(now).unwrap_or(0),
        )?;
        let Some((out, wire)) = out else {
            return Ok(());
        };
        if let crate::StateStatement::Read(s) = &out.statement {
            db.put_reads(&s.item_ids, s.state())?;
        }
        // Not attached to an item: it is about several, and erasing one of them must not
        // drop the decision for the others (a receiver ignores a deleted item).
        Self::enqueue_item_state_wire(db, None, out, wire, now)
    }

    // -----------------------------------------------------------------------
    // Pin (spec/pin-contract.md)
    // -----------------------------------------------------------------------

    /// Pins the item on all devices. Idempotent; unknown id: no effect; immediate local
    /// effect; the decision leaves through the outbox, so the network never fails it.
    /// Errors (`spec/pin-contract.md` §2): storage, `InvalidInput` (device not
    /// provisioned) and the refusal to sign (`malformed_statement` for a time beyond
    /// 2^53 - 1 ms, this device no longer a trusted signer).
    pub fn pin(&self, item_id: &str) -> Result<()> {
        self.set_pinned(item_id, true)
    }

    pub fn unpin(&self, item_id: &str) -> Result<()> {
        self.set_pinned(item_id, false)
    }

    fn set_pinned(&self, item_id: &str, pinned: bool) -> Result<()> {
        let now = self.clock.now_ms();
        let changed = self.with_crypto(|c, db, a| {
            if !db.item_exists(item_id)? {
                return Ok(false);
            }
            // Pin and archive are exclusive: pinning an archived item unarchives it first
            // (`spec/archive-contract.md` §2). Both decisions commit together.
            let mut changed = false;
            if pinned {
                changed |= Self::queue_archive(c, db, a, item_id, false, now)?;
            }
            changed |= Self::queue_pin(c, db, a, item_id, pinned, now)?;
            Ok(changed)
        })?;
        if changed {
            self.notify();
        }
        Ok(())
    }

    /// Signs a pin decision, applies it locally and queues it. `false` if already in state.
    pub(crate) fn queue_pin(
        c: &mut Crypto,
        db: &crate::runtime::store::Db<'_>,
        a: &Active,
        item_id: &str,
        pinned: bool,
        now: i64,
    ) -> Result<bool> {
        let out = c.pins.set_pinned(
            &a.keys,
            &c.trust,
            c.ring.current()?,
            item_id,
            pinned,
            u64::try_from(now).unwrap_or(0),
        )?;
        let Some(out) = out else {
            return Ok(false);
        };
        if let Some(s) = c.pins.state(item_id) {
            db.put_pin(item_id, s)?;
        }
        Self::enqueue_item_state(db, Some(item_id), out, now)?;
        Ok(true)
    }

    fn enqueue_item_state(
        db: &crate::runtime::store::Db<'_>,
        item_id: Option<&str>,
        out: crate::OutgoingItemState,
        now: i64,
    ) -> Result<()> {
        let wire = crate::ItemStateWire::wire_bytes(&out.statement)?;
        Self::enqueue_item_state_wire(db, item_id, out, wire, now)
    }

    fn enqueue_item_state_wire(
        db: &crate::runtime::store::Db<'_>,
        item_id: Option<&str>,
        out: crate::OutgoingItemState,
        wire: Vec<u8>,
        now: i64,
    ) -> Result<()> {
        let mut op = NewOp::new(OpKind::ItemState);
        op.item_id = item_id.map(str::to_owned);
        op.event_id = Some(out.event_id);
        op.payload = Some(out.envelope);
        op.aux = Some(wire);
        db.enqueue_op(&op, now)?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Archive (spec/archive-contract.md)
    // -----------------------------------------------------------------------

    /// Archives the item on all devices: it leaves "Recents" and stays readable in
    /// "Archives". Idempotent; unknown id: no effect; immediate local effect; the decision
    /// leaves through the outbox, so the network never fails it.
    ///
    /// Archiving **never** marks the item read, never queues an ack / read / release and
    /// downloads nothing (so a "read once" secret is never consumed by it), and changes
    /// neither the relay purge nor an expiration. A pinned item is unpinned first (an
    /// unpin, then the archive; one local transaction). Errors as [`pin`](Self::pin).
    pub fn archive(&self, item_id: &str) -> Result<()> {
        self.set_archived(item_id, true)
    }

    pub fn unarchive(&self, item_id: &str) -> Result<()> {
        self.set_archived(item_id, false)
    }

    fn set_archived(&self, item_id: &str, archived: bool) -> Result<()> {
        let now = self.clock.now_ms();
        let changed = self.with_crypto(|c, db, a| {
            if !db.item_exists(item_id)? {
                return Ok(false);
            }
            let mut changed = false;
            if archived {
                changed |= Self::queue_pin(c, db, a, item_id, false, now)?;
            }
            changed |= Self::queue_archive(c, db, a, item_id, archived, now)?;
            Ok(changed)
        })?;
        if changed {
            self.notify();
        }
        Ok(())
    }

    /// Signs an archive decision, applies it locally and queues it. `false` if already in
    /// state.
    fn queue_archive(
        c: &mut Crypto,
        db: &crate::runtime::store::Db<'_>,
        a: &Active,
        item_id: &str,
        archived: bool,
        now: i64,
    ) -> Result<bool> {
        let out = c.archives.set_archived(
            &a.keys,
            &c.trust,
            c.ring.current()?,
            item_id,
            archived,
            u64::try_from(now).unwrap_or(0),
        )?;
        let Some(out) = out else {
            return Ok(false);
        };
        if let Some(s) = c.archives.state(item_id) {
            db.put_archive(item_id, s)?;
        }
        Self::enqueue_item_state(db, Some(item_id), out, now)?;
        Ok(true)
    }

    // -----------------------------------------------------------------------
    // Devices
    // -----------------------------------------------------------------------

    /// Renames a device on the relay and locally (needs the network).
    pub fn rename_device(&self, device_id: &str, name: &str) -> Result<()> {
        let a = self.active()?;
        self.ensure_session()?;
        self.authed(|| self.transport.rename_device(device_id, name))?;
        // Erased while the request was in flight: nothing is written into the emptied store.
        self.live_tx(&a, |db| db.set_device_name(device_id, name))?;
        self.notify();
        Ok(())
    }

    /// Registers the push token of this device with the relay (`PUT /v1/me/push`), so that it is
    /// woken when something arrives while no doorbell is open. `provider` is the push service
    /// (`"fcm"`, `"unifiedpush"` with the endpoint URL as the token, `"apns"`, `"apns-sandbox"`).
    /// Needs the network and a space; nothing is kept
    /// locally (the app gives the token again when it changes, and at each start).
    pub fn register_push(&self, provider: &str, token: &str) -> Result<()> {
        self.active()?;
        self.ensure_session()?;
        self.authed(|| self.transport.register_push(provider, token))?;
        Ok(())
    }

    /// The push services the relay says it can send through (`api-v1.md` §4.2: `push_fcm`, `push_apns`, `push_unifiedpush`, with
    /// `push_listed` saying that the list is complete), as read at the last session: `["unifiedpush"]`, `[]`, ...
    ///
    /// `None` when that is not known: no session yet, or a relay older than the announcement (which may well serve a service without
    /// saying so). The apps then behave as before and register; with `Some`, an app offers push only through a service in the list.
    pub fn relay_push_services(&self) -> Option<Vec<String>> {
        let features = self.relay_features().ok().flatten()?;
        if !features.iter().any(|f| f == FEATURE_PUSH_LISTED) {
            return None;
        }
        Some(
            features
                .iter()
                .filter(|f| *f != FEATURE_PUSH_LISTED)
                .filter_map(|f| f.strip_prefix("push_"))
                .map(str::to_owned)
                .collect(),
        )
    }

    /// Takes the push registration of this device back (`DELETE /v1/me/push`).
    pub fn unregister_push(&self) -> Result<()> {
        self.active()?;
        self.ensure_session()?;
        self.authed(|| self.transport.unregister_push())?;
        Ok(())
    }

    /// Revokes `target` and rotates the space key (`api-v1.md` §7.6). Needs the network.
    pub fn revoke_device(&self, target: &str) -> Result<()> {
        let _rotating = RotatingGuard::take(self);
        self.rotate_revoking(Some(target), None).map(|_| ())
    }

    /// Rotation after a revocation by the relay (`self` / `admin`), if still required. The
    /// engine runs it by itself when it is due ([`sync`](Self::sync), doorbell loop); kept for
    /// the apps that still call it.
    pub fn maybe_rotate(&self) -> Result<bool> {
        let _rotating = RotatingGuard::take(self);
        self.maybe_rotate_now()
    }

    fn maybe_rotate_now(&self) -> Result<bool> {
        self.ensure_session()?;
        let space = self.authed(|| self.transport.space())?;
        if !space.rotation_required {
            // Another member did it.
            self.rotation_settled();
            return Ok(false);
        }
        // `false`: another member rotated first while this one was trying; nothing is left to do.
        let posted = self.rotate_revoking(None, None)?;
        self.rotation_settled();
        Ok(posted)
    }

    /// No rotation is required any more: the flag and the due date are cleared.
    fn rotation_settled(&self) {
        if let Ok(mut f) = lock(&self.flags) {
            f.rotation_required = false;
            f.rotation_due_at_ms = None;
            f.rotation_failures = 0;
        }
        self.set_rotation_stalled(false);
    }

    /// The automatic rotation (`api-v1.md` §7.6), when it is due: called at the end of every
    /// [`sync`](Self::sync) and from the doorbell loop. Nothing on a device that is not
    /// provisioned, blocked (revoked, not found, update required), with a departure pending,
    /// or when a rotation already runs.
    pub(crate) fn run_due_rotation(&self) {
        let now = self.clock.now_ms();
        let due = match lock(&self.flags) {
            Ok(f) => {
                f.rotation_required
                    && f.blocked.is_none()
                    && f.rotation_due_at_ms.is_some_and(|t| now > t)
            }
            Err(_) => false,
        };
        if !due {
            return self.run_periodic_rotation(now);
        }
        if !self.is_provisioned() || self.departure_pending() {
            return;
        }
        let Some(_rotating) = RotatingGuard::try_take(self) else {
            return;
        };
        match self.maybe_rotate_now() {
            Ok(_) => {}
            Err(CoreError::Relay { code, .. }) if code == "device_set_mismatch" => {
                // A member the trust store does not know: never sealed for (§7.6). Try again in
                // an hour.
                // The alert of §7.6: a persisted flag (`rotation_stalled`, cleared by the next
                // rotation that succeeds or that another member applies) the apps show as a
                // banner, since until then the revoked device may still hold the space key.
                self.set_rotation_stalled(true);
                self.note(Domain::Rotation, "stalled");
                if let Ok(mut f) = lock(&self.flags) {
                    f.rotation_due_at_ms = Some(now.saturating_add(3_600_000));
                }
                self.notify();
            }
            Err(e) => {
                self.note(Domain::Rotation, self.failure_code(&e));
                if let Ok(mut f) = lock(&self.flags) {
                    f.rotation_failures = f.rotation_failures.saturating_add(1);
                    let ceiling = (30_000i64 << f.rotation_failures.min(5)).min(900_000);
                    f.rotation_due_at_ms = Some(now.saturating_add(jitter_i64(ceiling)));
                }
            }
        }
    }

    /// The periodic rotation (`api-v1.md` §7.6.1): replaces a space key this device has held for
    /// more than [`SPACE_KEY_MAX_AGE_MS`], with nobody to revoke. Same conditions as the rotation
    /// after a revocation, which goes first when one is owed. A failure is never shown: no device
    /// was removed, so nobody who should not have the key holds it.
    fn run_periodic_rotation(&self, now: i64) {
        const HOUR_MS: i64 = 3_600_000;
        const DAY_MS: i64 = 24 * HOUR_MS;
        let look = lock(&self.flags).is_ok_and(|f| {
            // A check planned more than a day ahead comes from a clock that was set back since.
            let wait = f.key_age_check_at_ms.saturating_sub(now);
            !f.rotation_required && f.blocked.is_none() && (wait <= 0 || wait > DAY_MS)
        });
        if !look || !self.is_provisioned() || self.departure_pending() {
            return;
        }
        // The space moved to another relay and the user has not answered yet: a new key made
        // here would not be the one of that epoch over there (§7.10).
        if self.waiting_migration().is_ok_and(|m| m.is_some()) {
            return;
        }
        let Some(_rotating) = RotatingGuard::try_take(self) else {
            return;
        };
        if let Ok(Some(epoch)) = self.aged_space_key(now) {
            let wait = match self.rotate_revoking(None, Some(epoch)) {
                Ok(_) => None,
                // A member this device does not know (yet): never sealed for (§7.6).
                Err(CoreError::Relay { code, .. }) if code == "device_set_mismatch" => Some(DAY_MS),
                Err(_) => Some(HOUR_MS),
            };
            // Stored: on a phone each notification may start a new process.
            let _ = self.store.tx(|db| match wait {
                Some(ms) => db.meta_set(
                    SPACE_KEY_RETRY_KEY,
                    now.saturating_add(ms).to_string().as_bytes(),
                ),
                None => db.meta_delete(SPACE_KEY_RETRY_KEY),
            });
        }
        if let Ok(mut f) = lock(&self.flags) {
            f.key_age_check_at_ms = now.saturating_add(HOUR_MS);
        }
    }

    /// Replaces the current key now, whatever its age. Returns whether this device did it.
    #[cfg(test)]
    pub(crate) fn rotate_for_test(&self) -> bool {
        let epoch = self.read_crypto(|c, _| Ok(c.ring.current_epoch())).unwrap();
        self.rotate_revoking(None, Some(epoch)).unwrap()
    }

    /// The current epoch, if this device has held its key for long enough to replace it and is not
    /// waiting after a failure. The age is counted on this device only (the relay has no say in
    /// it) and starts at the first look at a new epoch. Each device adds its own fixed delay of 0
    /// to 24 h, so that the members of a space do not all rotate at once.
    fn aged_space_key(&self, now: i64) -> Result<Option<u32>> {
        let epoch = self.read_crypto(|c, _| c.ring.current().map(crate::SpaceKey::epoch))?;
        let since = self
            .store
            .read(|db| db.meta_get_string(SPACE_KEY_SINCE_KEY))?
            .and_then(|s| {
                let (e, at) = s.split_once(':')?;
                Some((e.parse::<u32>().ok()?, at.parse::<i64>().ok()?))
            });
        match since {
            Some((e, at)) if e == epoch && at <= now => {
                let id = &self.active()?.device_id;
                let spread = id
                    .get(..8)
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .map_or(0, |n| i64::from(n % 86_400_000));
                let due = at.saturating_add(SPACE_KEY_MAX_AGE_MS + spread);
                if now < due {
                    return Ok(None);
                }
                let retry_at = self
                    .store
                    .read(|db| db.meta_get_string(SPACE_KEY_RETRY_KEY))?
                    .and_then(|s| s.parse::<i64>().ok())
                    .unwrap_or(0);
                // More than a day ahead: the clock was set back since.
                let wait = retry_at.saturating_sub(now);
                Ok((wait <= 0 || wait > 86_400_000).then_some(epoch))
            }
            // A new epoch, or a date in the future (the clock was set back): count from now.
            _ => {
                self.store.tx(|db| {
                    db.meta_set(SPACE_KEY_SINCE_KEY, format!("{epoch}:{now}").as_bytes())
                })?;
                Ok(None)
            }
        }
    }

    /// Posts a rotation that revokes `target` (with `None`: the members the relay revoked
    /// itself), `api-v1.md` §7.6. `periodic`: the epoch to replace, when no rotation is owed
    /// (§7.6.1). `Ok(true)`: this call posted it. `Ok(false)`: another member had done it
    /// meanwhile, so nothing is posted (a second rotation would only change the key for nothing).
    fn rotate_revoking(&self, target: Option<&str>, periodic: Option<u32>) -> Result<bool> {
        let mut late = SyncReport::default();
        let result = self.rotate_once_up_to_date(target, periodic, &mut late);
        if late.events_applied > 0 {
            // Events came with the last look at the log: their acknowledgements leave now.
            let _ = self.sync_serial();
        }
        result
    }

    /// `late`: what the last look at the log, just before the post, brought.
    fn rotate_once_up_to_date(
        &self,
        target: Option<&str>,
        periodic: Option<u32>,
        late: &mut SyncReport,
    ) -> Result<bool> {
        // A device that is leaving rotates nothing (§7.9).
        if self.departure_pending() {
            return Err(CoreError::input("a departure is pending"));
        }
        let epoch_of = |c: &Crypto, _: &Active| Ok(c.ring.current_epoch());
        let seen = self.read_crypto(epoch_of)?;
        let mut mismatch = false;
        for attempt in 0..2 {
            if self.sync()?.offline {
                return Err(CoreError::Network {
                    reason: "offline".into(),
                });
            }
            // Read the log again, up to its head, and keep every other reader out until the new
            // key is applied. `sync` may have returned without reading anything (another thread
            // is at it) or spent minutes on uploads since: whatever the log holds above the cursor
            // at the time of the post is hidden on this device for good (below).
            let _log = self.serial(&self.log_lock);
            self.pull_log(late)?;
            // The key changed since our first look: another member may have done the work.
            let moved = attempt > 0 || self.read_crypto(epoch_of)? != seen;
            if moved && target.is_none() && periodic.is_none() {
                // The first try failed because the relay moved on after our last look: ask
                // again whether a rotation is still owed. The synchronisation above turned the
                // devices the other member revoked into `Revoked`, so the list of targets alone
                // would be empty and post a useless second rotation.
                let space = self.authed(|| self.transport.space())?;
                if !space.rotation_required {
                    return Ok(false);
                }
            }
            match self.post_new_rotation(target, periodic, mismatch)? {
                RotationTry::Posted => return Ok(true),
                RotationTry::NothingToDo => return Ok(false),
                RotationTry::Refused(p)
                    if attempt == 0
                        && (p.code == "epoch_conflict" || p.code == "device_set_mismatch") =>
                {
                    mismatch = p.code == "device_set_mismatch";
                }
                RotationTry::Refused(p) => return Err(RelayError::Api(p).into()),
            }
        }
        Err(CoreError::Relay {
            status: 409,
            code: "device_set_mismatch".into(),
        })
    }

    /// After a restore of the relay (`api-v1.md` §7.5.1), one rotation that every member can follow:
    /// before it, what this device sends may not be readable by the others. The caller has just read
    /// the log to its head and holds `log_lock`. An error stops the sync before it sends anything; a
    /// relay that refuses for good does not (it is asked again at the next sync).
    pub(crate) fn settle_space_key(&self, report: &mut SyncReport) -> Result<()> {
        for attempt in 0..2 {
            if !self.space_key_unsettled()? || self.departure_pending() || self.blocked().is_some()
            {
                return Ok(());
            }
            let epoch = self.read_crypto(|c, _| Ok(c.ring.current_epoch()))?;
            match self.post_new_rotation(None, Some(epoch), false)? {
                RotationTry::Posted | RotationTry::NothingToDo => return Ok(()),
                // The relay moved on since the log was read.
                RotationTry::Refused(p) if attempt == 0 && p.status == 409 => {
                    self.pull_log(report)?;
                }
                RotationTry::Refused(p) if p.status >= 500 || p.status == 429 => {
                    return Err(RelayError::Api(p).into());
                }
                RotationTry::Refused(p) => {
                    return self
                        .store
                        .tx(|db| self.diag(db, "space_key_unsettled", &p.code));
                }
            }
        }
        Ok(())
    }

    /// Makes one rotation, posts it and applies it. The caller holds `log_lock` and has just read the
    /// log to its head. `mismatch`: the relay has just refused the set of devices.
    fn post_new_rotation(
        &self,
        target: Option<&str>,
        periodic: Option<u32>,
        mismatch: bool,
    ) -> Result<RotationTry> {
        // Refused although this device is up to date, or known to be restored from a backup
        // (§7.5.1): the relay may lack the devices that joined since, and still list some that were
        // revoked since. The former are removed, the latter named again.
        let listed = if mismatch || self.space_key_unsettled()? {
            // Before the list is asked for: one that joins in between is not a lost one.
            let verified = self.verified_devices()?;
            let members = self.read_crypto(|c, _| Ok(c.trust.members()))?;
            let devices = self.authed(|| self.transport.devices())?;
            let known: Vec<String> = devices.iter().map(|d| d.device_id.clone()).collect();
            self.remove_unlisted_devices(&verified, &known)?;
            Some((members, devices))
        } else {
            None
        };
        let now = u64::try_from(self.clock.now_ms()).unwrap_or(0);
        let bundle = self.read_crypto(|c, a| {
            if periodic.is_some_and(|epoch| c.ring.current_epoch() != epoch) {
                // The synchronisation above applied the rotation of another member.
                return Ok(None);
            }
            let members = c.trust.members();
            let relay_revoked: Vec<String> = self.store.read(|db| {
                Ok(db
                    .devices()?
                    .into_iter()
                    .filter(|d| d.state == DeviceState::RevokedByRelay)
                    .map(|d| d.device_id)
                    .collect())
            })?;
            let mut revoke: Vec<Vec<u8>> = members
                .iter()
                .filter(|m: &&DevicePublic| {
                    m.device_id()
                        .is_ok_and(|id| Some(id.as_str()) == target || relay_revoked.contains(&id))
                })
                .map(|m| m.ed25519.clone())
                .collect();
            if let Some(t) = target {
                if revoke.is_empty() {
                    let row = self.store.read(|db| db.device(t))?;
                    let key = row.and_then(|d| d.ed25519);
                    if key.is_some_and(|k| c.trust.is_revoked(&k)) {
                        // Revoked by the rotation of another member: done.
                        return Ok(None);
                    }
                    return Err(CoreError::input(format!("unknown device {t}")));
                }
            }
            if let Some((members, devices)) = &listed {
                // A list without this device is not a plausible one.
                if devices.iter().any(|d| d.device_id == a.device_id) {
                    revoke.extend(revoked_for_list(&c.trust, members, devices));
                }
            }
            c.trust.create_rotation(&a.keys, &revoke, now).map(Some)
        })?;
        let Some(bundle) = bundle else {
            return Ok(RotationTry::NothingToDo);
        };
        let bytes = bundle.rotation.to_bytes()?;
        // The position the relay answers is its own word, and so is the position at which it
        // later serves the event: neither bounds what an honest old-epoch item can be. What
        // this device has seen before posting does: the event is numbered above it. Items of
        // the old epoch above it are judged suspect, which can only hide an item that another
        // device sealed in the round trip of this very post.
        let cursor_at_post = self.store.read(|db| db.cursor())?;
        match self.authed(|| self.transport.post_rotation(&bytes)) {
            Ok(_answered_seq) => {
                self.with_crypto(|c, db, a| {
                    let out = c.trust.apply_rotation(&bundle.rotation, &a.keys)?;
                    set_key_unsettled(db, false)?;
                    if let Some(key) = out.new_space_key {
                        c.ring.add_rotation_key(key, cursor_at_post, now)?;
                    }
                    for d in db.devices()? {
                        if d.ed25519.as_ref().is_some_and(|k| c.trust.is_revoked(k)) {
                            db.set_device_state(&d.device_id, DeviceState::Revoked)?;
                        }
                    }
                    Self::persist_crypto(c, db)
                })?;
                self.note(Domain::Rotation, "posted");
                self.set_rotation_stalled(false);
                self.notify();
                Ok(RotationTry::Posted)
            }
            Err(RelayError::Api(p)) => {
                self.note(
                    Domain::Rotation,
                    match p.code.as_str() {
                        "epoch_conflict" => "epoch_conflict",
                        "device_set_mismatch" => "device_set_mismatch",
                        _ => "post_refused",
                    },
                );
                Ok(RotationTry::Refused(p))
            }
            Err(e) => Err(e.into()),
        }
    }

    // -----------------------------------------------------------------------
    // Files (`format-v1.md` §7.2: encrypted at rest, decrypted on demand)
    // -----------------------------------------------------------------------

    /// Absolute path of the decrypted attachment. The local encrypted copy is decrypted into
    /// the cache (`files/cache/`), after downloading it if needed. `None` if the file is not
    /// available (not transferred, purged by the relay). The decrypted copy lives until the
    /// item goes away or [`purge_plaintext_cache`](Self::purge_plaintext_cache).
    pub fn attachment_path(&self, item_id: &str, index: u32) -> Result<Option<PathBuf>> {
        // `index` is the `slot` of the attachment (its position in the payload, stable).

        let a = self.active()?;
        let Some(row) = self.store.read(|db| db.item(item_id))? else {
            return Ok(None);
        };
        // Past its expiration: no longer served, even before the periodic task erased it.
        let now = self.clock.now_ms();
        if row.payload_expires_at_ms.is_some_and(|t| now >= t) {
            return Ok(None);
        }
        let Some(sealed) = row.sealed.as_ref() else {
            return Ok(None);
        };
        let Some(file) = self.store.read(|db| db.file(item_id, index))? else {
            return Ok(None);
        };
        if file.state == FileState::Unavailable {
            return Ok(None);
        }
        let item = a.lsk.open_item(sealed, item_id)?;
        let base = item
            .attachments
            .get(index as usize)
            .ok_or_else(|| CoreError::input("no such attachment"))?;
        let base_blob = base.blob_id.clone();
        let att = local_attachment(base, &file);
        if file.state == FileState::Done {
            if let Some(p) = &file.path {
                let enc = self.store.file_path(p);
                if enc.exists() {
                    let path = self.decrypt_to_cache(item_id, index, &att, &enc)?;
                    return Ok(self.unless_removed(item_id, index, &base_blob, path));
                }
            }
        }
        match self.fetch_remote_file(&a, &row, &file, &att, &base_blob, &|| true)? {
            Some(rel) => {
                let path = self.decrypt_to_cache(item_id, index, &att, &self.store.file_path(&rel));
                self.notify();
                path.map(|p| self.unless_removed(item_id, index, &base_blob, p))
            }
            None => Ok(None),
        }
    }

    /// Downloads the encrypted copy of a file that is not on this device yet (`Remote`, or `Done`
    /// with its copy gone) and records it as `Done`. Returns the relative path of the copy, or
    /// `None` when the file is not available: purged by the relay (the row becomes `Unavailable`)
    /// or removed meanwhile (its row stays gone). Network errors are returned, nothing is recorded.
    fn fetch_remote_file(
        &self,
        a: &Arc<Active>,
        row: &ItemRow,
        file: &FileRow,
        att: &Attachment,
        base_blob: &str,
        go: &dyn Fn() -> bool,
    ) -> Result<Option<String>> {
        let item_id = row.item_id.as_str();
        let index = file.idx;
        self.ensure_session()?;
        match self.download_encrypted(item_id, index, att, go) {
            Ok(rel) => {
                // Erased while downloading: nothing is written into the emptied store.
                // Removed while downloading: neither is the file, and its row stays gone.
                let now = self.clock.now_ms();
                let kept = self.live_tx(a, |db| {
                    if db
                        .attachment_removal(item_id, index)?
                        .is_some_and(|r| r.blob_id == base_blob)
                    {
                        // The slot must not exist here: no stale `Remote` row either.
                        db.delete_file(item_id, index)?;
                        return Ok(false);
                    }
                    // The item itself erased while downloading (deleted, read "after reading",
                    // expired): its rows went with it, and a row without its item is refused.
                    if !db.item_exists(item_id)? {
                        return Ok(false);
                    }
                    db.put_file(&FileRow {
                        state: FileState::Done,
                        path: Some(rel.clone()),
                        ..file.clone()
                    })?;
                    if row.origin == ItemOrigin::Received
                        && db
                            .file_states(item_id)?
                            .iter()
                            .all(|(_, s)| *s != FileState::Remote)
                    {
                        // Everything wanted is here: the relay may purge (`release`).
                        let mut op = NewOp::new(OpKind::Ack);
                        op.item_id = Some(item_id.to_owned());
                        op.flag = true;
                        db.enqueue_op(&op, now)?;
                    }
                    Ok(true)
                })?;
                if !kept {
                    let _ = std::fs::remove_file(self.store.file_path(&rel));
                    self.notify();
                    return Ok(None);
                }
                Ok(Some(rel))
            }
            Err(StepErr::Relay(RelayError::Api(p))) if p.status == 404 => {
                self.live_tx(a, |db| {
                    if !db.item_exists(item_id)? {
                        return Ok(());
                    }
                    db.put_file(&FileRow {
                        state: FileState::Unavailable,
                        ..file.clone()
                    })
                })?;
                self.notify();
                Ok(None)
            }
            Err(StepErr::Relay(e)) => Err(e.into()),
            Err(StepErr::Local(e)) => Err(e),
        }
    }

    /// The local encrypted copy of a file of an item, for the export of the history: the copy
    /// on this device, or — when the file was never opened here and is still on the relay — the
    /// one downloaded now, so that the new device does not get it as "unavailable". `None` when
    /// the file is not available anywhere. Never decrypts into the cache. The download asks `go`
    /// before each range and stops when it answers no.
    pub(crate) fn local_encrypted_copy(
        &self,
        row: &ItemRow,
        item: &Item,
        idx: u32,
        go: &dyn Fn() -> bool,
    ) -> Result<Option<(FileRow, PathBuf)>> {
        let Some(file) = self.store.read(|db| db.file(&row.item_id, idx))? else {
            return Ok(None);
        };
        if file.state == FileState::Unavailable {
            return Ok(None);
        }
        if file.state == FileState::Done {
            if let Some(p) = &file.path {
                let path = self.store.file_path(p);
                if path.exists() {
                    return Ok(Some((file, path)));
                }
            }
        }
        let Some(base) = item.attachments.get(idx as usize) else {
            return Ok(None);
        };
        let a = self.active()?;
        let att = local_attachment(base, &file);
        let Some(rel) = self.fetch_remote_file(&a, row, &file, &att, &base.blob_id, go)? else {
            return Ok(None);
        };
        let done = FileRow {
            state: FileState::Done,
            path: Some(rel.clone()),
            ..file
        };
        Ok(Some((done, self.store.file_path(&rel))))
    }

    /// `Some(path)`, unless the attachment was removed meanwhile (a concurrent removal): the
    /// decrypted copy just made is then erased too.
    fn unless_removed(
        &self,
        item_id: &str,
        index: u32,
        blob_id: &str,
        path: PathBuf,
    ) -> Option<PathBuf> {
        let removed = self
            .store
            .read(|db| db.attachment_removal(item_id, index))
            .ok()
            .flatten()
            .is_some_and(|r| r.blob_id == blob_id);
        if removed {
            let _ = std::fs::remove_file(&path);
            return None;
        }
        Some(path)
    }

    /// Erases every decrypted attachment (`files/cache/`). The app calls it when it goes to
    /// the background (Android `onStop`, window hidden on Windows); the engine also does at
    /// start. The encrypted copies stay: [`attachment_path`](Self::attachment_path)
    /// decrypts again on demand. Fails if a file could not be removed (still open by another
    /// program on Windows); everything else is removed anyway.
    pub fn purge_plaintext_cache(&self) -> Result<()> {
        let dir = self.store.file_path(CACHE_DIR);
        let mut left = 0u32;
        match std::fs::read_dir(&dir) {
            Ok(entries) => {
                for entry in entries {
                    let path = entry?.path();
                    let removed = if path.is_dir() {
                        std::fs::remove_dir_all(&path)
                    } else {
                        std::fs::remove_file(&path)
                    };
                    if removed.is_err() {
                        left += 1;
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        std::fs::create_dir_all(&dir)?;
        // `local_path` of the views changed.
        self.notify();
        if left > 0 {
            return Err(CoreError::Storage {
                reason: format!("{left} decrypted file(s) still in use"),
            });
        }
        Ok(())
    }

    /// Plain files kept at rest by older builds (`files/{item}_{idx}`, no `.enc`): erased,
    /// and marked to be fetched again.
    pub(crate) fn sweep_legacy_plaintext(&self) -> Result<()> {
        let legacy = self.store.read(|db| db.legacy_plaintext_files())?;
        for f in legacy {
            if let Some(p) = &f.path {
                let _ = std::fs::remove_file(self.store.file_path(p));
            }
            self.store.tx(|db| {
                db.put_file(&FileRow {
                    state: FileState::Remote,
                    path: None,
                    ..f.clone()
                })
            })?;
        }
        Ok(())
    }

    /// Downloads `total` bytes of a blob into `staging`, resuming from what the file already
    /// holds (`Range`, `api-v1.md` §4.9). Asks `go` before each range and stops, resumable, when
    /// it answers no (a history transfer on a network that became metered).
    pub(crate) fn fetch_blob(
        &self,
        blob_id: &str,
        total: u64,
        staging: &Path,
        go: &dyn Fn() -> bool,
    ) -> std::result::Result<(), StepErr> {
        if let Some(dir) = staging.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let part = self.limits().max_upload_part_bytes.max(1);
        let mut have = std::fs::metadata(staging).map(|m| m.len()).unwrap_or(0);
        if have > total {
            std::fs::remove_file(staging)?;
            have = 0;
        }
        if have < total {
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(staging)?;
            while have < total {
                if !go() {
                    return Err(crate::runtime::metered::paused_error().into());
                }
                let len = part.min(total - have);
                let data = self.authed(|| self.transport.get_blob_range(blob_id, have, len))?;
                if data.is_empty() {
                    return Err(RelayError::Network("empty range".into()).into());
                }
                // More than asked: the relay or a proxy ignored `Range`. Nothing of this
                // answer is written, so the staged bytes stay valid for the resume.
                if u64::try_from(data.len()).unwrap_or(u64::MAX) > len {
                    return Err(
                        RelayError::Network("range answer longer than requested".into()).into(),
                    );
                }
                f.write_all(&data)?;
                have += u64::try_from(data.len()).unwrap_or(0);
            }
            f.sync_all()?;
        }
        Ok(())
    }

    /// Downloads the blob of `att` (resumable, `Range`), authenticates it whole, and keeps it
    /// *encrypted* as the item's copy at rest. Returns its path relative to the files
    /// directory. Used for relay items and for imported transfers. Stops when `go` answers no
    /// ([`fetch_blob`](Self::fetch_blob)).
    pub(crate) fn download_encrypted(
        &self,
        item_id: &str,
        index: u32,
        att: &Attachment,
        go: &dyn Fn() -> bool,
    ) -> std::result::Result<String, StepErr> {
        self.download_encrypted_via(item_id, index, att, None, go)
    }

    /// [`download_encrypted`](Self::download_encrypted), asking the sender of a history
    /// transfer on the local network first (`lan`), then the relay.
    pub(crate) fn download_encrypted_via(
        &self,
        item_id: &str,
        index: u32,
        att: &Attachment,
        lan: Option<&LanSource>,
        go: &dyn Fn() -> bool,
    ) -> std::result::Result<String, StepErr> {
        // Padding included, so that the requests do not show where the file ends (spec §6.7).
        let total = att.blob_len();
        let staging = self.store.file_path(&format!("dl/{}.part", att.blob_id));
        // One download of a blob at a time: two of them (a double tap, a tap during the import
        // of the history) would append to the same staging file, and the one that ends last
        // would write past the end of the copy the other one had already put in place.
        let _one = BlobGate::enter(&self.downloading, &att.blob_id);
        let rel = encrypted_file_name(item_id, index);
        let dest = self.store.file_path(&rel);
        // The download we waited for put the copy in place: nothing to fetch again.
        if !staging.exists()
            && dest.exists()
            && decrypt_file(&dest, None, item_id, index, att).is_ok()
        {
            return Ok(rel);
        }
        // Only what is left to fetch needs room.
        let have = std::fs::metadata(&staging).map_or(0, |m| m.len());
        if have < total {
            self.ensure_free_space(total - have)?;
        }
        self.fetch_blob_lan_first(lan, &att.blob_id, total, &staging, go)?;
        if let Err(e) = decrypt_file(&staging, None, item_id, index, att) {
            // Tampered or truncated: do not keep the bytes.
            let _ = std::fs::remove_file(&staging);
            let Some(lan) = lan else {
                return Err(e.into());
            };
            // Staged bytes may have come from the local network, now or in an earlier attempt:
            // the relay is asked for the whole blob before the file is given up.
            self.lan_give_up(lan);
            self.fetch_blob(&att.blob_id, total, &staging, go)?;
            if let Err(e) = decrypt_file(&staging, None, item_id, index, att) {
                let _ = std::fs::remove_file(&staging);
                return Err(e.into());
            }
        }
        std::fs::rename(&staging, &dest)?;
        Ok(rel)
    }

    /// Decrypts the encrypted copy `enc` into the cache, unless already there, and returns
    /// the path of the decrypted file. Written to a temporary name, exposed only once
    /// complete and authentic (`format-v1.md` §6.5).
    fn decrypt_to_cache(
        &self,
        item_id: &str,
        index: u32,
        att: &Attachment,
        enc: &Path,
    ) -> Result<PathBuf> {
        let dest = self.store.file_path(&cache_file_name(item_id, index));
        if dest.exists() {
            return Ok(dest);
        }
        self.ensure_free_space(att.size)?;
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tag = hex::encode(crate::crypto::random_array::<8>()?);
        let tmp = dest.with_file_name(format!("{item_id}_{index}.{tag}.tmp"));
        let written = std::fs::File::create(&tmp)
            .map_err(CoreError::from)
            .and_then(|mut out| {
                decrypt_file(enc, Some(&mut out), item_id, index, att)?;
                out.sync_all()?;
                Ok(())
            });
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
        if let Err(e) = std::fs::rename(&tmp, &dest) {
            let _ = std::fs::remove_file(&tmp);
            // Another call made it meanwhile.
            if !dest.exists() {
                return Err(e.into());
            }
        }
        // The device left the space while the copy was being written: the erasure may have
        // passed before this file existed, so it must not survive.
        if !self.is_provisioned() {
            let _ = std::fs::remove_file(&dest);
            return Err(CoreError::input("device is not provisioned"));
        }
        Ok(dest)
    }
}

/// Marks a rotation as running (`Engine::rotating`) for its lifetime, so that the automatic
/// rotation never starts a second one from inside a revocation's `sync`.
struct RotatingGuard<'a> {
    engine: &'a Engine,
    owned: bool,
}

impl<'a> RotatingGuard<'a> {
    /// `None` if a rotation already runs.
    fn try_take(engine: &'a Engine) -> Option<Self> {
        engine
            .rotating
            .compare_exchange(
                false,
                true,
                std::sync::atomic::Ordering::SeqCst,
                std::sync::atomic::Ordering::SeqCst,
            )
            .ok()
            .map(|_| Self {
                engine,
                owned: true,
            })
    }

    /// For a gesture of the user: it goes on even if an automatic rotation runs (the relay
    /// orders the two with `epoch_conflict`).
    fn take(engine: &'a Engine) -> Self {
        Self::try_take(engine).unwrap_or(Self {
            engine,
            owned: false,
        })
    }
}

impl Drop for RotatingGuard<'_> {
    fn drop(&mut self) {
        if self.owned {
            self.engine
                .rotating
                .store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }
}

/// What opens the local encrypted copy: the transfer key `FK'` (and its blob) of an imported
/// item, else the attachment of the payload (`FK`).
pub(crate) fn local_attachment(base: &Attachment, file: &FileRow) -> Attachment {
    match (&file.key, &file.nonce_prefix, &file.blob_id) {
        (Some(k), Some(p), Some(b)) => Attachment {
            blob_id: b.clone(),
            file_key: k.clone(),
            nonce_prefix: p.clone(),
            blob_size: file.blob_size,
            ..base.clone()
        },
        _ => base.clone(),
    }
}

/// Decrypts `src` (one encrypted attachment) into `out`, or only authenticates it when `out`
/// is `None`. Fails unless the whole file is authentic and complete.
pub(crate) fn decrypt_file(
    src: &Path,
    mut out: Option<&mut std::fs::File>,
    item_id: &str,
    index: u32,
    att: &Attachment,
) -> Result<()> {
    let dec = ChunkDecryptor::new(item_id, index, att)?;
    let mut input = open_stream(src, att)?;
    let mut buf = vec![0u8; CHUNK_CIPHERTEXT_SIZE];
    loop {
        let n = read_full(&mut input, &mut buf)?;
        if n == 0 {
            break;
        }
        let plain = zeroize::Zeroizing::new(dec.update(&buf[..n])?);
        if let Some(o) = out.as_deref_mut() {
            o.write_all(&plain)?;
        }
    }
    dec.finalize()
}

/// Reads until `buf` is full or the end of the file.
pub(crate) fn read_full(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        let k = r.read(&mut buf[n..])?;
        if k == 0 {
            break;
        }
        n += k;
    }
    Ok(n)
}

#[cfg(test)]
mod debug_tests {
    use super::*;

    const NEEDLES: [&str; 9] = [
        "SECRET-PETNAME",
        "SECRET-TITLE",
        "SECRET-TEXT",
        "SECRET-HTML",
        "SECRET-MD",
        "https://secret.example",
        "SECRET-FILE.pdf",
        "/secret/path",
        // The thumbnail bytes of b"SECRET-TEXT" as a `Vec<u8>` Debug would print them.
        "83, 69, 67, 82, 69, 84",
    ];

    fn assert_clean(dbg: &str) {
        for n in NEEDLES {
            assert!(!dbg.contains(n), "Debug leaks {n:?}: {dbg}");
        }
    }

    fn text() -> DraftText {
        DraftText {
            plain: "SECRET-TEXT".into(),
            html: Some("SECRET-HTML".into()),
            markdown: Some("SECRET-MD".into()),
            source_format: SourceFormat::Plain,
        }
    }

    #[test]
    fn debug_of_content_views_and_drafts_never_prints_content() {
        let attachment = AttachmentView {
            slot: 0,
            name: "SECRET-FILE.pdf".into(),
            mime: "application/pdf".into(),
            size: 12,
            thumbnail: Some(Thumbnail {
                mime: "image/png".into(),
                data: b"SECRET-TEXT".to_vec(),
            }),
            local_path: Some("/secret/path".into()),
            available: true,
        };
        let content = ItemContentView::Readable {
            title: Some("SECRET-TITLE".into()),
            text: Some(text()),
            url: Some("https://secret.example".into()),
            attachments: vec![attachment.clone()],
            secret: true,
        };
        let view = ItemView {
            id: "item-1".into(),
            content: content.clone(),
            source_device_id: "dev-1".into(),
            source_device_name: "Phone".into(),
            created_at_ms: 1,
            expires_at_ms: None,
            read_policy: ReadPolicy::UntilExpiry,
            read: false,
            origin: ItemOrigin::Received,
            send_status: None,
            deliveries: vec![],
            pinned: false,
            pinned_at_ms: None,
            archived: false,
            archived_at_ms: None,
            provenance: Some(crate::contacts::ItemProvenance {
                peer_space_id: "11111111-2222-4333-8444-555555555555".into(),
                petname: "SECRET-PETNAME".into(),
                level: crate::contacts::VerificationLevel::InPerson,
                at_ms: 1,
            }),
        };
        let draft = OutgoingDraft {
            id: None,
            title: Some("SECRET-TITLE".into()),
            text: Some(text()),
            url: Some("https://secret.example".into()),
            attachments: vec![DraftAttachment {
                path: "/secret/path".into(),
                name: "SECRET-FILE.pdf".into(),
                mime: "application/pdf".into(),
                thumbnail: None,
            }],
            secret: true,
            expires_at_ms: None,
            read_policy: ReadPolicy::UntilExpiry,
        };
        for dbg in [
            format!("{view:?}"),
            format!("{view:#?}"),
            format!("{content:?}"),
            format!("{attachment:?}"),
            format!("{:?}", text()),
            format!("{draft:?}"),
            format!("{:?}", draft.attachments[0]),
        ] {
            assert_clean(&dbg);
        }
        // The non-sensitive fields stay useful.
        let dbg = format!("{view:?}");
        assert!(
            dbg.contains("item-1") && dbg.contains("secret: true"),
            "{dbg}"
        );
        // Whether the item has a provenance is shown; who it came from is not.
        assert!(dbg.contains("has_provenance: true"), "{dbg}");
    }
}
