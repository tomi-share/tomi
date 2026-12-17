//! Automatic cleanup of old items (`format-v1.md` §8.8.6): a **local** setting of this device,
//! off by default. No state of it is on the wire and no other device changes: a cleaned up item
//! is one the person deleted "on this device".
//!
//! An item is never deleted before the app has **shown** its notice
//! ([`Engine::mark_cleanup_shown`]) and [`CLEANUP_NOTICE_MS`] have passed since a successful
//! sync dated it, and only at the end of such a sync with nothing left to read in the log, so
//! that what another device decided (a pin) is applied first. Which items are exempt is decided
//! in one place, `Db::cleanup_candidates`. It deletes user data: in doubt, the item is kept.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::PoisonError;
use std::time::{Duration, SystemTime};

use crate::error::Result;
use crate::runtime::engine::{is_final_state, Active, Crypto, Engine};
use crate::runtime::store::{CleanupCandidate, CleanupStart, Db};
use crate::{ReceivedItemState, UnreadableReason};

const DAY_MS: i64 = 86_400_000;

/// Age (since it was last written to) past which a partial download is dropped, wanted or not.
const STALE_PARTIAL: Duration = Duration::from_secs(24 * 3_600);

/// How long after its notice an item may be deleted.
pub const CLEANUP_NOTICE_MS: i64 = 7 * DAY_MS;

/// Most items deleted by one sync; the rest goes with the next ones.
pub(crate) const CLEANUP_MAX_PER_RUN: usize = 50;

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
    /// Age at which an item is old enough; `None` for [`Self::Never`].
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

/// An item about to be deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingCleanup {
    pub item_id: String,
    /// From when this device may delete it (the next successful sync after that date does), ms
    /// since the Unix epoch, on the device clock. `None` while its week has not started: the app
    /// has not reported the notice as shown, or no sync has succeeded since.
    pub delete_at_ms: Option<i64>,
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

/// Whether an item aged from `aged_from_ms` is to be listed under an age limit of `age`:
/// [`CLEANUP_NOTICE_MS`] before it reaches it, so that in the steady state it goes at that age.
fn in_window(aged_from_ms: i64, age: i64, now: i64) -> bool {
    now >= aged_from_ms
        .saturating_add(age)
        .saturating_sub(CLEANUP_NOTICE_MS)
}

/// The items to list, oldest first. Forgets the notices of the items that no longer are among
/// them (kept, exempt, setting lengthened or off), so that they start over if they come back.
/// It never records a notice.
fn reconcile(db: &Db<'_>, period: CleanupPeriod, now: i64) -> Result<Vec<CleanupCandidate>> {
    let Some(age) = period.age_ms() else {
        db.clear_cleanup_notices()?;
        return Ok(Vec::new());
    };
    let mut listed = db.cleanup_candidates()?;
    listed.retain(|c| in_window(c.aged_from_ms, age, now));
    listed.sort_by(|a, b| (a.aged_from_ms, &a.item_id).cmp(&(b.aged_from_ms, &b.item_id)));
    let mut stale = db.cleanup_notice_ids()?;
    for c in &listed {
        stale.remove(&c.item_id);
    }
    for id in stale {
        db.delete_cleanup_notice(&id)?;
    }
    Ok(listed)
}

/// Whether an item may be deleted now: old enough by both clocks, and its week, started by a
/// sync, has passed on **each** of them. A device clock set forward, or a relay that lies about
/// the time, therefore shortens nothing.
fn is_due(c: &CleanupCandidate, age: i64, device_now: i64, relay_now: i64) -> bool {
    let Some(start) = c.notice.and_then(|n| n.started) else {
        return false;
    };
    c.aged_from_ms.saturating_add(age) <= device_now.min(relay_now)
        && device_now >= start.device_ms.saturating_add(CLEANUP_NOTICE_MS)
        && relay_now >= start.relay_ms.saturating_add(CLEANUP_NOTICE_MS)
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

    /// Changes the setting. It deletes nothing by itself: the items it now covers are listed by
    /// [`pending_cleanup`](Self::pending_cleanup), and go no sooner than 7 days after their
    /// notice was shown. Turning it off forgets the notices. Allowed before the device is in a
    /// space.
    pub fn set_cleanup_period(&self, period: CleanupPeriod) -> Result<()> {
        let now = self.cleanup_now();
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
    /// is off. Listing them starts nothing: see [`mark_cleanup_shown`](Self::mark_cleanup_shown).
    pub fn pending_cleanup(&self) -> Result<Vec<PendingCleanup>> {
        let now = self.cleanup_now();
        // To express the date the relay clock gives on the device clock.
        let offset = self.server_now_ms().saturating_sub(self.clock.now_ms());
        self.store.tx(|db| {
            let period = stored_period(db)?;
            let age = period.age_ms().unwrap_or(0);
            let mut out: Vec<PendingCleanup> = reconcile(db, period, now)?
                .into_iter()
                .map(|c| PendingCleanup {
                    delete_at_ms: c.notice.and_then(|n| n.started).map(|s| {
                        c.aged_from_ms.saturating_add(age).max(
                            s.device_ms
                                .max(s.relay_ms.saturating_sub(offset))
                                .saturating_add(CLEANUP_NOTICE_MS),
                        )
                    }),
                    item_id: c.item_id,
                })
                .collect();
            // Stable: the items with no date yet stay last, oldest first.
            out.sort_by_key(|p| p.delete_at_ms.unwrap_or(i64::MAX));
            Ok(out)
        })
    }

    /// The app reports that it **showed** the person the notice for these items (ids from
    /// [`pending_cleanup`](Self::pending_cleanup)): only then can they be deleted, 7 days after
    /// the next successful sync. Call it from what is on screen, never from background work.
    /// Ids that are not listed are ignored, and reporting an item again changes nothing.
    pub fn mark_cleanup_shown(&self, item_ids: &[String]) -> Result<()> {
        let now = self.cleanup_now();
        let shown: HashSet<&str> = item_ids.iter().map(String::as_str).collect();
        self.store.tx(|db| {
            for c in reconcile(db, stored_period(db)?, now)? {
                if shown.contains(c.item_id.as_str()) {
                    db.put_cleanup_notice(&c.item_id)?;
                }
            }
            Ok(())
        })
    }

    /// How many items `period` would put in [`pending_cleanup`](Self::pending_cleanup) if it
    /// were chosen now: those old enough to be deleted within the next 7 days or so. Changes
    /// nothing.
    pub fn preview_cleanup(&self, period: CleanupPeriod) -> Result<u32> {
        let Some(age) = period.age_ms() else {
            return Ok(0);
        };
        let now = self.cleanup_now();
        self.store.read(|db| {
            let n = db
                .cleanup_candidates()?
                .iter()
                .filter(|c| in_window(c.aged_from_ms, age, now))
                .count();
            Ok(u32::try_from(n).unwrap_or(u32::MAX))
        })
    }

    /// "Keep all": pins every item about to be deleted, on all devices like [`pin`](Self::pin).
    /// Returns how many were pinned.
    pub fn keep_pending_cleanup(&self) -> Result<u32> {
        let listed_at = self.cleanup_now();
        let now = self.clock.now_ms();
        // Nothing to keep needs no space (setting off, device not provisioned).
        if self.pending_cleanup()?.is_empty() {
            return Ok(0);
        }
        let kept = self.with_crypto(|c, db, a| {
            let mut kept = 0u32;
            for item in reconcile(db, stored_period(db)?, listed_at)? {
                if Self::queue_pin(c, db, a, &item.item_id, true, now)? {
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

    /// The time the lists are built at: the earlier of the device and estimated relay clocks.
    fn cleanup_now(&self) -> i64 {
        self.clock.now_ms().min(self.server_now_ms())
    }

    /// Starts the week of the shown notices and deletes what is due, unless the log grew
    /// meanwhile. **Only** called at the end of a sync that read the whole log and reached the
    /// relay.
    pub(crate) fn run_cleanup(&self) -> Result<()> {
        if self.cleanup_period()? == CleanupPeriod::Never || self.blocked().is_some() {
            return Ok(());
        }
        let listed_at = self.cleanup_now();
        let any_shown = self.store.tx(|db| {
            Ok(reconcile(db, stored_period(db)?, listed_at)?
                .iter()
                .any(|c| c.notice.is_some()))
        })?;
        // Nothing to date or delete: the relay is not asked for the time.
        if !any_shown {
            return Ok(());
        }
        // Asked now: the offset kept since the session opened is wrong as soon as someone
        // changes the device clock.
        let space = self.authed(|| self.transport.space())?;
        let relay_now = space.server_time_ms;
        let _serial = self.serial(&self.dispatch_lock);
        let device_now = self.clock.now_ms();
        // One transaction: a pin made meanwhile is either seen here or comes after.
        let (deleted, files, staged) = self.with_crypto(|c, db, _a: &Active| {
            let mut deleted = false;
            let mut files = Vec::new();
            let mut staged = Vec::new();
            let period = stored_period(db)?;
            db.start_cleanup_notices(CleanupStart {
                device_ms: device_now,
                relay_ms: relay_now,
            })?;
            let listed = reconcile(db, period, device_now.min(relay_now))?;
            let Some(age) = period.age_ms() else {
                return Ok((deleted, files, staged));
            };
            // Something reached the relay since the log was read, maybe a pin: the next sync
            // reads it first.
            if space.head_seq == db.cursor()? && !deletion_must_wait(c, db)? {
                let mut count = 0;
                for item in listed
                    .iter()
                    .filter(|i| is_due(i, age, device_now, relay_now))
                {
                    if count == CLEANUP_MAX_PER_RUN {
                        break;
                    }
                    // Something of this item still has to reach the relay.
                    if !db.ops_for_item(&item.item_id)?.is_empty() {
                        continue;
                    }
                    // A release is owed only for a file the relay still holds for this device.
                    let release = db
                        .remote_file_expiry(&item.item_id)?
                        .is_some_and(|expires| expires > relay_now);
                    let (f, s) = Self::remove_item_rows(c, db, &item.item_id, release, device_now)?;
                    files.extend(f);
                    staged.extend(s);
                    deleted = true;
                    count += 1;
                }
            }
            Ok((deleted, files, staged))
        })?;
        if deleted {
            self.erase_removed_files(files, staged);
            self.notify();
        }
        Ok(())
    }
}
