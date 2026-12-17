//! Portable encrypted backup, version 1 (`docs/encrypted-backup.md`): the directory layout, the
//! recovery key, and the **offline** reader.
//!
//! Nothing here needs the engine, SQLite or a relay: a backup and its recovery key are enough.
//! The writer is `Engine::export_backup` (`runtime::backup`).
//!
//! ```text
//! <backup>/manifest.json          version, random backup id, nonce prefixes (no content, no name)
//! <backup>/parts/part-0000.enc    the history index (`format-v1.md` §8.7.3), STREAM under the key
//! <backup>/blobs/<uuid>.enc       the attached files, each under its own key kept in the index
//! ```

use std::collections::{BTreeMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::crypto::{parse_uuid, to_array, KEY_LEN, NONCE_PREFIX_LEN};
use crate::error::{CoreError, Result};
use crate::format::CHUNK_CIPHERTEXT_SIZE;
use crate::history::{
    HistoryEntry, HistoryHeader, HistoryIndexReader, HistoryItem, HistoryKey, HistoryPartDecryptor,
    HistorySummary, MAX_HISTORY_PARTS,
};
use crate::item::{Attachment, Item, ReadPolicy, SourceFormat};
use crate::stream::ChunkDecryptor;

pub(crate) const BACKUP_FORMAT: &str = "tomi-backup";
pub(crate) const BACKUP_VERSION: u32 = 1;
pub(crate) const MANIFEST_FILE: &str = "manifest.json";
pub(crate) const PARTS_DIR: &str = "parts";
pub(crate) const BLOBS_DIR: &str = "blobs";
/// 1024 parts take about 100 KB of manifest.
const MAX_MANIFEST_BYTES: u64 = 1_048_576;
/// `source_device` of the index header: a backup names no device outside its entries.
const NO_DEVICE: &str = "00000000000000000000000000000000";
const ITEMS_FILE: &str = "items.jsonl";
const FILES_DIR: &str = "files";

pub(crate) fn part_file(index: usize) -> String {
    format!("{PARTS_DIR}/part-{index:04}.enc")
}

pub(crate) fn blob_file(blob_id: &str) -> String {
    format!("{BLOBS_DIR}/{blob_id}.enc")
}

/// The header the index of a backup starts with. `as_of_seq` carries the creation time, so that
/// the `created_at_ms` of the clear manifest is authenticated by the index.
pub(crate) fn index_header(backup_id: &str, created_at_ms: u64) -> HistoryHeader {
    HistoryHeader {
        space_id: backup_id.to_owned(),
        transfer_id: backup_id.to_owned(),
        as_of_seq: created_at_ms,
        source_device: NO_DEVICE.to_owned(),
    }
}

/// `manifest.json`. Unknown fields are ignored (additive changes); a change a reader cannot
/// ignore takes a new `version`.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Manifest {
    pub format: String,
    pub version: u32,
    pub backup_id: String,
    pub created_at_ms: u64,
    pub part_count: u32,
    pub parts: Vec<ManifestPart>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct ManifestPart {
    pub file: String,
    pub nonce_prefix: String,
}

impl ManifestPart {
    #[cfg(feature = "runtime")]
    pub(crate) fn new(index: usize, nonce_prefix: &[u8]) -> Self {
        Self {
            file: part_file(index),
            nonce_prefix: B64.encode(nonce_prefix),
        }
    }
}

// ---------------------------------------------------------------------------
// Recovery key: 256 random bits in Crockford Base32, one check symbol per group
// ---------------------------------------------------------------------------

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// 256 bits in symbols of 5 bits (the last one carries 1 bit and 4 zero bits).
const DATA_SYMBOLS: usize = 52;
const GROUP_DATA: usize = 4;
const GROUPS: usize = DATA_SYMBOLS / GROUP_DATA;
const ALL_SYMBOLS: usize = GROUPS * (GROUP_DATA + 1);

/// Luhn mod 32 check symbol of one group: catches any single wrong symbol and almost every swap
/// of two neighbours.
fn check_symbol(group: &[u8]) -> u8 {
    let mut factor = 2u32;
    let mut sum = 0u32;
    for &v in group.iter().rev() {
        let addend = factor * u32::from(v);
        sum += addend / 32 + addend % 32;
        factor = 3 - factor;
    }
    ((32 - sum % 32) % 32) as u8
}

/// `XXXXC-XXXXC-...` (13 groups of 4 symbols and their check symbol).
#[cfg(any(feature = "runtime", test))]
pub(crate) fn encode_recovery_key(key: &[u8; KEY_LEN]) -> Zeroizing<String> {
    let mut values = Zeroizing::new([0u8; DATA_SYMBOLS]);
    for bit in 0..KEY_LEN * 8 {
        if key[bit / 8] & (0x80 >> (bit % 8)) != 0 {
            values[bit / 5] |= 0x10 >> (bit % 5);
        }
    }
    // Sized once: no unwiped copy left by a reallocation.
    let mut out = Zeroizing::new(String::with_capacity(ALL_SYMBOLS + GROUPS));
    for (i, group) in values.chunks(GROUP_DATA).enumerate() {
        if i > 0 {
            out.push('-');
        }
        for &v in group {
            out.push(char::from(ALPHABET[usize::from(v)]));
        }
        out.push(char::from(ALPHABET[usize::from(check_symbol(group))]));
    }
    out
}

fn symbol_value(c: char) -> Option<u8> {
    let c = match c.to_ascii_uppercase() {
        'O' => '0',
        'I' | 'L' => '1',
        c => c,
    };
    ALPHABET
        .iter()
        .position(|&a| char::from(a) == c)
        .and_then(|p| u8::try_from(p).ok())
}

/// Reads a recovery key as typed: any case, with or without hyphens and spaces, `O` for `0`,
/// `I` or `L` for `1`. No error message repeats any of it.
fn decode_recovery_key(text: &str) -> Result<Zeroizing<[u8; KEY_LEN]>> {
    let wrong_length = || {
        CoreError::input(format!(
            "recovery key: expected {GROUPS} groups of {} characters",
            GROUP_DATA + 1
        ))
    };
    let mut symbols = Zeroizing::new([0u8; ALL_SYMBOLS]);
    let mut n = 0;
    for c in text.chars().filter(|c| *c != '-' && !c.is_whitespace()) {
        let v = symbol_value(c)
            .ok_or_else(|| CoreError::input("recovery key: it contains an invalid character"))?;
        *symbols.get_mut(n).ok_or_else(wrong_length)? = v;
        n += 1;
    }
    if n != ALL_SYMBOLS {
        return Err(wrong_length());
    }
    let mut values = Zeroizing::new([0u8; DATA_SYMBOLS]);
    for (i, group) in symbols.chunks(GROUP_DATA + 1).enumerate() {
        let (data, check) = group.split_at(GROUP_DATA);
        if check_symbol(data) != check[0] {
            return Err(CoreError::input(format!(
                "recovery key: typing error in group {}",
                i + 1
            )));
        }
        values[i * GROUP_DATA..(i + 1) * GROUP_DATA].copy_from_slice(data);
    }
    if values[DATA_SYMBOLS - 1] & 0x0f != 0 {
        return Err(CoreError::input(
            "recovery key: typing error in the last group",
        ));
    }
    let mut key = Zeroizing::new([0u8; KEY_LEN]);
    for bit in 0..KEY_LEN * 8 {
        if values[bit / 5] & (0x10 >> (bit % 5)) != 0 {
            key[bit / 8] |= 0x80 >> (bit % 8);
        }
    }
    Ok(key)
}

// ---------------------------------------------------------------------------
// Offline reader
// ---------------------------------------------------------------------------

/// What a backup holds, and what an extraction wrote. Counts only: no content, no name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackupSummary {
    /// When it was made (ms since the Unix epoch), authenticated.
    pub created_at_ms: u64,
    /// Items in the backup.
    pub items: u64,
    /// Hidden items among them.
    pub secrets: u64,
    /// Attached files stored in the backup.
    pub files: u64,
    /// Attached files the device did not have when it made the backup.
    pub files_unavailable: u64,
    /// Items the device could not read, hence not in the backup.
    pub unreadable_skipped: u64,
    /// Items written by [`extract_backup`] (0 after [`verify_backup`]).
    pub items_extracted: u64,
    /// Files written by [`extract_backup`].
    pub files_extracted: u64,
    /// Hidden items left out because secrets were not asked for.
    pub secrets_skipped: u64,
    /// Items left out because their expiry has passed since the backup was made.
    pub expired_skipped: u64,
}

fn storage(what: &str, e: &std::io::Error) -> CoreError {
    CoreError::Storage {
        reason: format!("{what}: {e}"),
    }
}

fn open(backup_dir: &Path, file: &str) -> Result<File> {
    File::open(backup_dir.join(file)).map_err(|e| storage(file, &e))
}

fn read_full(r: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

fn read_manifest(backup_dir: &Path) -> Result<Manifest> {
    let mut bytes = Vec::new();
    open(backup_dir, MANIFEST_FILE)?
        .take(MAX_MANIFEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| storage(MANIFEST_FILE, &e))?;
    let not_one = || CoreError::payload("manifest.json: not the manifest of a Tomi backup");
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return Err(not_one());
    }
    // The version first, from a manifest this build may not otherwise understand.
    #[derive(Deserialize)]
    struct Head {
        format: String,
        version: u32,
    }
    let head: Head = serde_json::from_slice(&bytes).map_err(|_| not_one())?;
    if head.format != BACKUP_FORMAT {
        return Err(not_one());
    }
    if head.version != BACKUP_VERSION {
        return Err(CoreError::payload(format!(
            "backup version {} is not supported by this version of Tomi",
            head.version
        )));
    }
    let m: Manifest = serde_json::from_slice(&bytes).map_err(|_| not_one())?;
    parse_uuid(&m.backup_id, "backup id")?;
    let n = m.parts.len();
    if n == 0 || n > MAX_HISTORY_PARTS as usize || m.part_count as usize != n {
        return Err(CoreError::payload("manifest.json: wrong number of parts"));
    }
    // Only the expected names are ever opened: the manifest is not a source of paths.
    if m.parts
        .iter()
        .enumerate()
        .any(|(i, p)| p.file != part_file(i))
    {
        return Err(CoreError::payload("manifest.json: unexpected part name"));
    }
    Ok(m)
}

/// Decrypts and parses the whole index, handing each entry to `on_entry`. Chunks are authentic
/// as they come; the index is only known to be complete when this returns `Ok`.
fn read_index(
    backup_dir: &Path,
    key: &HistoryKey,
    manifest: &Manifest,
    mut on_entry: impl FnMut(HistoryEntry) -> Result<()>,
) -> Result<HistorySummary> {
    let header = index_header(&manifest.backup_id, manifest.created_at_ms);
    let mut reader = HistoryIndexReader::expecting(header);
    let n = manifest.part_count;
    let mut buf = vec![0u8; CHUNK_CIPHERTEXT_SIZE];
    for (i, part) in (0..n).zip(&manifest.parts) {
        let prefix = B64
            .decode(&part.nonce_prefix)
            .ok()
            .and_then(|p| to_array::<NONCE_PREFIX_LEN>(&p, "nonce prefix").ok())
            .ok_or_else(|| CoreError::payload("manifest.json: invalid nonce prefix"))?;
        let dec = HistoryPartDecryptor::with_prefix(key, &manifest.backup_id, i, n, prefix)?;
        let mut file = open(backup_dir, &part.file)?;
        loop {
            let k = read_full(&mut file, &mut buf).map_err(|e| storage(&part.file, &e))?;
            if k == 0 {
                break;
            }
            let plain = Zeroizing::new(dec.update(&buf[..k])?);
            for entry in reader.feed(&plain)? {
                on_entry(entry)?;
            }
        }
        let tail = Zeroizing::new(dec.finalize()?);
        for entry in reader.feed(&tail)? {
            on_entry(entry)?;
        }
    }
    reader.finish()
}

/// Decrypts one file of the backup into `sink`, authenticating all of it. The blob must have
/// exactly the length the index gives (the padding of §6.7 included): a longer or a shorter one
/// was altered.
fn read_blob(
    backup_dir: &Path,
    item_id: &str,
    index: u32,
    att: &Attachment,
    mut sink: impl FnMut(&[u8]) -> Result<()>,
) -> Result<()> {
    let name = blob_file(&att.blob_id);
    let file = open(backup_dir, &name)?;
    let len = file.metadata().map_err(|e| storage(&name, &e))?.len();
    if len < att.blob_len() {
        return Err(CoreError::StreamTruncated);
    }
    if len > att.blob_len() {
        return Err(CoreError::StreamTrailingData);
    }
    let dec = ChunkDecryptor::new(item_id, index, att)?;
    let mut stream = file.take(att.stream_len());
    let mut buf = vec![0u8; CHUNK_CIPHERTEXT_SIZE];
    loop {
        let n = read_full(&mut stream, &mut buf).map_err(|e| storage(&name, &e))?;
        if n == 0 {
            break;
        }
        let plain = Zeroizing::new(dec.update(&buf[..n])?);
        sink(&plain)?;
    }
    dec.finalize()
}

/// The stored files of one entry, as (slot, attachment to decrypt it with).
fn stored_files(h: &HistoryItem) -> Result<Vec<(u32, Attachment)>> {
    let mut out = Vec::new();
    for i in 0..h.item.attachments.len() {
        let slot = u32::try_from(i).map_err(|_| CoreError::input("too many attachments"))?;
        if h.removed_attachments.contains(&slot) {
            continue;
        }
        if let Some(att) = h.import_attachment(i) {
            out.push((slot, att));
        }
    }
    Ok(out)
}

fn key_of(recovery_key: &str) -> Result<HistoryKey> {
    HistoryKey::from_bytes(decode_recovery_key(recovery_key)?.as_slice())
}

/// Checks a whole backup with its recovery key: every part of the index and every file it names
/// are decrypted and authenticated. Nothing is written anywhere.
pub fn verify_backup(backup_dir: &Path, recovery_key: &str) -> Result<BackupSummary> {
    let key = key_of(recovery_key)?;
    let manifest = read_manifest(backup_dir)?;
    let mut out = BackupSummary {
        created_at_ms: manifest.created_at_ms,
        ..BackupSummary::default()
    };
    let summary = read_index(backup_dir, &key, &manifest, |entry| {
        let HistoryEntry::Item(h) = entry else {
            return Ok(());
        };
        out.items += 1;
        out.secrets += u64::from(is_hidden(&h.item));
        for (slot, att) in stored_files(&h)? {
            read_blob(backup_dir, &h.item.id, slot, &att, |_| Ok(()))?;
            out.files += 1;
        }
        Ok(())
    })?;
    out.files_unavailable = summary.files_unavailable;
    out.unreadable_skipped = summary.skipped_unreadable;
    Ok(out)
}

/// Writes the content of a backup into `out_dir` (which must be empty, or not exist):
/// `items.jsonl`, one item per line, and `files/`. **The result is in clear.** Hidden items and
/// their files are only written with `include_secrets`; items whose expiry has passed are never
/// written. The whole backup is verified before the first byte is written, and a failure removes
/// what had been written.
pub fn extract_backup(
    backup_dir: &Path,
    recovery_key: &str,
    out_dir: &Path,
    include_secrets: bool,
) -> Result<BackupSummary> {
    extract_at(backup_dir, recovery_key, out_dir, include_secrets, now_ms())
}

/// [`extract_backup`] with the time the expiries are compared to.
pub(crate) fn extract_at(
    backup_dir: &Path,
    recovery_key: &str,
    out_dir: &Path,
    include_secrets: bool,
    now: i64,
) -> Result<BackupSummary> {
    let created = check_empty_dir(out_dir)?;
    let verified = verify_backup(backup_dir, recovery_key)?;
    let key = key_of(recovery_key)?;
    let manifest = read_manifest(backup_dir)?;
    if created {
        create_private_dir_all(out_dir)?;
    }
    let written = write_extraction(
        backup_dir,
        &key,
        &manifest,
        out_dir,
        include_secrets,
        now,
        verified,
    );
    if written.is_err() {
        // Only what this call made: the directory was empty.
        let _ = std::fs::remove_file(out_dir.join(ITEMS_FILE));
        let _ = std::fs::remove_dir_all(out_dir.join(FILES_DIR));
        if created {
            let _ = std::fs::remove_dir(out_dir);
        }
    }
    written
}

/// `Ok(true)` when the directory does not exist yet, `Ok(false)` when it is there and empty.
pub(crate) fn check_empty_dir(dir: &Path) -> Result<bool> {
    match std::fs::read_dir(dir) {
        Ok(mut entries) => {
            if entries.next().is_some() {
                return Err(CoreError::input("the destination directory is not empty"));
            }
            Ok(false)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(storage("destination directory", &e)),
    }
}

/// Creates a directory only this user can enter (on Unix; Windows inherits the parent's access).
pub(crate) fn create_private_dir_all(dir: &Path) -> Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir).map_err(|e| storage("directory", &e))
}

/// Whether an item must be held back unless `--include-secrets` is passed.
/// Spec §5.4.2 maps unknown `read_policy` values to `AfterFirstRead`, and contacts already
/// treat both `secret` and `AfterFirstRead` as hidden.
fn is_hidden(item: &Item) -> bool {
    item.secret || item.read_policy == ReadPolicy::AfterFirstRead
}

/// A new file only this user can read; never opens an existing one.
fn create_private_file_raw(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// A new file only this user can read; never opens an existing one.
fn create_private_file(path: &Path) -> Result<File> {
    create_private_file_raw(path).map_err(|e| storage("output file", &e))
}

#[derive(Serialize)]
struct OutItem<'a> {
    id: &'a str,
    created_at_ms: i64,
    expires_at_ms: Option<i64>,
    source_device: &'a str,
    source_device_name: Option<&'a str>,
    secret: bool,
    read_once: bool,
    pinned: bool,
    archived: bool,
    read: bool,
    title: Option<&'a str>,
    text: Option<OutText<'a>>,
    url: Option<&'a str>,
    files: Vec<OutFile<'a>>,
}

#[derive(Serialize)]
struct OutText<'a> {
    plain: &'a str,
    html: Option<&'a str>,
    markdown: Option<&'a str>,
    source_format: &'static str,
}

#[derive(Serialize)]
struct OutFile<'a> {
    name: &'a str,
    mime: &'a str,
    size: u64,
    /// Relative to the output directory; null when the backup does not hold the file.
    path: Option<String>,
}

fn out_item<'a>(h: &'a HistoryItem, device_name: Option<&'a str>) -> OutItem<'a> {
    let item: &Item = &h.item;
    OutItem {
        id: &item.id,
        created_at_ms: item.created_at_ms,
        expires_at_ms: item.expires_at_ms,
        source_device: &item.source_device,
        source_device_name: device_name,
        secret: item.secret,
        read_once: item.read_policy == ReadPolicy::AfterFirstRead,
        pinned: h.pin.is_some_and(|p| p.pinned),
        archived: h.archive.is_some_and(|a| a.archived),
        read: h.read,
        title: item.title.as_deref(),
        text: item.text.as_ref().map(|t| OutText {
            plain: &t.plain,
            html: t.html.as_deref(),
            markdown: t.markdown.as_deref(),
            source_format: match t.source_format {
                SourceFormat::Plain => "plain",
                SourceFormat::Markdown => "markdown",
                SourceFormat::Html => "html",
            },
        }),
        url: item.url.as_deref(),
        files: Vec::new(),
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

fn write_extraction(
    backup_dir: &Path,
    key: &HistoryKey,
    manifest: &Manifest,
    out_dir: &Path,
    include_secrets: bool,
    now: i64,
    mut summary: BackupSummary,
) -> Result<BackupSummary> {
    let items_tmp_path = out_dir.join(format!("{ITEMS_FILE}.tmp"));
    let mut items = create_private_file(&items_tmp_path)?;
    let files_dir: PathBuf = out_dir.join(FILES_DIR);
    create_private_dir_all(&files_dir)?;
    let mut devices: BTreeMap<String, String> = BTreeMap::new();
    let mut names = FileNames::default();
    read_index(backup_dir, key, manifest, |entry| {
        let h = match entry {
            HistoryEntry::Device(d) => {
                devices.insert(d.device_id, d.name);
                return Ok(());
            }
            HistoryEntry::Item(h) => h,
        };
        if h.item.expires_at_ms.is_some_and(|t| now >= t) {
            summary.expired_skipped += 1;
            return Ok(());
        }
        if is_hidden(&h.item) && !include_secrets {
            summary.secrets_skipped += 1;
            return Ok(());
        }
        let stored: BTreeMap<u32, Attachment> = stored_files(&h)?.into_iter().collect();
        let mut line = out_item(&h, devices.get(&h.item.source_device).map(String::as_str));
        for (i, att) in h.item.attachments.iter().enumerate() {
            let slot = u32::try_from(i).map_err(|_| CoreError::input("too many attachments"))?;
            if h.removed_attachments.contains(&slot) {
                continue;
            }
            let path = match stored.get(&slot) {
                None => None,
                Some(stored) => {
                    // Retry with the next numbered name when the filesystem folds two distinct
                    // Unicode forms (e.g. NFC vs NFD on APFS) onto the same entry.
                    let (name, mut out) = loop {
                        let candidate = names.claim(&att.name);
                        match create_private_file_raw(&files_dir.join(&candidate)) {
                            Ok(f) => break (candidate, f),
                            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                            Err(e) => return Err(storage("output file", &e)),
                        }
                    };
                    read_blob(backup_dir, &h.item.id, slot, stored, |plain| {
                        out.write_all(plain).map_err(|e| storage("output file", &e))
                    })?;
                    out.sync_all().map_err(|e| storage("output file", &e))?;
                    summary.files_extracted += 1;
                    Some(format!("{FILES_DIR}/{name}"))
                }
            };
            line.files.push(OutFile {
                name: &att.name,
                mime: &att.mime,
                size: att.size,
                path,
            });
        }
        let mut json =
            Zeroizing::new(serde_json::to_vec(&line).map_err(|_| CoreError::Internal {
                reason: "json serialization failed".into(),
            })?);
        json.push(b'\n');
        items
            .write_all(&json)
            .map_err(|e| storage(ITEMS_FILE, &e))?;
        summary.items_extracted += 1;
        Ok(())
    })?;
    items.sync_all().map_err(|e| storage(ITEMS_FILE, &e))?;
    drop(items);
    std::fs::rename(&items_tmp_path, out_dir.join(ITEMS_FILE))
        .map_err(|e| storage(ITEMS_FILE, &e))?;
    Ok(summary)
}

// ---------------------------------------------------------------------------
// File names: what a sender put in an item never decides where something is written
// ---------------------------------------------------------------------------

/// Longest file name written, in bytes (file systems stop at 255 units).
const MAX_NAME_BYTES: usize = 180;

/// A single path component that is safe on Windows, macOS and Linux.
fn sanitize_file_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = last
        .chars()
        // Controls, and the direction marks that can disguise an extension.
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .map(|c| if "<>:\"|?*".contains(c) { '_' } else { c })
        .collect();
    let trimmed = cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if trimmed.is_empty() {
        return "file".to_owned();
    }
    let (stem, ext) = split_extension(trimmed);
    let mut stem = stem.to_owned();
    let device = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(
        device.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|p| {
        device.strip_prefix(p).is_some_and(|d| {
            d.chars().count() == 1 && d.chars().all(|c| c.is_ascii_digit() || "¹²³".contains(c))
        })
    });
    if reserved {
        stem.insert(0, '_');
    }
    while stem.len() + ext.len() > MAX_NAME_BYTES {
        if stem.pop().is_none() {
            break;
        }
    }
    format!("{stem}{ext}")
}

/// `("report", ".pdf")`; an over-long or absent extension stays in the stem.
fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= 20 => name.split_at(i),
        _ => (name, ""),
    }
}

/// Hands out names that do not collide, case ignored (Windows and macOS file systems).
#[derive(Default)]
struct FileNames(HashSet<String>);

impl FileNames {
    fn claim(&mut self, wanted: &str) -> String {
        let clean = sanitize_file_name(wanted);
        let (stem, ext) = split_extension(&clean);
        let mut name = clean.clone();
        let mut n = 1u32;
        while !self.0.insert(name.to_lowercase()) {
            n += 1;
            name = format!("{stem} ({n}){ext}");
        }
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recovery_key_round_trips_however_it_is_typed() {
        for key in [
            [0u8; KEY_LEN],
            [0xff; KEY_LEN],
            *crate::crypto::random_key().unwrap(),
        ] {
            let text = encode_recovery_key(&key);
            assert_eq!(text.len(), 77);
            assert_eq!(text.split('-').count(), GROUPS);
            assert_eq!(*decode_recovery_key(&text).unwrap(), key);
            let typed = text
                .to_ascii_lowercase()
                .replace('-', " ")
                .replace('0', "o");
            assert_eq!(*decode_recovery_key(&typed).unwrap(), key);
            let typed = text.replace('-', "").replace('1', "l");
            assert_eq!(*decode_recovery_key(&typed).unwrap(), key);
        }
    }

    #[test]
    fn any_single_wrong_symbol_is_caught_by_the_group_check() {
        let key = [0x5au8; KEY_LEN];
        let text = encode_recovery_key(&key);
        for (i, c) in text.char_indices().filter(|(_, c)| *c != '-') {
            for other in ALPHABET.iter().map(|&b| char::from(b)).filter(|&o| o != c) {
                let mut typo: Vec<char> = text.chars().collect();
                typo[i] = other;
                let typo: String = typo.into_iter().collect();
                let e = decode_recovery_key(&typo).unwrap_err();
                assert_eq!(e.code(), "invalid_input");
                assert!(e.to_string().contains("group"), "{e}");
                assert!(!e.to_string().contains(&typo));
            }
        }
    }

    #[test]
    fn a_recovery_key_of_the_wrong_shape_is_refused() {
        let text = encode_recovery_key(&[3; KEY_LEN]);
        let too_long = format!("{}0", *text);
        for bad in ["", "ABC", &text[..text.len() - 1], &too_long] {
            assert_eq!(
                decode_recovery_key(bad).unwrap_err().code(),
                "invalid_input"
            );
        }
        let e = decode_recovery_key(&text.replace(&text[..1], "U")).unwrap_err();
        assert!(e.to_string().contains("invalid character"), "{e}");
    }

    #[test]
    fn a_file_name_stays_one_safe_component() {
        for (given, safe) in [
            ("report.pdf", "report.pdf"),
            ("../../etc/passwd", "passwd"),
            (r"..\..\Windows\System32\evil.dll", "evil.dll"),
            ("/absolute/x", "x"),
            ("C:x.txt", "C_x.txt"),
            ("..", "file"),
            ("a/..", "file"),
            ("", "file"),
            (" . ", "file"),
            ("trailing. . ", "trailing"),
            (".hidden", "hidden"),
            ("a\0b\nc.txt", "abc.txt"),
            ("invoice\u{202e}fdp.exe", "invoicefdp.exe"),
            ("what?<>.txt", "what___.txt"),
            ("CON", "_CON"),
            ("nul.tar.gz", "_nul.tar.gz"),
            ("com1.log", "_com1.log"),
            ("lpt¹", "_lpt¹"),
            ("common.txt", "common.txt"),
            ("été.md", "été.md"),
        ] {
            assert_eq!(sanitize_file_name(given), safe, "{given:?}");
        }
        let long = format!("{}.jpeg", "é".repeat(400));
        let out = sanitize_file_name(&long);
        assert!(
            out.len() <= MAX_NAME_BYTES && out.ends_with(".jpeg"),
            "{out}"
        );
    }

    #[test]
    fn two_files_of_the_same_name_get_two_names() {
        let mut names = FileNames::default();
        assert_eq!(names.claim("a.txt"), "a.txt");
        assert_eq!(names.claim("A.TXT"), "A (2).TXT");
        assert_eq!(names.claim("dir/a.txt"), "a (3).txt");
        assert_eq!(names.claim("a (2).txt"), "a (2) (2).txt");
    }
}
