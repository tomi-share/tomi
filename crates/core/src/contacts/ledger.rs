//! The ledger of the offers a device has answered (`spec/contacts-v1.md` §7.3).
//!
//! Per link, a device keeps `(offer_id, outcome, at)` for every offer it opened: `accepted`,
//! `refused`, `expired`, `rejected`. It fills it from its own answers and from the
//! [`OfferOutcome`](super::OfferOutcome) records of the person's other devices (§5.3). An offer id
//! found in the ledger is `offer_replayed`, so a relay that re-presents a refused, expired or
//! accepted offer has no effect. An entry is kept for **30 days**.
//!
//! This module is pure: the caller owns the storage and the clock, and passes `now_ms`.

use super::statements::{OutcomeKind, OutcomeRecord};

/// How long an answered offer stays in the ledger: 30 days (§7.3).
pub const LEDGER_RETENTION_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// What a device did with one offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LedgerEntry {
    pub offer_id: [u8; 16],
    pub outcome: OutcomeKind,
    /// When the outcome happened, in milliseconds since the Unix epoch.
    pub at_ms: u64,
}

impl LedgerEntry {
    /// An entry older than the retention is forgotten.
    fn is_live(&self, now_ms: u64) -> bool {
        now_ms <= self.at_ms.saturating_add(LEDGER_RETENTION_MS)
    }

    /// Which of two entries for the same offer wins: the later `at_ms`, then the greater outcome
    /// code, so that every device settles on the same entry (`contacts-v1.md` §5: records converge by
    /// last-writer-wins).
    fn supersedes(&self, other: &Self) -> bool {
        (self.at_ms, self.outcome.code()) > (other.at_ms, other.outcome.code())
    }
}

/// The offers one link has seen answered.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ledger {
    entries: Vec<LedgerEntry>,
}

impl Ledger {
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuilds a ledger from stored entries (one per offer id: see [`Ledger::record`]).
    pub fn from_entries(entries: impl IntoIterator<Item = LedgerEntry>) -> Self {
        let mut ledger = Self::new();
        for e in entries {
            ledger.record(e);
        }
        ledger
    }

    /// Records what happened to an offer. Returns `true` if the ledger changed (a new offer id, or
    /// an entry that supersedes the one already there).
    pub fn record(&mut self, entry: LedgerEntry) -> bool {
        match self
            .entries
            .iter_mut()
            .find(|e| e.offer_id == entry.offer_id)
        {
            Some(known) if entry.supersedes(known) => {
                *known = entry;
                true
            }
            Some(_) => false,
            None => {
                self.entries.push(entry);
                true
            }
        }
    }

    /// Records the [`OfferOutcome`](super::OfferOutcome) of another device of the person, for the
    /// link between `own_space` and `peer_space`. A record that names other spaces belongs to another
    /// link and is refused (`false`, nothing recorded).
    pub fn record_outcome(
        &mut self,
        own_space: &[u8; 16],
        peer_space: &[u8; 16],
        record: &OutcomeRecord,
    ) -> bool {
        if record.own_space != *own_space || record.peer_space != *peer_space {
            return false;
        }
        self.record(LedgerEntry {
            offer_id: record.offer_id,
            outcome: record.outcome,
            at_ms: record.at_ms,
        })
    }

    /// Whether `offer_id` was answered within the retention: the offer is then `offer_replayed`.
    pub fn contains(&self, offer_id: &[u8; 16], now_ms: u64) -> bool {
        self.entries
            .iter()
            .any(|e| &e.offer_id == offer_id && e.is_live(now_ms))
    }

    /// What was recorded for `offer_id`, if it is still within the retention.
    pub fn outcome_of(&self, offer_id: &[u8; 16], now_ms: u64) -> Option<OutcomeKind> {
        self.entries
            .iter()
            .find(|e| &e.offer_id == offer_id && e.is_live(now_ms))
            .map(|e| e.outcome)
    }

    /// Forgets the entries older than the retention. Returns how many were dropped.
    pub fn prune(&mut self, now_ms: u64) -> usize {
        let before = self.entries.len();
        self.entries.retain(|e| e.is_live(now_ms));
        before - self.entries.len()
    }

    /// The entries to persist.
    pub fn entries(&self) -> &[LedgerEntry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}
