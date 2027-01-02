//! Writes the portable encrypted backup (`docs/encrypted-backup.md`; layout and offline reader
//! in `crate::backup`). Same building blocks as the export of a history transfer
//! (`runtime::transfer`), but to a directory chosen by the person and under a recovery key only
//! they get: no relay, no recipient, no record kept in the database.

use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use zeroize::Zeroizing;

use crate::backup::{
    blob_file, check_empty_dir, create_private_dir_all, encode_recovery_key, index_header,
    part_file, Manifest, ManifestPart, BACKUP_FORMAT, BACKUP_VERSION, BLOBS_DIR, MANIFEST_FILE,
    PARTS_DIR,
};
use crate::crypto::{new_blob_id, new_uuid, random_key};
use crate::error::{CoreError, Result};
use crate::format::{PaddingLevel, CHUNK_CIPHERTEXT_SIZE};
use crate::history::{
    HistoryDevice, HistoryIndexWriter, HistoryItem, HistoryKey, HistoryPartEncryptor,
    TransferredFile,
};
use crate::item::Attachment;
use crate::runtime::actions::{local_attachment, read_full};
use crate::runtime::engine::{Active, Engine};
use crate::runtime::padding::pad_copy;
use crate::runtime::store::{DeviceState, ItemRow, ItemStatus};
use crate::runtime::transfer::reencrypt_file;
use crate::stream::{ChunkDecryptor, ChunkEncryptor, FinalizedAttachment};

/// Largest part of the index of a backup file. Its own constant: a backup goes through no relay,
/// and its split does not follow the relay's blob limit.
const BACKUP_PART_BYTES: u64 = 26_279_936;

/// The plaintext index, held on disk under a throw-away key until its length (hence the number
/// of parts, bound in each of them) is known.
const TEMP_INDEX_FILE: &str = "index.tmp";
const TEMP_INDEX_ATTACHMENT: u32 = u32::MAX;

/// What [`Engine::export_backup`] made.
#[derive(Clone, PartialEq, Eq)]
pub struct BackupExportResult {
    /// The only way to read the backup. It is stored nowhere: show it once to the person, never
    /// log it, never send it anywhere.
    pub recovery_key: Zeroizing<String>,
    pub items_count: u64,
    pub files_count: u64,
    /// Attached files that are no longer available, on this device or on the relay.
    pub files_unavailable: u64,
    /// Items this device cannot read, hence not in the backup.
    pub unreadable_skipped: u64,
}

impl std::fmt::Debug for BackupExportResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BackupExportResult")
            .field("recovery_key", &"<redacted>")
            .field("items_count", &self.items_count)
            .field("files_count", &self.files_count)
            .field("files_unavailable", &self.files_unavailable)
            .field("unreadable_skipped", &self.unreadable_skipped)
            .finish()
    }
}

impl Engine {
    /// Writes everything this device holds (hidden items and files included) into `dest_dir`,
    /// encrypted under a fresh random recovery key, which is returned and kept nowhere.
    ///
    /// **The application MUST ask for a fresh biometric (or equivalent) authentication before
    /// every call**: the result gives all the secrets of the space to whoever holds the
    /// directory and the key. The core cannot tell who asks.
    ///
    /// `dest_dir` must not exist or be empty. Items past their expiry are left out. A file of the
    /// relay that this device never opened is downloaded first: offline, the call fails
    /// ([`CoreError::Network`]). Nothing is synchronised: call [`sync`](Self::sync) before for
    /// the latest items. On failure, what was written is removed. Blocks.
    pub fn export_backup(&self, dest_dir: &Path) -> Result<BackupExportResult> {
        let active = self.active()?;
        let created = check_empty_dir(dest_dir)?;
        create_private_dir_all(dest_dir)?;
        let result = self.build_backup(&active, dest_dir).and_then(|done| {
            // The device left the space meanwhile: its content must not outlive it here.
            if !Arc::ptr_eq(&self.active()?, &active) {
                return Err(CoreError::input("device is not provisioned"));
            }
            Ok(done)
        });
        if result.is_err() {
            // Only what this call made: the directory was empty.
            for file in [TEMP_INDEX_FILE, MANIFEST_FILE] {
                let _ = std::fs::remove_file(dest_dir.join(file));
            }
            let _ = std::fs::remove_file(dest_dir.join(format!("{MANIFEST_FILE}.tmp")));
            for dir in [PARTS_DIR, BLOBS_DIR] {
                let _ = std::fs::remove_dir_all(dest_dir.join(dir));
            }
            if created {
                let _ = std::fs::remove_dir(dest_dir);
            }
        }
        result
    }

    fn build_backup(&self, a: &Arc<Active>, dir: &Path) -> Result<BackupExportResult> {
        create_private_dir_all(&dir.join(PARTS_DIR))?;
        create_private_dir_all(&dir.join(BLOBS_DIR))?;

        let key = random_key()?;
        let hk = HistoryKey::from_bytes(key.as_slice())?;
        let backup_id = new_uuid()?;
        let now = self.clock.now_ms();
        let created_at_ms = u64::try_from(now).unwrap_or(0);

        let (rows, devices, pins, archives, reads, unreadable) = self.read_crypto(|c, _| {
            self.store.read(|db| {
                let mut rows: Vec<ItemRow> = Vec::new();
                let mut unreadable = 0u64;
                for r in db.items()? {
                    // Expired, only waiting to be erased: it must not live on in a backup.
                    if r.payload_expires_at_ms.is_some_and(|t| now >= t) {
                        continue;
                    }
                    match r.status {
                        // Items still in the outbox included: a backup is of this device.
                        ItemStatus::Readable => rows.push(r),
                        ItemStatus::Unreadable(_) => unreadable += 1,
                    }
                }
                rows.sort_by_key(|r| (r.seq, r.created_at_ms));
                Ok((
                    rows,
                    db.devices()?,
                    c.pins.clone(),
                    c.archives.clone(),
                    c.reads.clone(),
                    unreadable,
                ))
            })
        })?;

        let mut writer = HistoryIndexWriter::new(&index_header(&backup_id, created_at_ms))?;
        let temp = ChunkEncryptor::new(&backup_id, TEMP_INDEX_ATTACHMENT)?;
        let temp_path = dir.join(TEMP_INDEX_FILE);
        let mut temp_file = std::fs::File::create(&temp_path)?;
        let mut push = |line: Vec<u8>| -> Result<()> {
            let line = Zeroizing::new(line);
            temp_file.write_all(&temp.update(&line)?)?;
            Ok(())
        };
        push(writer.header_line()?)?;
        for d in &devices {
            push(writer.device_line(&HistoryDevice {
                device_id: d.device_id.clone(),
                name: d.name.clone(),
                platform: d.platform.clone(),
                revoked: matches!(d.state, DeviceState::Revoked | DeviceState::RevokedByRelay),
            })?)?;
        }

        // The sizes of the files are padded (spec §6.7): a backup is likely to sit on a drive or
        // a cloud folder, which would otherwise see them exactly.
        let padding = PaddingLevel::fitting(&[], u64::MAX, u64::MAX);
        let mut items_count = 0u64;
        let mut files_count = 0u64;
        let mut files_unavailable = 0u64;
        for row in &rows {
            let Some(sealed) = &row.sealed else { continue };
            let item = a.lsk.open_item(sealed, &row.item_id)?;
            let removed = self
                .store
                .read(|db| crate::runtime::removal::removed_slots(db, &item, &[]))?;
            let mut files = Vec::with_capacity(item.attachments.len());
            for (i, att) in item.attachments.iter().enumerate() {
                let idx = u32::try_from(i).map_err(|_| CoreError::input("too many attachments"))?;
                if removed.contains(&idx) {
                    files.push(None);
                    continue;
                }
                let copy = match self.local_encrypted_copy(row, &item, idx, &|| true)? {
                    None => None,
                    Some((file, src)) => {
                        let blob_id = new_blob_id()?;
                        let dest = dir.join(blob_file(&blob_id));
                        match copy_file(
                            &src,
                            &local_attachment(att, &file),
                            &dest,
                            &row.item_id,
                            idx,
                        ) {
                            Ok(fin) => Some((blob_id, dest, fin)),
                            // A damaged local copy is one unavailable file, not a reason to
                            // have no backup at all.
                            Err(CoreError::DecryptionFailed | CoreError::StreamTruncated) => {
                                let _ = std::fs::remove_file(tmp_of(&dest));
                                None
                            }
                            Err(e) => return Err(e),
                        }
                    }
                };
                files.push(match copy {
                    None => {
                        files_unavailable += 1;
                        None
                    }
                    Some((blob_id, dest, fin)) => {
                        let tmp = tmp_of(&dest);
                        let blob_size = pad_copy(&tmp, padding.blob_len(fin.size))?;
                        std::fs::rename(&tmp, &dest)?;
                        files_count += 1;
                        Some(TransferredFile {
                            blob_id,
                            file_key: fin.file_key.to_vec(),
                            nonce_prefix: fin.nonce_prefix,
                            blob_size,
                        })
                    }
                });
            }
            let entry = HistoryItem {
                item,
                origin_seq: row.seq,
                received_at_ms: row.received_at_ms,
                read: row.read,
                kept: row.kept,
                files,
                removed_attachments: removed.iter().copied().collect(),
                pin: pins.state(&row.item_id),
                archive: archives.state(&row.item_id),
                read_at_ms: reads.state(&row.item_id).map(|s| s.at_ms),
            };
            push(writer.item_line(&entry)?)?;
            items_count += 1;
        }
        push(writer.end_line(unreadable)?)?;
        let fin = temp.finalize()?;
        temp_file.write_all(&fin.ciphertext)?;
        temp_file.sync_all()?;
        drop(temp_file);

        let parts = write_parts(dir, &temp_path, &fin, &hk, &backup_id)?;
        std::fs::remove_file(&temp_path)?;

        // Written last: a directory with a manifest is a complete backup.
        let manifest = Manifest {
            format: BACKUP_FORMAT.into(),
            version: BACKUP_VERSION,
            backup_id,
            created_at_ms,
            part_count: u32::try_from(parts.len()).map_err(|_| CoreError::input("parts"))?,
            parts,
        };
        let json = serde_json::to_vec_pretty(&manifest).map_err(|_| CoreError::Internal {
            reason: "json serialization failed".into(),
        })?;
        let path = dir.join(MANIFEST_FILE);
        let tmp = tmp_of(&path);
        let mut out = std::fs::File::create(&tmp)?;
        out.write_all(&json)?;
        out.sync_all()?;
        drop(out);
        std::fs::rename(&tmp, &path)?;

        Ok(BackupExportResult {
            recovery_key: encode_recovery_key(&key),
            items_count,
            files_count,
            files_unavailable,
            unreadable_skipped: unreadable,
        })
    }
}

/// `<path>.tmp`, the name a file has until it is complete.
fn tmp_of(path: &Path) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".tmp");
    name.into()
}

/// Re-encrypts a local copy under a fresh file key, into the temporary name of `dest`.
fn copy_file(
    src: &Path,
    src_att: &Attachment,
    dest: &Path,
    item_id: &str,
    idx: u32,
) -> Result<FinalizedAttachment> {
    reencrypt_file(src, src_att, &tmp_of(dest), item_id, idx)
}

/// Cuts the temporary index into the encrypted parts of the backup.
fn write_parts(
    dir: &Path,
    temp_path: &Path,
    fin: &FinalizedAttachment,
    hk: &HistoryKey,
    backup_id: &str,
) -> Result<Vec<ManifestPart>> {
    let n = crate::history_part_count(fin.size, BACKUP_PART_BYTES)?;
    let cap = crate::history_part_capacity(BACKUP_PART_BYTES)?;
    let reader = Attachment {
        blob_id: backup_id.to_owned(),
        name: String::new(),
        mime: String::new(),
        size: fin.size,
        file_key: fin.file_key.to_vec(),
        nonce_prefix: fin.nonce_prefix.clone(),
        thumbnail: None,
        blob_size: None,
    };
    let dec = ChunkDecryptor::new(backup_id, TEMP_INDEX_ATTACHMENT, &reader)?;
    let mut src = std::fs::File::open(temp_path)?;
    let mut buf = vec![0u8; CHUNK_CIPHERTEXT_SIZE];
    let mut plain = Zeroizing::new(Vec::new());
    let mut at = 0usize;
    let mut left = fin.size;
    let mut parts = Vec::new();
    for index in 0..n {
        let enc = HistoryPartEncryptor::new(hk, backup_id, index, n)?;
        let path = dir.join(part_file(parts.len()));
        let tmp = tmp_of(&path);
        let mut out = std::fs::File::create(&tmp)?;
        let mut room = cap.min(left);
        left -= room;
        while room > 0 {
            if at == plain.len() {
                let k = read_full(&mut src, &mut buf)?;
                if k == 0 {
                    return Err(CoreError::StreamTruncated);
                }
                plain = Zeroizing::new(dec.update(&buf[..k])?);
                at = 0;
                continue;
            }
            let take =
                usize::try_from(room.min((plain.len() - at) as u64)).unwrap_or(plain.len() - at);
            out.write_all(&enc.update(&plain[at..at + take])?)?;
            at += take;
            room -= take as u64;
        }
        out.write_all(&enc.finalize()?)?;
        out.sync_all()?;
        drop(out);
        std::fs::rename(&tmp, &path)?;
        parts.push(ManifestPart::new(parts.len(), &enc.nonce_prefix()));
    }
    dec.finalize()?;
    Ok(parts)
}
