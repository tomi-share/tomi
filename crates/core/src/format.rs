//! Protocol version numbers and fixed parameters of format v1 (spec §3, §10).

/// Highest item `format` version this build can read and write.
pub const FORMAT_MAX: u32 = 1;
/// Lowest item `format` version this build can still read.
pub const FORMAT_MIN: u32 = 1;
/// REST/WebSocket API version spoken by this build (`/v1/...`).
pub const API_VERSION: u32 = 1;

/// Highest `key_epoch` of a space key: 2^31 − 1. The values `0x8000_0000..=0xFFFF_FFFF`
/// are **reserved** for future key identifiers that are not space key epochs (group or
/// recipient keys, spec §5.8.2). A v1 device never creates, signs, accepts or stores a
/// space key there; a received item or item state announcing such a value stays
/// `KeyPending` (it is never opened with a space key, never deleted).
pub const SPACE_KEY_EPOCH_MAX: u32 = 0x7fff_ffff;

/// Plaintext size of every attachment chunk except the last one (64 KiB).
pub const CHUNK_SIZE: usize = 65_536;
/// Poly1305 tag length appended to every AEAD ciphertext.
pub const TAG_LEN: usize = 16;
/// Ciphertext size of a full (non-last) attachment chunk.
pub const CHUNK_CIPHERTEXT_SIZE: usize = CHUNK_SIZE + TAG_LEN;
/// The padded payload plaintext length is a multiple of this block (spec §5.3).
pub const PAYLOAD_PAD_BLOCK: usize = 256;
/// Maximum padded payload plaintext length (1 MiB), checked on write and read.
pub const MAX_PAYLOAD_LEN: usize = 1_048_576;

// Size limits of one item (`api-v1.md` §2.8). They are not part of the format: a reader accepts
// any number and size of attachments (what a published version could send stays readable); they
// bound what an app offers and what a device queues.

/// Most files the apps let one item carry, and the relay's default `max_blobs_per_item`.
pub const MAX_ITEM_FILES: usize = 32;
/// Largest file the apps let one item carry when their relay says nothing else, plaintext bytes
/// (30 MiB). A relay may take less or more for a space: see [`max_file_len`].
pub const MAX_ITEM_FILE_BYTES: u64 = 31_457_280;
/// Largest sum of the files of one item, plaintext bytes (100 MiB). Their blobs fit
/// [`DEFAULT_MAX_ITEM_BLOB_BYTES`], however many files there are (up to [`MAX_ITEM_FILES`]).
pub const MAX_ITEM_FILES_BYTES: u64 = 104_857_600;
/// What a blob limit leaves for the encryption overhead of one file: a relay that takes files of
/// `n` bytes announces `n` plus this as `max_blob_bytes`.
pub const BLOB_OVERHEAD_BYTES: u64 = 65_536;
/// The relay's default `max_blob_bytes`: [`MAX_ITEM_FILE_BYTES`] and [`BLOB_OVERHEAD_BYTES`].
pub const DEFAULT_MAX_BLOB_BYTES: u64 = MAX_ITEM_FILE_BYTES + BLOB_OVERHEAD_BYTES;
/// The relay's default `max_item_blob_bytes`, the sum of the blobs of one item: 100 MiB and
/// 256 KiB.
pub const DEFAULT_MAX_ITEM_BLOB_BYTES: u64 = 105_119_744;

/// Largest file an app offers to a relay that announces `max_blob_bytes`, plaintext bytes: never
/// above what one item holds in all ([`MAX_ITEM_FILES_BYTES`]).
pub fn max_file_len(max_blob_bytes: u64) -> u64 {
    max_blob_bytes
        .saturating_sub(BLOB_OVERHEAD_BYTES)
        .min(MAX_ITEM_FILES_BYTES)
}

/// `true` if this build can open an envelope of the given `format`.
pub fn is_format_supported(format: u32) -> bool {
    (FORMAT_MIN..=FORMAT_MAX).contains(&format)
}

/// Effective format of the space (PROJECT.md §6): the smallest `format_max` announced
/// by the active devices. Returns `None` if no device is active.
pub fn effective_format(active_format_max: &[u32]) -> Option<u32> {
    active_format_max.iter().copied().min()
}

/// Size in bytes of the encrypted blob of an attachment of `size` plaintext bytes
/// (spec §6.4). Lets the relay or a client check a blob length before downloading it.
pub fn encrypted_attachment_len(size: u64) -> u64 {
    let chunk = CHUNK_SIZE as u64;
    let chunks = if size == 0 { 1 } else { size.div_ceil(chunk) };
    // `size` may come from another device's payload (any u64): never overflow on it. The
    // product cannot overflow (`chunks` is at most 2^48).
    size.saturating_add(chunks * TAG_LEN as u64)
}

/// Every file of at most this many bytes is announced to the relay with this length.
pub const PADDED_FILE_MIN: u64 = 4_096;

/// Length a file of `size` bytes is padded to on the relay (spec §6.7): the Padmé rule, at least
/// [`PADDED_FILE_MIN`]. Above 64 KiB it adds at most 3.2 % (about 1 % on average).
pub fn padded_file_len(size: u64) -> u64 {
    padded_file_len_finer(size, 0)
}

/// [`padded_file_len`] with steps `2^finer` times smaller, for files that would not fit the limits
/// of the relay otherwise.
pub(crate) fn padded_file_len_finer(size: u64, finer: u32) -> u64 {
    if size <= PADDED_FILE_MIN {
        return PADDED_FILE_MIN;
    }
    // Padmé: the length keeps as many significant bits as its exponent needs to be written.
    let exponent = size.ilog2();
    let significant = exponent.ilog2() + 1 + finer;
    let step = 1u64 << exponent.saturating_sub(significant);
    size.checked_next_multiple_of(step).unwrap_or(size)
}

/// Number of times the step of the padding may be halved to fit a total, before doing without.
const PADDING_REDUCTIONS: u32 = 8;

/// How much the files of one item, or of one history transfer, are padded (spec §6.7): as much as
/// the limits of the relay leave room for. Padding never makes a file be refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PaddingLevel {
    /// `None`: no padding.
    finer: Option<u32>,
    max_blob: u64,
}

impl PaddingLevel {
    /// The largest padding with which the blobs of files of these `sizes` hold in `max_total`.
    pub(crate) fn fitting(sizes: &[u64], max_blob: u64, max_total: u64) -> Self {
        (0..=PADDING_REDUCTIONS)
            .map(|finer| Self {
                finer: Some(finer),
                max_blob,
            })
            .find(|level| {
                let total = sizes
                    .iter()
                    .map(|s| level.blob_len(*s))
                    .fold(0, u64::saturating_add);
                total <= max_total
            })
            .unwrap_or(Self {
                finer: None,
                max_blob,
            })
    }

    /// Length of the blob of a file of `size` bytes, never below its chunks.
    pub(crate) fn blob_len(self, size: u64) -> u64 {
        let exact = encrypted_attachment_len(size);
        self.finer.map_or(exact, |finer| {
            encrypted_attachment_len(padded_file_len_finer(size, finer))
                .min(self.max_blob)
                .max(exact)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_padding_gives_way_to_the_limits() {
        let mib = 1 << 20;
        let fit = |sizes: &[u64], max_total| {
            let level = PaddingLevel::fitting(sizes, DEFAULT_MAX_BLOB_BYTES, max_total);
            let blobs: Vec<u64> = sizes.iter().map(|s| level.blob_len(*s)).collect();
            assert!(blobs
                .iter()
                .zip(sizes)
                .all(|(b, s)| *b >= encrypted_attachment_len(*s) && *b <= DEFAULT_MAX_BLOB_BYTES));
            (level.finer, blobs.iter().sum::<u64>())
        };
        // Room for everything: the full padding.
        assert_eq!(
            fit(&[5_000, 100], DEFAULT_MAX_ITEM_BLOB_BYTES),
            (Some(0), 5_136 + 4_112)
        );
        // Accepted without padding, too large with the full one: a smaller one.
        let six = [17_400_000u64; 6];
        let (finer, total) = fit(&six, DEFAULT_MAX_ITEM_BLOB_BYTES);
        assert!(finer.is_some_and(|f| f > 0), "{finer:?}");
        assert!(total <= DEFAULT_MAX_ITEM_BLOB_BYTES);
        // The largest item of the apps fits with its padding.
        assert_eq!(fit(&[25 * mib; 4], DEFAULT_MAX_ITEM_BLOB_BYTES).0, Some(0));
        // No room at all: the exact lengths.
        assert_eq!(fit(&[2_000], 2_016), (None, 2_016));
        // A relay with a low limit per file: the padding stops there.
        let low = PaddingLevel::fitting(&[70_000], 70_100, u64::MAX);
        assert_eq!(low.blob_len(70_000), 70_100);
    }

    #[test]
    fn padded_lengths() {
        for (size, padded) in [
            (0, 4_096),
            (1, 4_096),
            (4_096, 4_096),
            (4_097, 4_352),
            (5_000, 5_120),
            (65_536, 65_536),
            (65_537, 67_584),
            (3_700_123, 3_735_552),
            (MAX_ITEM_FILE_BYTES - 1, MAX_ITEM_FILE_BYTES),
            (MAX_ITEM_FILE_BYTES, MAX_ITEM_FILE_BYTES),
            (u64::MAX, u64::MAX),
        ] {
            assert_eq!(padded_file_len(size), padded, "{size}");
        }
        let mut size = 65_536u64;
        while size < 1 << 32 {
            let padded = padded_file_len(size);
            assert!(padded >= size && (padded - size) * 32 <= size, "{size}");
            assert_eq!(padded_file_len(padded), padded, "stable: {size}");
            assert!(padded_file_len_finer(size, 3) <= padded, "{size}");
            size += size / 7 + 1;
        }
    }

    #[test]
    fn format_range_is_coherent() {
        const { assert!(FORMAT_MIN <= FORMAT_MAX) };
        assert!(is_format_supported(1));
        assert!(!is_format_supported(0));
        assert!(!is_format_supported(FORMAT_MAX + 1));
    }

    #[test]
    fn effective_format_is_min() {
        assert_eq!(effective_format(&[3, 1, 2]), Some(1));
        assert_eq!(effective_format(&[]), None);
    }

    #[test]
    fn blob_len() {
        assert_eq!(encrypted_attachment_len(0), 16);
        assert_eq!(encrypted_attachment_len(65_536), 65_552);
        assert_eq!(encrypted_attachment_len(65_537), 65_537 + 32);
        // A size announced by a payload is not trusted: no overflow, no wrap-around.
        assert_eq!(encrypted_attachment_len(u64::MAX), u64::MAX);
    }

    #[test]
    fn what_the_apps_offer_fits_the_default_limits_of_the_relay() {
        assert_eq!(MAX_ITEM_FILE_BYTES, 30 * 1024 * 1024);
        assert_eq!(MAX_ITEM_FILES_BYTES, 100 * 1024 * 1024);
        assert!(encrypted_attachment_len(MAX_ITEM_FILE_BYTES) <= DEFAULT_MAX_BLOB_BYTES);
        assert_eq!(max_file_len(DEFAULT_MAX_BLOB_BYTES), MAX_ITEM_FILE_BYTES);
        // A relay that still announces the former default keeps its 25 MiB.
        assert_eq!(max_file_len(26_279_936), 25 * 1024 * 1024);
        assert_eq!(max_file_len(u64::MAX), MAX_ITEM_FILES_BYTES);
        assert_eq!(max_file_len(0), 0);
        // The largest file of a relay fits the blob it announces, up to the item total.
        assert!(
            encrypted_attachment_len(MAX_ITEM_FILES_BYTES)
                <= MAX_ITEM_FILES_BYTES + BLOB_OVERHEAD_BYTES
        );
        // Each file costs one tag per chunk, and its last chunk may be a partial one: whatever the
        // split, the blobs of an item weigh at most this.
        let n = MAX_ITEM_FILES as u64;
        let worst =
            MAX_ITEM_FILES_BYTES + (MAX_ITEM_FILES_BYTES / CHUNK_SIZE as u64 + n) * TAG_LEN as u64;
        assert!(worst <= DEFAULT_MAX_ITEM_BLOB_BYTES, "{worst}");
    }
}
