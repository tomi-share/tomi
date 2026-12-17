//! Automatic cleanup of old items (`format-v1.md` §8.8.6): a **local** setting of this device,
//! off by default. Nothing of it is on the wire, the relay sees nothing and no other device
//! changes: a cleaned up item is exactly one the person deleted "on this device".
//!
//! An item is never deleted without having been **announced** (listed by
//! [`Engine::pending_cleanup`]) for at least [`CLEANUP_NOTICE_MS`] on this device, and only at
//! the end of a sync that succeeded, so that what another device decided (a pin) is applied
//! first. Which items are exempt is decided in one place, `Db::cleanup_candidates`.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::PoisonError;
use std::time::{Duration, SystemTime};

use crate::error::Result;
use crate::runtime::engine::{is_final_state, Active, Crypto, Engine};
use crate::runtime::store::Db;
use crate::{ReceivedItemState, UnreadableReason};

const DAY_MS: i64 = 86_400_000;

/// Age (since it was last written to) past which a partial download is dropped, wanted or not.
const STALE_PARTIAL: Duration = Duration::from_secs(24 * 3_600);

/// How long an item stays announced before it may be deleted.
pub const CLEANUP_NOTICE_MS: i64 = 7 * DAY_MS;

/// `meta` key of the setting. Absent: [`CleanupPeriod::Never`].
const PERIOD_KEY: &str = "cleanup_period";

/// The "delete old items" setting of this device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CleanupPeriod {
    #[default]
    Never,
    TwoWeeks,
    /// 30 days.
    OneMonth,
    /// 90 days.
    ThreeMonths,
}

impl CleanupPeriod {
    /// Age (since `created_at`) at which an item is old enough; `None` for [`Self::Never`].
    pub fn age_ms(self) -> Option<i64> {
        match self {
            CleanupPeriod::Never => None,
            CleanupPeriod::TwoWeeks => Some(14 * DAY_MS),
            CleanupPeriod::OneMonth => Some(30 * DAY_MS),
            CleanupPeriod::ThreeMonths => Some(90 * DAY_MS),
        }
    }

    fn stored(self) -> Option<&'static str> {
        match self {
            CleanupPeriod::Never => None,
            CleanupPeriod::TwoWeeks => Some("2w"),
            CleanupPeriod::OneMonth => Some("1m"),
            CleanupPeriod::ThreeMonths => Some("3m"),
        }
    }

    /// An unknown value (written by a newer build) deletes nothing.
    fn parse(s: &str) -> Self {
        match s {
            "2w" => CleanupPeriod::TwoWeeks,
            "1m" => CleanupPeriod::OneMonth,
            "3m" => CleanupPeriod::ThreeMonths,
            _ => CleanupPeriod::Never,
        }
    }
}

/// An item announced as "about to be deleted".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCleanup {
    pub item_id: String,
    /// From when this device may delete it (the next successful sync after that date does), ms
    /// since the Unix epoch. In the past when nothing has synced since.
    pub delete_at_ms: i64,
}

/// Names and paths of what a directory holds; empty when it is not there.
fn entries(dir: &std::path::Path) -> Result<Vec<(String, PathBuf)>> {
    match std::fs::read_dir(dir) {
        Ok(found) => Ok(found
            .flatten()
            .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
            .collect()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e.into()),
    }
}

fn stored_period(db: &Db<'_>) -> Result<CleanupPeriod> {
    Ok(db
        .meta_get_string(PERIOD_KEY)?
        .map_or(CleanupPeriod::Never, |s| CleanupPeriod::parse(&s)))
}

/// Whether an item created at `created_at_ms` is to be announced under an age limit of `age`:
/// [`CLEANUP_NOTICE_MS`] before it reaches it, so that in the steady state it goes at that age.
fn in_window(created_at_ms: i64, age: i64, now: i64) -> bool {
    now >= created_at_ms
        .saturating_add(age)
        .saturating_sub(CLEANUP_NOTICE_MS)
}

/// Brings the announcements in line with the items: records the ones that just became due for
/// an announcement, forgets those that no longer are (kept, exempt, setting lengthened or off),
/// so that they start over if they come back. Returns the announced items, soonest first.
fn reconcile(db: &Db<'_>, period: CleanupPeriod, now: i64) -> Result<Vec<PendingCleanup>> {
    let Some(age) = period.age_ms() else {
        db.clear_cleanup_notices()?;
        return Ok(Vec::new());
    };
    let mut stale = db.cleanup_notice_ids()?;
    let mut out = Vec::new();
    for c in db.cleanup_candidates()? {
        if !in_window(c.created_at_ms, age, now) {
            continue;
        }
        stale.remove(&c.item_id);
        let announced = match c.announced_at_ms {
            // The first announcement stands, even if it is "in the future" (the clock was set
            // back): that only keeps the item longer.
            Some(at) => at,
            None => {
                db.put_cleanup_notice(&c.item_id, now)?;
                now
            }
        };
        out.push(PendingCleanup {
            delete_at_ms: c
                .created_at_ms
                .saturating_add(age)
                .max(announced.saturating_add(CLEANUP_NOTICE_MS)),
            item_id: c.item_id,
        });
    }
    for id in stale {
        db.delete_cleanup_notice(&id)?;
    }
    out.sort_by(|a, b| (a.delete_at_ms, &a.item_id).cmp(&(b.delete_at_ms, &b.item_id)));
    Ok(out)
}

/// Why nothing may be deleted right now, even though the sync succeeded: a history transfer is
/// still reading or writing items here, or a decision of another device (which may be a pin)
/// is held but cannot be read yet.
fn deletion_must_wait(c: &Crypto, db: &Db<'_>) -> Result<bool> {
    // "posted": everything is on the relay. "received": waits for the user, nothing runs.
    if db
        .transfers()?
        .iter()
        .any(|t| !is_final_state(&t.state) && t.state != "posted" && t.state != "received")
    {
        return Ok(true);
    }
    Ok(db
        .pending_states()?
        .iter()
        .any(|(event_id, seq, _, envelope)| {
            matches!(
                c.ring.open_received_state(envelope, event_id, *seq),
                ReceivedItemState::Unreadable(
                    UnreadableReason::KeyPending | UnreadableReason::UpdateRequired
                )
            )
        }))
}

impl Engine {
    /// Removes the temporary files that nothing will use again: partial downloads
    /// (`dl/<blob_id>.part`) and the staging areas of history transfers (`export/`, `import/`).
    /// Independent of the "delete old items" setting; no item is touched.
    pub(crate) fn sweep_temporary_files(&self) -> Result<()> {
        self.sweep_partial_downloads()?;
        self.sweep_transfer_staging()
    }

    /// A partial download goes when no file wants its blob any more, or when nothing was written
    /// to it for [`STALE_PARTIAL`]; never while a thread downloads that blob.
    fn sweep_partial_downloads(&self) -> Result<()> {
        // Listed before the database is read: a part listed here was created for a row that the
        // read below sees.
        let parts: Vec<(String, PathBuf, bool)> = entries(&self.store.file_path("dl"))?
            .into_iter()
            .filter_map(|(name, path)| {
                let blob_id = name.strip_suffix(".part")?.to_owned();
                let stale = std::fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|at| SystemTime::now().duration_since(at).ok())
                    .is_some_and(|age| age > STALE_PARTIAL);
                Some((blob_id, path, stale))
            })
            .collect();
        if parts.is_empty() {
            return Ok(());
        }
        let wanted: HashSet<String> = self.store.read(|db| db.wanted_blob_ids())?;
        // Held while deleting, so that no download of one of these blobs can start in between.
        let busy = self
            .downloading
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for (blob_id, path, stale) in parts {
            if !busy.contains(&blob_id) && (stale || !wanted.contains(&blob_id)) {
                let _ = std::fs::remove_file(path);
            }
        }
        Ok(())
    }

    /// Everything under `export/` and `import/` that is not the staging area of a transfer that
    /// is still going on.
    fn sweep_transfer_staging(&self) -> Result<()> {
        for role in ["export", "import"] {
            // Same order as above: a transfer has its row before it has a directory.
            let found = entries(&self.store.file_path(role))?;
            if found.is_empty() {
                continue;
            }
            let live: HashSet<String> = self.store.read(|db| {
                Ok(db
                    .transfers()?
                    .into_iter()
                    .filter(|t| t.role == role && !is_final_state(&t.state))
                    .map(|t| t.transfer_id)
                    .collect())
            })?;
            for (name, path) in found {
                if live.contains(&name) {
                    continue;
                }
                // `symlink_metadata`: a link is removed, never followed.
                let _ = if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
                    std::fs::remove_dir_all(&path)
                } else {
                    std::fs::remove_file(&path)
                };
            }
        }
        Ok(())
    }

    /// The setting of this device.
    pub fn cleanup_period(&self) -> Result<CleanupPeriod> {
        self.store.read(stored_period)
    }

    /// Changes the setting. It deletes nothing by itself: the items it now covers are announced
    /// ([`pending_cleanup`](Self::pending_cleanup)) and go at least 7 days later. Turning it off
    /// forgets the announcements. Allowed before the device is in a space.
    pub fn set_cleanup_period(&self, period: CleanupPeriod) -> Result<()> {
        let now = self.cleanup_announce_now();
        self.store.tx(|db| {
            match period.stored() {
                Some(v) => db.meta_set(PERIOD_KEY, v.as_bytes())?,
                None => db.meta_delete(PERIOD_KEY)?,
            }
            reconcile(db, period, now).map(|_| ())
        })?;
        self.notify();
        Ok(())
    }

    /// The items about to be deleted from this device, soonest first. Empty when the setting
    /// is off. Listing an item that just became due announces it: its 7 days start here.
    pub fn pending_cleanup(&self) -> Result<Vec<PendingCleanup>> {
        let now = self.cleanup_announce_now();
        self.store.tx(|db| reconcile(db, stored_period(db)?, now))
    }

    /// How many items `period` would put in [`pending_cleanup`](Self::pending_cleanup) if it
    /// were chosen now: those old enough to be deleted within the next 7 days or so. Changes
    /// nothing.
    pub fn preview_cleanup(&self, period: CleanupPeriod) -> Result<u32> {
        let Some(age) = period.age_ms() else {
            return Ok(0);
        };
        let now = self.cleanup_announce_now();
        self.store.read(|db| {
            let n = db
                .cleanup_candidates()?
                .iter()
                .filter(|c| in_window(c.created_at_ms, age, now))
                .count();
            Ok(u32::try_from(n).unwrap_or(u32::MAX))
        })
    }

    /// "Keep all": pins every item about to be deleted, on all devices like [`pin`](Self::pin).
    /// Returns how many were pinned.
    pub fn keep_pending_cleanup(&self) -> Result<u32> {
        let seen = self.cleanup_announce_now();
        let now = self.clock.now_ms();
        // Nothing to keep needs no space (setting off, device not provisioned).
        if self.pending_cleanup()?.is_empty() {
            return Ok(0);
        }
        let kept = self.with_crypto(|c, db, a| {
            let mut kept = 0u32;
            for p in reconcile(db, stored_period(db)?, seen)? {
                if Self::queue_pin(c, db, a, &p.item_id, true, now)? {
                    kept = kept.saturating_add(1);
                }
            }
            Ok(kept)
        })?;
        if kept > 0 {
            self.notify();
        }
        Ok(kept)
    }

    /// The time an announcement is made at: the later of the device and relay clocks.
    fn cleanup_announce_now(&self) -> i64 {
        self.clock.now_ms().max(self.server_now_ms())
    }

    /// Deletes what is due. **Only** called at the end of a sync that read the whole log and
    /// reached the relay. An item is due when both the device clock and the relay clock say so:
    /// a device clock set forward, or a relay that lies about the time, deletes nothing early.
    pub(crate) fn run_cleanup(&self) -> Result<()> {
        if self.cleanup_period()? == CleanupPeriod::Never || self.blocked().is_some() {
            return Ok(());
        }
        let _serial = self.serial(&self.dispatch_lock);
        let now = self.clock.now_ms();
        let seen = self.cleanup_announce_now();
        let due_before = now.min(self.server_now_ms());
        // One transaction: a pin made meanwhile is either seen here or comes after.
        let (deleted, files, staged) = self.with_crypto(|c, db, _a: &Active| {
            let pending = reconcile(db, stored_period(db)?, seen)?;
            let mut deleted = false;
            let mut files = Vec::new();
            let mut staged = Vec::new();
            if !deletion_must_wait(c, db)? {
                for p in pending.iter().filter(|p| p.delete_at_ms <= due_before) {
                    // Something of this item still has to reach the relay.
                    if !db.ops_for_item(&p.item_id)?.is_empty() {
                        continue;
                    }
                    let (f, s) = Self::remove_item_rows(c, db, &p.item_id, true, now)?;
                    files.extend(f);
                    staged.extend(s);
                    deleted = true;
                }
            }
            Ok((deleted, files, staged))
        })?;
        if deleted {
            self.erase_removed_files(files, staged);
        }
        Ok(())
    }
}
