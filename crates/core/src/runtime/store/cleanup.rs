//! Storage of the automatic cleanup of old items (`format-v1.md` §8.8.6).

use std::collections::HashSet;

use rusqlite::params;

use super::Db;
use crate::error::Result;

/// An item the cleanup may take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CleanupCandidate {
    pub item_id: String,
    pub created_at_ms: i64,
    /// When this device announced it, if it has.
    pub announced_at_ms: Option<i64>,
}

impl Db<'_> {
    /// Every item that is **not exempt** from the cleanup, whatever its age. Exempt:
    /// unreadable (never deleted), hidden (secret), with an expiration or "after first read"
    /// (that already governs it), not sent (queued, failed, expired before sending: this may
    /// be the only copy), pinned (that is "keep") and archived.
    pub(crate) fn cleanup_candidates(&self) -> Result<Vec<CleanupCandidate>> {
        let mut st = self.conn.prepare_cached(
            "SELECT i.item_id, i.created_at_ms, n.announced_at_ms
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
                               WHERE a.item_id = i.item_id AND a.archived <> 0)",
        )?;
        let rows = st.query_map([], |r| {
            Ok(CleanupCandidate {
                item_id: r.get(0)?,
                created_at_ms: r.get(1)?,
                announced_at_ms: r.get(2)?,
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

    pub(crate) fn put_cleanup_notice(&self, item_id: &str, at_ms: i64) -> Result<()> {
        self.conn
            .prepare_cached(
                "INSERT OR REPLACE INTO cleanup_notices (item_id, announced_at_ms) VALUES (?1,?2)",
            )?
            .execute(params![item_id, at_ms])?;
        Ok(())
    }

    pub(crate) fn delete_cleanup_notice(&self, item_id: &str) -> Result<()> {
        self.conn
            .prepare_cached("DELETE FROM cleanup_notices WHERE item_id = ?1")?
            .execute([item_id])?;
        Ok(())
    }

    /// Every announcement starts over.
    pub(crate) fn clear_cleanup_notices(&self) -> Result<()> {
        self.conn
            .prepare_cached("DELETE FROM cleanup_notices")?
            .execute([])?;
        Ok(())
    }
}
