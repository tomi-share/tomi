//! Padding of the files on the relay (`format-v1.md` §6.7): random bytes after the last chunk of a
//! blob, so that its length no longer gives the exact size of the file.
//!
//! The padding is written in the encrypted copy on the disk, which is also what is uploaded: an
//! interrupted upload resumes with the same bytes, and the copy a receiver keeps is the blob as it
//! was downloaded. So **every reader of an encrypted copy goes through [`open_stream`]**, which
//! stops where the padding begins.

use std::fs::File;
use std::io::{Read, Take};
use std::path::Path;

use crate::error::Result;
use crate::item::Attachment;

/// Opens the encrypted copy of `att` and gives its chunks only, without the padding.
pub(crate) fn open_stream(path: &Path, att: &Attachment) -> Result<Take<File>> {
    Ok(File::open(path)?.take(att.stream_len()))
}
