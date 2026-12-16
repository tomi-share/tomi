//! Padding of the files on the relay (`format-v1.md` §6.7): random bytes after the last chunk of a
//! blob, so that its length no longer gives the exact size of the file.
//!
//! The padding is written in the encrypted copy on the disk, which is also what is uploaded: an
//! interrupted upload resumes with the same bytes, and the copy a receiver keeps is the blob as it
//! was downloaded. So **every reader of an encrypted copy goes through [`open_stream`]**, which
//! stops where the padding begins.

use std::fs::{File, OpenOptions};
use std::io::{Read, Take, Write};
use std::path::Path;

use crate::error::Result;
use crate::item::Attachment;

/// Opens the encrypted copy of `att` and gives its chunks only, without the padding.
pub(crate) fn open_stream(path: &Path, att: &Attachment) -> Result<Take<File>> {
    Ok(File::open(path)?.take(att.stream_len()))
}

/// Appends random bytes to an encrypted copy that ends with its last chunk, up to `blob_len`.
/// Returns the `blob_size` to announce, `None` when nothing was added.
pub(crate) fn pad_copy(path: &Path, blob_len: u64) -> Result<Option<u64>> {
    let mut out = OpenOptions::new().append(true).open(path)?;
    let mut missing = blob_len.saturating_sub(out.metadata()?.len());
    if missing == 0 {
        return Ok(None);
    }
    while missing > 0 {
        let block = crate::crypto::random_array::<4_096>()?;
        let n = usize::try_from(missing.min(block.len() as u64)).unwrap_or(block.len());
        out.write_all(&block[..n])?;
        missing -= n as u64;
    }
    out.sync_all()?;
    Ok(Some(blob_len))
}
