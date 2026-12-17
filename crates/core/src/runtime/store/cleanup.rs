//! Storage of the automatic cleanup of old items (`format-v1.md` §8.8.6).

use std::collections::HashSet;

use rusqlite::{params, OptionalExtension};

use super::Db;
use crate::error::Result;

/// An item the cleanup may take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CleanupCandidate {
    pub item_id: String,
    /// What the age counts from: the later of `created_at` and `received_at`. The first one is,
    /// for a received item, the relay's unsigned field: it must not be able to make an item old.
    pub aged_from_ms: i64,
    /// The notice of this item, if the app has shown it.
    pub notice: Option<CleanupNotice>,
}

/// A notice the app has shown. `started` is when its week started, on the device clock and on
/// the relay clock; `None` while no successful sync has dated it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CleanupNotice {
    pub started: Option<CleanupStart>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CleanupStart {
    pub device_ms: i64,
    pub relay_ms: i64,
}

impl Db<'_> {
    /// Every item that is **not exempt** from the cleanup, whatever its age. Exempt:
    /// unreadable (never deleted), hidden (secret), with an expiration or "after first read"
    /// (that already governs it), not sent (queued, failed, expired before sending: this may
    /// be the only copy), pinned (that is "keep"), archived, and held since a full resync (a pin
    /// or an archive may have been lost).
    pub(crate) fn cleanup_candidates(&self) -> Result<Vec<CleanupCandidate>> {
        let mut st = self.conn.prepare_cached(
            "SELECT i.item_id, MAX(i.created_at_ms, i.received_at_ms),
                    n.item_id IS NOT NULL, n.started_device_ms, n.started_relay_ms
             FROM items i
             LEFT JOIN cleanup_notices n ON n.item_id = i.item_id
             WHERE i.state = 'readable'
               AND i.secret = 0
               AND i.payload_expires_at_ms IS NULL
               AND i.read_policy = 'until_expiry'
               AND (i.send_status IS NULL OR i.send_status = 'sent')
               AND NOT EXISTS (SELECT 1 FROM pins p
                               WHERE p.item_id = i.item_id AND p.pinned <> 0)
               AND NOT EXISTS (SELECT 1 FROM archives a
                               WHERE a.item_id = i.item_id AND a.archived <> 0)
               AND NOT EXISTS (SELECT 1 FROM cleanup_holds h WHERE h.item_id = i.item_id)",
        )?;
        let rows = st.query_map([], |r| {
            let shown: bool = r.get(2)?;
            let device_ms: Option<i64> = r.get(3)?;
            let relay_ms: Option<i64> = r.get(4)?;
            Ok(CleanupCandidate {
                item_id: r.get(0)?,
                aged_from_ms: r.get(1)?,
                notice: shown.then(|| CleanupNotice {
                    started: device_ms
                        .zip(relay_ms)
                        .map(|(device_ms, relay_ms)| CleanupStart {
                            device_ms,
                            relay_ms,
                        }),
                }),
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub(crate) fn cleanup_notice_ids(&self) -> Result<HashSet<String>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT item_id FROM cleanup_notices")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Records that the app showed the notice of an item. One already recorded is untouched.
    pub(crate) fn put_cleanup_notice(&self, item_id: &str) -> Result<()> {
        self.conn
            .prepare_cached("INSERT OR IGNORE INTO cleanup_notices (item_id) VALUES (?1)")?
            .execute([item_id])?;
        Ok(())
    }

    /// Starts the week of every notice that has not started, and starts it again for one dated
    /// after `start` on the device clock: that clock was ahead and has been corrected. The relay
    /// start never goes back, so starting again only delays.
    pub(crate) fn start_cleanup_notices(&self, start: CleanupStart) -> Result<()> {
        self.conn
            .prepare_cached(
                "UPDATE cleanup_notices SET started_device_ms = ?1,
                     started_relay_ms = MAX(COALESCE(started_relay_ms, ?2), ?2)
                 WHERE started_relay_ms IS NULL OR started_device_ms > ?1",
            )?
            .execute(params![start.device_ms, start.relay_ms])?;
        Ok(())
    }

    pub(crate) fn delete_cleanup_notice(&self, item_id: &str) -> Result<()> {
        self.conn
            .prepare_cached("DELETE FROM cleanup_notices WHERE item_id = ?1")?
            .execute([item_id])?;
        Ok(())
    }

    /// Every notice is forgotten.
    pub(crate) fn clear_cleanup_notices(&self) -> Result<()> {
        self.conn
            .prepare_cached("DELETE FROM cleanup_notices")?
            .execute([])?;
        Ok(())
    }

    /// Exempts every item present now: the log is about to be skipped up to `head_seq`.
    pub(crate) fn hold_all_from_cleanup(&self, head_seq: u64) -> Result<()> {
        // Out of range: a hold no history can end.
        let head_seq = i64::try_from(head_seq).unwrap_or(i64::MAX);
        // `WHERE true`: SQLite needs it to read `ON CONFLICT` after a `SELECT`.
        self.conn
            .prepare_cached(
                "INSERT INTO cleanup_holds (item_id, head_seq)
                 SELECT item_id, ?1 FROM items WHERE true
                 ON CONFLICT (item_id) DO UPDATE SET head_seq = MAX(head_seq, excluded.head_seq)",
            )?
            .execute([head_seq])?;
        self.clear_cleanup_notices()
    }

    /// A history transfer brought the states of this item as of `as_of_seq`: the hold ends, if
    /// they cover the part of the log that was skipped.
    pub(crate) fn release_cleanup_hold(&self, item_id: &str, as_of_seq: u64) -> Result<()> {
        let as_of_seq = i64::try_from(as_of_seq).unwrap_or(0);
        self.conn
            .prepare_cached("DELETE FROM cleanup_holds WHERE item_id = ?1 AND head_seq <= ?2")?
            .execute(params![item_id, as_of_seq])?;
        Ok(())
    }

    /// The relay expiry of the item, when a file of it is still only on the relay.
    pub(crate) fn remote_file_expiry(&self, item_id: &str) -> Result<Option<i64>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT i.relay_expires_at_ms FROM items i
                 WHERE i.item_id = ?1
                   AND EXISTS (SELECT 1 FROM item_files f
                               WHERE f.item_id = i.item_id AND f.state = 'remote')",
            )?
            .query_row([item_id], |r| r.get::<_, Option<i64>>(0))
            .optional()?
            .flatten())
    }
}
