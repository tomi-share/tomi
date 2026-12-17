//! Free disk space guard (`EngineConfig::min_free_disk_bytes`).
//!
//! It only holds back what writes **file contents**: the download of an attachment, its decrypted
//! copy, and the download and export steps of a history transfer. Revocations, key rotations,
//! tombstones, leaving a space and the sync of envelopes are a few kilobytes and are never held
//! back: a full disk must not keep a removed device in the space.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::{CoreError, Result};
use crate::runtime::diagnostics::Domain;
use crate::runtime::engine::Engine;

/// Free space kept on the filesystem of the files directory, on top of what is about to be written.
pub const DEFAULT_MIN_FREE_DISK_BYTES: u64 = 100 * 1024 * 1024;

/// Free space of the filesystem holding a directory.
pub trait DiskProbe: std::fmt::Debug + Send + Sync {
    fn available_bytes(&self, dir: &Path) -> u64;
}

/// The real filesystem.
#[derive(Debug, Default, Clone, Copy)]
pub struct RealDisk;

impl DiskProbe for RealDisk {
    fn available_bytes(&self, dir: &Path) -> u64 {
        // Like the relay (`apps/relay/src/disk.rs`): an unreadable probe is not a full disk. The
        // write itself fails if the disk really is full.
        fs4::available_space(dir).unwrap_or(u64::MAX)
    }
}

/// A probe whose answer the caller sets (tests).
#[derive(Debug)]
pub struct FixedDisk(AtomicU64);

impl FixedDisk {
    pub fn new(bytes: u64) -> Self {
        Self(AtomicU64::new(bytes))
    }

    pub fn set(&self, bytes: u64) {
        self.0.store(bytes, Ordering::SeqCst);
    }
}

impl DiskProbe for FixedDisk {
    fn available_bytes(&self, _dir: &Path) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

impl Engine {
    /// Free space of the filesystem of the files directory.
    pub(crate) fn free_disk_bytes(&self) -> u64 {
        self.cfg.disk.available_bytes(self.store.files_dir())
    }

    /// Refuses ([`CoreError::InsufficientSpace`]) to write `required` bytes of file content if
    /// less than `min_free_disk_bytes` would be left.
    pub(crate) fn ensure_free_space(&self, required: u64) -> Result<()> {
        if self.free_disk_bytes() < required.saturating_add(self.cfg.min_free_disk_bytes) {
            self.note_change(Domain::Disk, "insufficient_space");
            return Err(CoreError::InsufficientSpace);
        }
        Ok(())
    }
}
