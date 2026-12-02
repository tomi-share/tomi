//! The records the devices of one person share (`spec/contacts-v1.md` §5): a [`LinkStatement`], an
//! [`OutgoingOffer`], an [`OfferOutcome`], received as item states and merged into the contact
//! tables.
//!
//! Each one is signed by the author device and **verified against the own [`TrustStore`]**, like a
//! pin: a statement of another space, of a device that is not a member, or of a revoked one is
//! refused and logged without content. Merging never touches the relay: a link statement that
//! wins here **never registers a link half by itself** (§5), which only the device that performed
//! the user's action, or completed the exchange, does.
//!
//! * A link converges by [`LinkStatement::cmp_precedence`] (generation, then `removed` over
//!   `suspended` over `active`, then time, then bytes), so a fast clock cannot undo a removal and a
//!   removed link comes back only through a new exchange (a higher generation).
//! * **The confirmations of a link statement apply only if its `accepted_n` equals the `n` of the
//!   accepted set this device holds for that link** (§5.1), and only within one generation and one
//!   anchor: they never reach entries the device has not seen. A confirmation is never undone by a
//!   record.
//! * An outcome fills the ledger and closes the request it answers on this device (§5.3, §7.3).
//! * A status of an offer converges by `(at_ms, wire bytes)` (§5). For an offer this device did not
//!   make, a row is created from the record alone (state, number of files, first name, total,
//!   times; no file and no blob), so that its status shows and it can be withdrawn by its id. An offer
//!   the person **cleared** on this device (`dismiss_outgoing_offer`) is a tombstone no record
//!   revives or changes: clearing is local and is not a record.

use std::cmp::Ordering;

use crate::contacts::{
    lww_cmp, LedgerEntry, LinkState, LinkStatement, LinkTrust, OfferOutcome, OfferState,
    OutgoingOffer, OFFER_TTL_SECS,
};
use crate::error::Result;
use crate::pin::ItemStateKind;
use crate::runtime::engine::{Active, Crypto, Engine};
use crate::runtime::store::{ContactLinkRow, Db, OutgoingSummary, RequestAnswer};

use super::links::{close_requests_of, set_unverified};

impl Engine {
    /// Applies a record of the contacts inside the transaction of the event (or of the replay of
    /// the events kept raw). `false` only for a record that cannot be merged yet and must be kept
    /// raw; `true` when the event is consumed (merged, refused or ignored).
    pub(crate) fn apply_contact_state(
        &self,
        c: &Crypto,
        db: &Db<'_>,
        a: &Active,
        state: &ItemStateKind,
        now: i64,
    ) -> Result<bool> {
        match state {
            ItemStateKind::Link(s) => {
                self.merge_link(c, db, a, s, now)?;
                Ok(true)
            }
            ItemStateKind::OutgoingOffer(s) => self.merge_outgoing_offer(c, db, a, s),
            ItemStateKind::OfferOutcome(s) => {
                self.merge_offer_outcome(c, db, s, now)?;
                Ok(true)
            }
            _ => Ok(true),
        }
    }

    fn merge_link(
        &self,
        c: &Crypto,
        db: &Db<'_>,
        a: &Active,
        s: &LinkStatement,
        now: i64,
    ) -> Result<()> {
        if let Err(e) = s.verify(&c.trust) {
            return self.diag(db, "link_refused", e.code());
        }
        let r = &s.record;
        let peer = r.peer_space;
        if peer == c.trust.space_id_bytes() {
            return self.diag(db, "link_refused", "self_link");
        }
        let local = db.contact_link(&a.lsk, &peer)?;
        // A contact this device blocked stays out, whatever another device says (the flag is
        // local); a record that removes it is welcome.
        if r.state != LinkState::Removed
            && (db.contact_anchor_blocked(&r.peer_anchor)?
                || local.as_ref().is_some_and(|l| l.blocked))
        {
            return self.diag(db, "link_refused", "blocked");
        }
        let local_statement = local
            .as_ref()
            .and_then(|l| l.statement.as_deref())
            .and_then(|w| LinkStatement::from_bytes(w).ok());
        let wins = match (&local, &local_statement) {
            (None, _) => true,
            (Some(_), Some(l)) => s.cmp_precedence(l) == Ordering::Greater,
            // A row without its record (not written by this build): the newer generation, then the
            // newer time.
            (Some(l), None) => (r.generation, r.at_ms) > (l.generation, l.at_ms),
        };
        let mut current = local.clone();
        if wins {
            // What was trusted belongs to the anchor it was learnt for. A new generation of the same
            // anchor (another exchange, or a resumption) keeps a healthy set and drops a suspended
            // one, which the new record supersedes.
            let new_pin = match &local {
                None => true,
                Some(l) if l.peer_anchor != r.peer_anchor => true,
                Some(l) if l.generation != r.generation => {
                    db.link_trust(&peer)?.is_some_and(|t| t.is_suspended())
                }
                Some(_) => false,
            };
            let row = ContactLinkRow {
                peer_space: peer,
                peer_anchor: r.peer_anchor,
                own_anchor: r.own_anchor,
                petname: r.petname.clone(),
                presented_name: r.presented_name.clone(),
                status: r.state,
                generation: r.generation,
                at_ms: r.at_ms,
                level: r.level,
                favourite: r.favourite,
                last_used_ms: local.as_ref().and_then(|l| l.last_used_ms),
                blocked: local.as_ref().is_some_and(|l| l.blocked),
                statement: Some(s.to_bytes().to_vec()),
            };
            db.put_contact_link(&a.lsk, &row)?;
            // A new pin (another exchange made elsewhere) starts without a set, which
            // `refresh_contact_devices` learns again from the relay and the record. A removed link
            // keeps none.
            if new_pin || r.state == LinkState::Removed {
                db.delete_link_trust(&peer)?;
                set_unverified(db, &peer, false)?;
            }
            if r.state == LinkState::Removed {
                // As on the device that removed it (the relay withdrew the offers sent to it and
                // refused the ones it sent); nothing is queued: the removal is the news.
                close_requests_of(db, &peer, now)?;
                let at = u64::try_from(now).unwrap_or(0);
                for o in db.outgoing_offers(&a.lsk, Some(&peer))? {
                    if matches!(o.state, OfferState::Uploading | OfferState::Pending) {
                        db.set_outgoing_offer_state(
                            &o.offer_id,
                            OfferState::Withdrawn,
                            at.max(o.at_ms.saturating_add(1)),
                        )?;
                    }
                }
            }
            current = Some(row);
        }
        // The confirmations (§5.1): same generation and anchor, and the very set they describe.
        let Some(row) = current else {
            return Ok(());
        };
        if row.generation == r.generation
            && row.peer_anchor == r.peer_anchor
            && r.state != LinkState::Removed
        {
            if let Some(LinkTrust::Active(mut set)) = db.link_trust(&peer)? {
                if set.n == r.accepted_n {
                    let mut changed = false;
                    for d in r.devices.iter().filter(|d| d.confirmed) {
                        if set.entry(&d.ed25519).is_some_and(|e| !e.confirmed) {
                            changed |= set.confirm(&d.ed25519);
                        }
                    }
                    if changed {
                        db.put_link_trust(&peer, &LinkTrust::Active(set))?;
                    }
                }
            }
        }
        Ok(())
    }

    fn merge_outgoing_offer(
        &self,
        c: &Crypto,
        db: &Db<'_>,
        a: &Active,
        s: &OutgoingOffer,
    ) -> Result<bool> {
        if let Err(e) = s.verify(&c.trust) {
            self.diag(db, "outgoing_offer_refused", e.code())?;
            return Ok(true);
        }
        let r = &s.record;
        match db.outgoing_offer(&a.lsk, &r.offer_id)? {
            // Cleared on this device: the tombstone stays as it is. A record never revives the row
            // (the record of another device, or an event replayed), never changes it.
            Some(row) if row.dismissed => {}
            Some(row) if row.peer_space == r.peer_space => {
                // Last writer wins on `(at_ms, wire bytes)` (§5): the bytes of the record that set
                // the state are kept for that. A state set here without a record has none.
                let known = db
                    .outgoing_offer_record(&a.lsk, &r.offer_id)?
                    .unwrap_or_default();
                if lww_cmp(r.at_ms, s.to_bytes(), row.at_ms, &known) == Ordering::Greater {
                    db.set_outgoing_offer_record(
                        &a.lsk,
                        &r.offer_id,
                        r.state,
                        r.at_ms,
                        s.to_bytes(),
                    )?;
                }
            }
            Some(_) => self.diag(db, "outgoing_offer_refused", "other_link")?,
            // An offer made on another device: a row from the record alone, so that its status
            // shows and it can be withdrawn by its id.
            None => {
                db.put_outgoing_offer_summary(
                    &a.lsk,
                    &OutgoingSummary {
                        offer_id: r.offer_id,
                        peer_space: r.peer_space,
                        state: r.state,
                        created_at_ms: r.created_at_ms,
                        at_ms: r.at_ms,
                        expires_at_ms: r
                            .created_at_ms
                            .saturating_add(OFFER_TTL_SECS.saturating_mul(1000)),
                        n_files: r.n_files,
                        total_bytes: r.total_bytes,
                        first_name: r.first_name.clone(),
                        record: s.to_bytes().to_vec(),
                    },
                )?;
            }
        }
        Ok(true)
    }

    fn merge_offer_outcome(
        &self,
        c: &Crypto,
        db: &Db<'_>,
        s: &OfferOutcome,
        now: i64,
    ) -> Result<()> {
        if let Err(e) = s.verify(&c.trust) {
            return self.diag(db, "offer_outcome_refused", e.code());
        }
        let r = &s.record;
        if r.peer_space == c.trust.space_id_bytes() {
            return self.diag(db, "offer_outcome_refused", "self_link");
        }
        db.contact_ledger_record(
            &r.peer_space,
            &LedgerEntry {
                offer_id: r.offer_id,
                outcome: r.outcome,
                at_ms: r.at_ms,
            },
        )?;
        // The request this record answers, if this device holds it: it closes with the state of
        // the ledger entry, which another device of the person answered first.
        if let Some(req) = db.contact_request(&r.offer_id)? {
            if !req.state.is_terminal() {
                db.answer_contact_request(
                    &r.offer_id,
                    RequestAnswer::Refused,
                    u64::try_from(now).unwrap_or(0),
                )?;
            } else {
                // A request the relay closed (it only said "accepted elsewhere", "refused elsewhere"...)
                // takes what the person's own device did.
                db.settle_relay_closed_request(&r.offer_id, r.outcome)?;
            }
        }
        Ok(())
    }
}
