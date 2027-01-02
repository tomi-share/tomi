//! Size limits: 30 Mo per file (the relay may set another one for a space), 100 Mo per item.
//! "Mo" is computed in MiB (1 Mo = 1 048 576 octets).

use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;

// What every app offers (spec/api-v1.md section 2.8), from the core. The core checks the files
// again against the limits the relay announced, which may be lower.
pub const DEFAULT_MAX_FILE_BYTES: u64 = tomi_core::MAX_ITEM_FILE_BYTES;

/// The largest file of this space, as the core last said ([`set_max_file_bytes`]).
static MAX_FILE_BYTES: AtomicU64 = AtomicU64::new(DEFAULT_MAX_FILE_BYTES);

pub fn max_file_bytes() -> u64 {
    MAX_FILE_BYTES.load(Ordering::Relaxed)
}

/// [`max_file_bytes`] in Mo, rounded down, for the messages.
pub fn max_file_mb() -> u64 {
    max_file_bytes() / (1024 * 1024)
}

/// Follows what the relay announced for the space.
pub fn set_max_file_bytes(bytes: u64) {
    MAX_FILE_BYTES.store(bytes, Ordering::Relaxed);
}
/// The largest file of an offer to a contact, whatever the space accepts for its own items.
pub const MAX_OFFER_FILE_BYTES: u64 = tomi_core::MAX_OFFER_FILE_BYTES;
pub const MAX_ITEM_BYTES: u64 = tomi_core::MAX_ITEM_FILES_BYTES;
pub const MAX_FILES_PER_ITEM: usize = tomi_core::MAX_ITEM_FILES;

/// Maximum *padded* payload plaintext of one item: everything that is not a file body
/// (title, url, text in all its flavours, attachment metadata and thumbnails) shares this
/// budget. Mirrors `MAX_PAYLOAD_LEN` of `crates/core`
/// (`format.rs`, spec/format-v1.md section 5.3). Not defined here: only aligned.
pub const MAX_PAYLOAD_BYTES: usize = 1_048_576;
/// The payload is padded to a multiple of this block, with at least one marker byte
/// (`PAYLOAD_PAD_BLOCK` in `crates/core`).
pub const PAYLOAD_PAD_BLOCK: usize = 256;

/// Longest retention the relay accepts: `max_ttl_secs` = 2 592 000 s = 30 days
/// (spec/api-v1.md section 2.8). A fixed duration chosen by the user never exceeds it.
pub const MAX_TTL_MS: i64 = 2_592_000 * 1000;

/// True when a serialized payload of `json_len` bytes still fits once padded.
pub fn payload_fits(json_len: usize) -> bool {
    (json_len / PAYLOAD_PAD_BLOCK + 1) * PAYLOAD_PAD_BLOCK <= MAX_PAYLOAD_BYTES
}

/// Length of `s` once JSON-encoded (quotes and escapes included), without allocating a copy.
pub fn json_len(s: &str) -> usize {
    let mut len = 2;
    for &b in s.as_bytes() {
        len += match b {
            b'"' | b'\\' | 0x08 | 0x0C | b'\n' | b'\r' | b'\t' => 2,
            0x00..=0x1F => 6,
            _ => 1,
        };
    }
    len
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileCandidate {
    pub name: String,
    pub size: u64,
    pub is_file: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RejectReason {
    /// Larger than the largest file of the space.
    TooLarge,
    /// Accepting it would push the item above 100 Mo.
    ItemTotalExceeded,
    /// Folders and other non-files.
    NotAFile,
    /// More than the allowed number of files in one item.
    TooMany,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rejection {
    pub name: String,
    pub size: u64,
    pub reason: RejectReason,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct FileCheck {
    /// Indices (into the input slice) of the accepted candidates, in order.
    pub accepted: Vec<usize>,
    pub rejected: Vec<Rejection>,
}

/// Checks candidates one by one: a refused file does not affect the others.
/// `existing_total` / `existing_count` are what the draft already contains.
pub fn check_files(
    existing_total: u64,
    existing_count: usize,
    candidates: &[FileCandidate],
) -> FileCheck {
    let mut out = FileCheck::default();
    let mut total = existing_total;
    let mut count = existing_count;
    for (i, c) in candidates.iter().enumerate() {
        let reason = if !c.is_file {
            Some(RejectReason::NotAFile)
        } else if c.size > max_file_bytes() {
            Some(RejectReason::TooLarge)
        } else if count >= MAX_FILES_PER_ITEM {
            Some(RejectReason::TooMany)
        } else if total + c.size > MAX_ITEM_BYTES {
            Some(RejectReason::ItemTotalExceeded)
        } else {
            None
        };
        match reason {
            Some(reason) => out.rejected.push(Rejection {
                name: c.name.clone(),
                size: c.size,
                reason,
            }),
            None => {
                total += c.size;
                count += 1;
                out.accepted.push(i);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1024 * 1024;

    fn file(name: &str, size: u64) -> FileCandidate {
        FileCandidate {
            name: name.into(),
            size,
            is_file: true,
        }
    }

    #[test]
    fn exactly_30_mo_is_accepted_and_one_byte_more_is_refused() {
        let r = check_files(0, 0, &[file("a", 30 * MB), file("b", 30 * MB + 1)]);
        assert_eq!(r.accepted, vec![0]);
        assert_eq!(r.rejected.len(), 1);
        assert_eq!(r.rejected[0].name, "b");
        assert_eq!(r.rejected[0].reason, RejectReason::TooLarge);
    }

    #[test]
    fn oversized_file_does_not_affect_the_others() {
        let r = check_files(
            0,
            0,
            &[file("a", MB), file("big", 31 * MB), file("c", 2 * MB)],
        );
        assert_eq!(r.accepted, vec![0, 2]);
        assert_eq!(r.rejected.len(), 1);
        assert_eq!(r.rejected[0].size, 31 * MB);
    }

    #[test]
    fn item_total_is_capped_at_100_mo() {
        let files: Vec<_> = (0..5).map(|i| file(&format!("f{i}"), 25 * MB)).collect();
        let r = check_files(0, 0, &files);
        assert_eq!(r.accepted, vec![0, 1, 2, 3]);
        assert_eq!(r.rejected[0].reason, RejectReason::ItemTotalExceeded);
    }

    #[test]
    fn existing_draft_content_counts_towards_the_item_total() {
        let r = check_files(90 * MB, 3, &[file("a", 11 * MB), file("b", 10 * MB)]);
        assert_eq!(r.accepted, vec![1]);
        assert_eq!(r.rejected[0].reason, RejectReason::ItemTotalExceeded);
    }

    #[test]
    fn folders_are_refused() {
        let r = check_files(
            0,
            0,
            &[FileCandidate {
                name: "dir".into(),
                size: 0,
                is_file: false,
            }],
        );
        assert!(r.accepted.is_empty());
        assert_eq!(r.rejected[0].reason, RejectReason::NotAFile);
    }

    #[test]
    fn payload_budget_matches_the_padded_limit() {
        // 1 MiB of JSON would pad to 1 MiB + 256: refused. One byte less fits exactly.
        assert!(payload_fits(MAX_PAYLOAD_BYTES - 1));
        assert!(!payload_fits(MAX_PAYLOAD_BYTES));
        assert!(payload_fits(0));
    }

    #[test]
    fn max_ttl_is_thirty_days() {
        assert_eq!(MAX_TTL_MS, 30 * 24 * 3_600 * 1000);
    }

    #[test]
    fn file_count_is_bounded() {
        assert_eq!(MAX_FILES_PER_ITEM, 32);
        assert_eq!((max_file_bytes(), MAX_ITEM_BYTES), (30 * MB, 100 * MB));
        let r = check_files(0, MAX_FILES_PER_ITEM, &[file("a", 1)]);
        assert_eq!(r.rejected[0].reason, RejectReason::TooMany);
    }

    #[test]
    fn json_len_matches_serde_json_without_allocating() {
        for b in 0u8..=127 {
            let s = String::from(b as char);
            assert_eq!(
                json_len(&s),
                serde_json::to_string(&s).unwrap().len(),
                "byte {b:#04x}"
            );
        }
        for s in [
            "",
            "hello",
            "café 🚀 日本語",
            "line1\nline2\t\"quoted\"\\slash/\u{0000}\u{001F}\u{2028}\u{2029}",
        ] {
            assert_eq!(
                json_len(s),
                serde_json::to_string(s).unwrap().len(),
                "{s:?}"
            );
        }
    }
}
