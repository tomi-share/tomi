//! Device sets (`spec/contacts-v1.md` §3): the set this person publishes for their own space, and
//! the sets of the contacts that a link accepts.
//!
//! * **Publishing** ([`Engine::publish_device_set`]): a statement signed by this device that lists
//!   every non-revoked member of the space it knows, with the capability bit set for the devices
//!   that can receive offers. `n` is the highest `n` this device or the relay knows, plus one, and
//!   only this device's own bit is set from what it knows: the bits of the sibling devices are
//!   read from the statement the relay holds for the space (`GET /v1/contacts/device-set`), so that
//!   signing the next `n` does not clear them. This device's own bit is set only if the build can
//!   receive offers ([`CAN_RECEIVE_OFFERS`](super::CAN_RECEIVE_OFFERS)). A `409 device_set_stale` gives the `n` to use next.
//! * **Accepting** ([`Engine::refresh_contact_devices`]): what the relay serves for a contact goes
//!   through [`LinkTrust::apply`], i.e. continuity of signatures from the pinned anchor, never a
//!   clock (§3.3). A statement nobody the link trusts signed is ignored and does **not** suspend the
//!   link (it shows "needs verification"); a fork suspends it; a higher `n` signed by a device of
//!   both branches heals it. New devices start unconfirmed (§3.4).
//! * A link that came from another device of the person (a [`LinkStatement`](crate::contacts::LinkStatement)
//!   merged here) has no accepted set yet. Its root of trust is **that record**, not the anchor
//!   and not the relay: see `bootstrap` (the relay's statement must be the set the record
//!   describes, or newer and signed by a device the record lists).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::Ordering;

use crate::contacts::{AcceptedSet, DeviceSet, DeviceSetEntry};
use crate::contacts::{
    IgnoredReason, LinkRecord, LinkState, LinkStatement, LinkTrust, SetOutcome,
    DEVICE_SET_MAX_ENTRIES, FLAG_CONTACT_CAPABLE, LINK_MAX_DEVICES,
};
use crate::error::{ContactError, CoreError, Result};
use crate::runtime::contact_transport::ContactFailure;
use crate::runtime::engine::{Active, Crypto, Engine};
use crate::runtime::store::{ContactLinkRow, Db};

use super::links::{save_link, set_unverified, unverified_links, view_of, ContactView};
use super::{peer_bytes, peer_string};

/// Attempts at publishing a statement that the relay finds stale.
const PUBLISH_ATTEMPTS: u32 = 5;
/// How often the contacts are refreshed after a sync, when no link needs it sooner.
const CONTACTS_REFRESH_EVERY_MS: i64 = 3_600_000;

impl Engine {
    /// Publishes this person's device set: signs the statement of the members this device knows and
    /// puts it at the relay, retrying with the `n` the relay names when it is stale. Returns the
    /// `n` of the statement now published.
    ///
    /// A space of more devices than a link can hold (32) is refused (`device_set_too_large`):
    /// such a statement could not be linked by anybody.
    pub fn publish_device_set(&self) -> Result<u64> {
        let a = self.require_contacts()?;
        let _g = self.serial(&self.contacts_lock);
        Ok(self.publish_own_set(&a)?.n)
    }

    /// [`publish_device_set`](Self::publish_device_set), with `contacts_lock` held by the caller.
    pub(crate) fn publish_own_set(&self, a: &Active) -> Result<DeviceSet> {
        let space = crate::crypto::parse_uuid(&a.space_id, "space id")?;
        let own_ed = a.keys.ed_public();
        let mut floor = 0u64;
        for _ in 0..PUBLISH_ATTEMPTS {
            // What the relay holds for this space: the capability bits of the sibling devices.
            let stored = match self.authed(|| self.transport.contact_own_device_set()) {
                Ok(s) => Some(s),
                Err(e) if e.is_not_accepted() => None,
                Err(e) => return Err(e.into()),
            };
            // ed25519 -> (x25519, flags), over the statement(s) of the highest `n`.
            let mut known: BTreeMap<[u8; 32], ([u8; 32], u8)> = BTreeMap::new();
            let mut top = 0u64;
            if let Some(s) = &stored {
                top = s.n;
                for wire in &s.statements {
                    let Ok(set) = DeviceSet::from_bytes(wire) else {
                        continue;
                    };
                    if set.verify_signature().is_err() || set.space_id != space {
                        continue;
                    }
                    for e in &set.entries {
                        let slot = known.entry(e.ed25519).or_insert((e.x25519, 0));
                        if slot.0 == e.x25519 {
                            slot.1 |= e.flags & FLAG_CONTACT_CAPABLE;
                        }
                    }
                }
            }
            let own_n = self.store.read(|db| db.own_contact_n())?;
            let n = own_n.max(top).max(floor).saturating_add(1);
            let members = self.read_crypto(|c, _| Ok(c.trust.members()))?;
            let mut entries = Vec::with_capacity(members.len());
            for m in &members {
                let (ed, x) = m.arrays()?;
                let flags = if ed == own_ed {
                    // Only a build that can receive offers announces it (`CAN_RECEIVE_OFFERS`).
                    if self.can_receive_offers() {
                        FLAG_CONTACT_CAPABLE
                    } else {
                        0
                    }
                } else {
                    known
                        .get(&ed)
                        .filter(|(kx, _)| *kx == x)
                        .map_or(0, |(_, f)| *f)
                };
                entries.push(DeviceSetEntry {
                    ed25519: ed,
                    x25519: x,
                    flags,
                });
            }
            if entries.len() > LINK_MAX_DEVICES {
                return Err(CoreError::Contact(ContactError::DeviceSetTooLarge));
            }
            debug_assert!(entries.len() <= DEVICE_SET_MAX_ENTRIES as usize);
            let issued = u64::try_from(self.clock.now_ms()).unwrap_or(0);
            let set = DeviceSet::sign(&a.keys, &space, n, issued, &entries)?;
            match self.authed(|| self.transport.contact_put_device_set(set.to_bytes())) {
                Ok(_) => {
                    self.store.tx(|db| db.set_own_contact_device_set(&set))?;
                    return Ok(set);
                }
                Err(e) => match e.contact_failure() {
                    Some(
                        ContactFailure::DeviceSetStale { n: seen }
                        | ContactFailure::DeviceSetConflict { n: seen },
                    ) => {
                        // Somebody (another device of this person) published at least that `n`:
                        // never issue it twice, sign the next one.
                        floor = floor.max(seen.unwrap_or(n));
                        self.store.tx(|db| db.set_own_contact_n(floor))?;
                    }
                    _ => return Err(e.into()),
                },
            }
        }
        Err(CoreError::Relay {
            status: 409,
            code: "device_set_stale".into(),
        })
    }

    /// Reads the device set(s) the relay serves for a contact and applies them to the link by the
    /// rules of `contacts-v1.md` §3.3 (see the module documentation). Returns the contact as it
    /// stands. A link the relay does not serve (not active at the relay, nothing published) is left
    /// as it is.
    pub fn refresh_contact_devices(&self, peer: &str) -> Result<ContactView> {
        let a = self.require_contacts()?;
        let peer = peer_bytes(peer)?;
        let _g = self.serial(&self.contacts_lock);
        self.refresh_peer(&a, &peer)
    }

    /// [`refresh_contact_devices`](Self::refresh_contact_devices) for every contact that is not
    /// removed. It goes through **all** of them (a failure of one, an unreachable relay included,
    /// does not stop the others) and returns the first failure at the end.
    pub fn refresh_contacts(&self) -> Result<()> {
        let a = self.require_contacts()?;
        let peers: Vec<[u8; 16]> = self.store.read(|db| {
            Ok(db
                .contact_links(&a.lsk)?
                .into_iter()
                .filter(|r| r.status != LinkState::Removed)
                .map(|r| r.peer_space)
                .collect())
        })?;
        let mut first = None;
        for peer in peers {
            // One contact at a time: the lock is not held while the next one is waited for.
            let _g = self.serial(&self.contacts_lock);
            if let Err(e) = self.refresh_peer(&a, &peer) {
                first.get_or_insert(e);
            }
        }
        first.map_or(Ok(()), Err)
    }

    /// What follows a sync when the relay offers contacts (`Engine::sync`): the contacts are
    /// refreshed at most once an hour, and at once when a link needs verification (a newer set that
    /// nobody the link trusts signed, or a link learnt from another device whose devices are not
    /// known yet). Best effort and silent: a failure is left for the next sync, and no lock of the
    /// sync is held.
    pub(crate) fn refresh_contacts_if_due(&self) {
        if !self.contacts_available() || self.blocked().is_some() {
            return;
        }
        let Ok(active) = self.active() else {
            return;
        };
        let now = self.clock.now_ms();
        let urgent = self
            .store
            .read(|db| {
                let flagged = unverified_links(db)?;
                for row in db.contact_links(&active.lsk)? {
                    if row.status != LinkState::Removed
                        && (flagged.contains(&row.peer_space)
                            || db.link_trust(&row.peer_space)?.is_none())
                    {
                        return Ok(true);
                    }
                }
                Ok(false)
            })
            .unwrap_or(false);
        let due = now >= self.contacts_refresh_due_ms.load(Ordering::SeqCst);
        if !urgent && !due {
            return;
        }
        if due {
            self.contacts_refresh_due_ms.store(
                now.saturating_add(CONTACTS_REFRESH_EVERY_MS),
                Ordering::SeqCst,
            );
        }
        let _ = self.refresh_contacts();
    }

    fn refresh_peer(&self, a: &Active, peer: &[u8; 16]) -> Result<ContactView> {
        let known = self
            .store
            .read(|db| db.contact_link(&a.lsk, peer))?
            .ok_or(CoreError::Contact(ContactError::ContactNotFound))?;
        let statements = if known.status == LinkState::Removed {
            Vec::new()
        } else {
            match self.authed(|| self.transport.contact_device_set(&peer_string(peer))) {
                Ok(s) => s.statements,
                // One answer for every reason (the link is not active at the relay, nothing is
                // published): nothing to learn.
                Err(e) if e.is_not_accepted() => Vec::new(),
                Err(e) => return Err(e.into()),
            }
        };
        let now = self.clock.now_ms();
        let view =
            self.with_crypto(|c, db, a| self.apply_peer_sets(c, db, a, now, peer, &statements))?;
        self.notify();
        Ok(view)
    }

    /// Applies the statements served for a contact (sorted, so that the result does not depend on
    /// the order the relay lists them in) and returns the contact.
    pub(super) fn apply_peer_sets(
        &self,
        c: &Crypto,
        db: &Db<'_>,
        a: &Active,
        now: i64,
        peer: &[u8; 16],
        statements: &[Vec<u8>],
    ) -> Result<ContactView> {
        let own = c.trust.space_id_bytes();
        let mut row = db
            .contact_link(&a.lsk, peer)?
            .ok_or(CoreError::Contact(ContactError::ContactNotFound))?;
        let mut trust = db.link_trust(peer)?;
        if row.status == LinkState::Removed || statements.is_empty() {
            let flagged = unverified_links(db)?.contains(peer);
            return Ok(view_of(&row, trust.as_ref(), &own, flagged));
        }
        let before = trust.clone();
        let was_suspended = trust.as_ref().is_some_and(LinkTrust::is_suspended);
        let mut wires: Vec<&Vec<u8>> = statements.iter().collect();
        wires.sort();
        wires.dedup();

        // A link that came from another device of the person has no accepted set yet: its root is the
        // record that was merged, never "whatever the anchor signed last".
        if trust.is_none() {
            trust = bootstrap(&row, peer, &wires).map(LinkTrust::Active);
            if trust.is_none() {
                set_unverified(db, peer, true)?;
            }
        }
        let mut ignored = false;
        // A set learnt from the record is an accepted one: nothing is left to verify.
        let mut accepted = trust.is_some() && before.is_none();
        for wire in wires {
            let Some(current) = trust.clone() else {
                break;
            };
            // A link record holds at most 32 devices of a person (§5.1): a bigger set cannot be
            // linked, and the link keeps what it has.
            if DeviceSet::from_bytes(wire).is_ok_and(|s| s.entries.len() > LINK_MAX_DEVICES) {
                self.diag(db, "device_set_refused", "device_set_too_large")?;
                ignored = true;
                continue;
            }
            match current.apply(peer, &row.peer_anchor, wire) {
                Ok((next, outcome)) => {
                    match outcome {
                        SetOutcome::Ignored(IgnoredReason::NoContinuity) => ignored = true,
                        SetOutcome::Accepted(_) => accepted = true,
                        _ => {}
                    }
                    trust = Some(next);
                }
                Err(e) => self.diag(db, "device_set_refused", e.code())?,
            }
        }
        let now_suspended = trust.as_ref().is_some_and(LinkTrust::is_suspended);
        if ignored {
            set_unverified(db, peer, true)?;
        } else if accepted {
            set_unverified(db, peer, false)?;
        }
        // A fork suspends the link, and the other devices of the person are told. A resumption (a
        // heal here, or a link that a merged record left suspended while this device's own trust is
        // healthy) raises the generation, so that the record that says so wins over the suspended one
        // of the same generation (`contacts-v1.md` §5).
        let mut status_changed = false;
        if now_suspended && row.status == LinkState::Active {
            row.status = LinkState::Suspended;
            status_changed = true;
        } else if row.status == LinkState::Suspended && !now_suspended {
            let healed = was_suspended;
            // Suspension is judged by each device from its own trust: a merged `suspended` record
            // only says "look again". This device looked: its accepted set is clean and newer than
            // the one the record was made for.
            let newer = match (
                trust.as_ref().and_then(LinkTrust::accepted),
                record_of(&row),
            ) {
                (Some(set), Some(r)) => set.n > r.accepted_n,
                _ => false,
            };
            if healed || newer {
                row.status = LinkState::Active;
                row.generation = row
                    .generation
                    .checked_add(1)
                    .ok_or_else(|| CoreError::input("link generation out of range"))?;
                status_changed = true;
            }
        }
        if status_changed {
            row = save_link(c, db, a, now, row, trust.as_ref())?;
        } else if trust != before {
            if let Some(t) = &trust {
                db.put_link_trust(peer, t)?;
            }
        }
        let flagged = unverified_links(db)?.contains(peer);
        Ok(view_of(&row, trust.as_ref(), &own, flagged))
    }
}

/// The record of the link this device holds (its own, or the one merged from another device).
fn record_of(row: &ContactLinkRow) -> Option<LinkRecord> {
    row.statement
        .as_deref()
        .and_then(|w| LinkStatement::from_bytes(w).ok())
        .map(|s| s.record)
}

/// The accepted set of a link learnt from another device. **The root of trust is the verified
/// record** ([`LinkRecord::accepted_n`] and the keys of its devices), not the anchor and not the
/// relay: a statement the relay serves starts the link only if
///
/// * its `n` is the record's `accepted_n` and it lists exactly the record's devices: it is the set
///   the record describes, and every device the record confirmed is confirmed here;
/// * its `n` is above `accepted_n` and its signer is **one of the record's devices** (continuity
///   from the record): every entry is unconfirmed except those the record confirmed.
///
/// A confirmation of the record is about an Ed25519 key **and** the X25519 key the user saw, but
/// the record carries the Ed25519 key only: here the X25519 key of the statement is taken as it is
/// (best effort, flagged in `contacts-v1.md` §5.1). Anything else (a lower `n`, the same `n` with
/// other devices, a signer the record does not list, a statement of another space or that does not
/// verify) is no start: the link stays "needs verification" until a statement that qualifies is
/// served or a new exchange pins it again.
fn bootstrap(row: &ContactLinkRow, peer: &[u8; 16], wires: &[&Vec<u8>]) -> Option<AcceptedSet> {
    let record = record_of(row)?;
    let recorded: BTreeSet<[u8; 32]> = record.devices.iter().map(|d| d.ed25519).collect();
    let confirmed: Vec<[u8; 32]> = record
        .devices
        .iter()
        .filter(|d| d.confirmed)
        .map(|d| d.ed25519)
        .collect();
    let mut best: Option<(DeviceSet, &Vec<u8>)> = None;
    for wire in wires {
        let Ok(set) = DeviceSet::from_bytes(wire) else {
            continue;
        };
        if set.space_id != *peer
            || set.entries.len() > LINK_MAX_DEVICES
            || set.verify_signature().is_err()
        {
            continue;
        }
        let listed: BTreeSet<[u8; 32]> = set.entries.iter().map(|e| e.ed25519).collect();
        let qualifies = (set.n == record.accepted_n && listed == recorded)
            || (set.n > record.accepted_n && recorded.contains(&set.signer));
        if qualifies && best.as_ref().is_none_or(|(b, _)| set.n > b.n) {
            best = Some((set, wire));
        }
    }
    let (set, wire) = best?;
    AcceptedSet::from_wire(wire, &confirmed)
        .ok()
        .filter(|a| a.n == set.n)
}
