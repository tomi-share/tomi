//! The read state of the items, shared by every device of the space (spec §8.11; decision
//! "Read on one device = read everywhere").
//!
//! The space belongs to one person: an item that person has seen on one device is read on all
//! of them. So "read" is **protocol state** like the pin ([`crate::pin`]) and the archive
//! ([`crate::archive`]), not a per-device receipt, and it travels as an encrypted *item-state
//! event* of its own kind:
//!
//! * the device signs a [`ReadStatement`] `{ space_id, at_ms, read, item_ids }` under its own
//!   label `tomi/v1/sig/read` (never replayable as a pin or an archive statement, nor the other
//!   way round). One statement carries **1 to [`READ_MAX_ITEMS`] items**: reading a screen of
//!   cards, or "mark all as read", is one event;
//! * the statement is padded and sealed like a pin ([`seal_item_state`]): the relay sees a
//!   random `event_id`, the sender, the key epoch and a size, **never an `item_id` nor the
//!   flag**. Up to [`READ_ITEMS_IN_ONE_BLOCK`] items the envelope has the size of a pin; beyond,
//!   it grows by 256-byte blocks (the size then says "a read statement of about N items");
//! * every device converges, item by item, with last-writer-wins on the signed `at_ms`
//!   ([`ReadState`], [`ReadBook`]). The decision goes both ways: an item can be marked unread
//!   again.
//!
//! A read state changes nothing else: no acknowledgement, no release, no download, no relay
//! purge, no expiration, and it never consumes an "after first read" item (that is a deletion,
//! [`crate::Tombstone`]). `at_ms` is bounded by [`READ_AT_MS_MAX`] (2^53 - 1).

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::crypto::{
    format_uuid, labels, new_uuid_bytes, parse_uuid, random_array, to_array, Reader, SpaceKey,
    Writer,
};
use crate::device::{device_id_from_ed25519, verify_signature, DeviceKeys, TrustStore};
use crate::device::{PUBLIC_KEY_LEN, SIGNATURE_LEN};
use crate::error::{CoreError, Result};
use crate::format::PAYLOAD_PAD_BLOCK;
use crate::pin::{seal_item_state_raw, OutgoingItemState, StateStatement, PIN_AT_MS_MAX};

/// Wire length of a [`ReadStatement`] without its items:
/// `label || 0x00 || space_id || at_ms || state || count || signer || signature`.
pub const READ_STATEMENT_BASE_LEN: usize =
    labels::SIG_READ.len() + 1 + 16 + 8 + 1 + 1 + PUBLIC_KEY_LEN + SIGNATURE_LEN;

/// Most items one [`ReadStatement`] may carry (spec §8.11.1).
pub const READ_MAX_ITEMS: usize = 100;

/// Most items of a statement whose envelope keeps the size of a pin event (one 256-byte
/// padding block, of which one byte at least is padding).
pub const READ_ITEMS_IN_ONE_BLOCK: usize = (PAYLOAD_PAD_BLOCK - 1 - READ_STATEMENT_BASE_LEN) / 16;

/// Largest valid `at_ms` of a read decision: 2^53 - 1 (spec §8.11.1), the same bound as a pin
/// decision.
pub const READ_AT_MS_MAX: u64 = PIN_AT_MS_MAX;

const STATE_UNREAD: u8 = 0x00;
const STATE_READ: u8 = 0x01;

/// Wire length of a statement of `items` items.
pub const fn read_statement_len(items: usize) -> usize {
    READ_STATEMENT_BASE_LEN + 16 * items
}

/// `malformed_statement` if `at_ms` exceeds [`READ_AT_MS_MAX`].
fn check_at_ms(at_ms: u64) -> Result<()> {
    if at_ms > READ_AT_MS_MAX {
        return Err(CoreError::statement("read: at_ms above 2^53 - 1"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Converging state (spec §8.11.3)
// ---------------------------------------------------------------------------

/// Read state of one item: the value and the signed time of the decision that set it.
///
/// Order (last-writer-wins): the larger `at_ms` wins; on a tie, `read = true` wins.
/// `(at_ms, read)` is a total order, so every device reaches the same state whatever the order
/// in which it receives the events.
///
/// An item **without** a state is not "unread": it is as each device first showed it (read on
/// the device that sent it, unread on the others). The first decision, on any device, replaces
/// that for all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct ReadState {
    pub read: bool,
    /// Signed decision time, ms since the Unix epoch.
    pub at_ms: u64,
}

impl ReadState {
    fn key(self) -> (u64, bool) {
        (self.at_ms, self.read)
    }

    /// `true` if `self` replaces `current` under last-writer-wins.
    pub fn supersedes(&self, current: &ReadState) -> bool {
        self.key() > current.key()
    }

    /// The winner of `self` and `other`.
    pub fn merge(self, other: ReadState) -> ReadState {
        if other.supersedes(&self) {
            other
        } else {
            self
        }
    }

    /// Time to sign for a new user decision when the current state is `current`:
    /// `max(now_ms, current.at_ms + 1)`. Fails with `malformed_statement` beyond
    /// [`READ_AT_MS_MAX`].
    pub fn next_at_ms(current: Option<ReadState>, now_ms: u64) -> Result<u64> {
        let at_ms = match current {
            Some(c) => now_ms.max(c.at_ms.saturating_add(1)),
            None => now_ms,
        };
        check_at_ms(at_ms)?;
        Ok(at_ms)
    }
}

// ---------------------------------------------------------------------------
// Signed statement (spec §8.11.1)
// ---------------------------------------------------------------------------

/// `{ space_id, at_ms, read, item_ids }` signed by a member device: "these items are read"
/// (or unread again) "since `at_ms`". Never sent in clear: it only travels inside an
/// item-state envelope ([`seal_item_state`]).
///
/// `item_ids` holds 1 to [`READ_MAX_ITEMS`] ids in strictly ascending order of their 16 bytes
/// (so no duplicate): one decision has one wire form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadStatement {
    pub space_id: String,
    pub at_ms: u64,
    pub read: bool,
    pub item_ids: Vec<String>,
    pub signer_ed25519: Vec<u8>,
    pub signature: Vec<u8>,
}

impl ReadStatement {
    /// Parses `item_ids` as bytes, checked: 1 to [`READ_MAX_ITEMS`], strictly ascending.
    fn ids(&self) -> Result<Vec<[u8; 16]>> {
        if self.item_ids.is_empty() || self.item_ids.len() > READ_MAX_ITEMS {
            return Err(CoreError::statement("read: 1 to 100 items"));
        }
        let mut ids = Vec::with_capacity(self.item_ids.len());
        let mut prev: Option<[u8; 16]> = None;
        for raw in &self.item_ids {
            let id = parse_uuid(raw, "item id")?;
            if prev.is_some_and(|p| p >= id) {
                return Err(CoreError::statement("read: items not strictly ascending"));
            }
            prev = Some(id);
            ids.push(id);
        }
        Ok(ids)
    }

    /// Writes `SIG_READ || 0x00 || sid || at_ms || state || count || item_ids...` after
    /// validating `at_ms` and `item_ids` (1..=[`READ_MAX_ITEMS`], strictly ascending).
    fn write_tbs_prefix(&self, sid: &[u8; 16], extra_cap: usize) -> Result<Writer> {
        check_at_ms(self.at_ms)?;
        let count = self.item_ids.len();
        if count == 0 || count > READ_MAX_ITEMS {
            return Err(CoreError::statement("read: 1 to 100 items"));
        }
        let mut w = Writer::labeled_with_capacity(
            labels::SIG_READ,
            read_statement_len(count) - SIGNATURE_LEN + extra_cap,
        );
        w.bytes(sid)
            .u64(self.at_ms)
            .u8(if self.read { STATE_READ } else { STATE_UNREAD })
            .u8(u8::try_from(count).map_err(|_| CoreError::statement("read: too many"))?);
        let mut prev: Option<[u8; 16]> = None;
        for raw in &self.item_ids {
            let id = parse_uuid(raw, "item id")?;
            if prev.is_some_and(|p| p >= id) {
                return Err(CoreError::statement("read: items not strictly ascending"));
            }
            prev = Some(id);
            w.bytes(&id);
        }
        Ok(w)
    }

    fn tbs_into(&self, extra_cap: usize) -> Result<Vec<u8>> {
        check_at_ms(self.at_ms)?;
        let sid = parse_uuid(&self.space_id, "space id")?;
        let mut w = self.write_tbs_prefix(&sid, extra_cap)?;
        let signer: [u8; PUBLIC_KEY_LEN] = to_array(&self.signer_ed25519, "signer")?;
        w.bytes(&signer);
        Ok(w.finish())
    }

    fn tbs_with_parts(&self, sid: &[u8; 16], signer: &[u8; PUBLIC_KEY_LEN]) -> Result<Vec<u8>> {
        let mut w = self.write_tbs_prefix(sid, 0)?;
        w.bytes(signer);
        Ok(w.finish())
    }

    /// Bytes to sign.
    pub fn signed_bytes(&self) -> Result<Vec<u8>> {
        self.tbs_into(0)
    }

    /// Wire form `TBS || signature` ([`read_statement_len`] bytes).
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        if self.signature.len() != SIGNATURE_LEN {
            return Err(CoreError::input("signature: expected 64 bytes"));
        }
        let mut out = self.tbs_into(SIGNATURE_LEN)?;
        out.extend_from_slice(&self.signature);
        Ok(out)
    }

    /// Parses the wire form (does not verify the signature).
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let count = bytes
            .len()
            .checked_sub(READ_STATEMENT_BASE_LEN)
            .filter(|rest| rest % 16 == 0)
            .map(|rest| rest / 16)
            .filter(|n| (1..=READ_MAX_ITEMS).contains(n))
            .ok_or_else(|| CoreError::statement("read: wrong length"))?;
        let mut r = Reader::new(bytes);
        r.expect_label(labels::SIG_READ)?;
        let sid: [u8; 16] = r.array()?;
        let at_ms = r.u64()?;
        check_at_ms(at_ms)?;
        let read = match r.u8()? {
            STATE_UNREAD => false,
            STATE_READ => true,
            _ => return Err(CoreError::statement("read: unknown state")),
        };
        if usize::from(r.u8()?) != count {
            return Err(CoreError::statement(
                "read: count does not match the length",
            ));
        }
        let mut item_ids = Vec::with_capacity(count);
        let mut prev: Option<[u8; 16]> = None;
        for _ in 0..count {
            let id: [u8; 16] = r.array()?;
            if prev.is_some_and(|last| last >= id) {
                return Err(CoreError::statement("read: items not strictly ascending"));
            }
            prev = Some(id);
            item_ids.push(format_uuid(&id));
        }
        let signer: [u8; PUBLIC_KEY_LEN] = r.array()?;
        let sig = r.take(SIGNATURE_LEN)?;
        Ok(Self {
            space_id: format_uuid(&sid),
            at_ms,
            read,
            item_ids,
            signer_ed25519: signer.to_vec(),
            signature: sig.to_vec(),
        })
    }

    /// Verifies the signature against `signer_ed25519` only. Devices must use
    /// [`TrustStore::verify_read`] (signer trusted and not revoked).
    pub fn verify_signature(&self) -> Result<()> {
        let signer: [u8; PUBLIC_KEY_LEN] = to_array(&self.signer_ed25519, "signer")?;
        verify_signature(&signer, &self.tbs_into(0)?, &self.signature)
    }

    /// The state this statement sets, for each of its items.
    pub fn state(&self) -> ReadState {
        ReadState {
            read: self.read,
            at_ms: self.at_ms,
        }
    }

    /// `device_id` of the signer.
    pub fn signer_device_id(&self) -> Result<String> {
        device_id_from_ed25519(&self.signer_ed25519)
    }
}

/// Builds TBS bytes from already-validated binary fields.
fn build_tbs(
    sid: &[u8; 16],
    at_ms: u64,
    read: bool,
    ids: &[[u8; 16]],
    signer: &[u8; PUBLIC_KEY_LEN],
    extra_cap: usize,
) -> Result<Vec<u8>> {
    let count = ids.len();
    if count == 0 || count > READ_MAX_ITEMS {
        return Err(CoreError::statement("read: 1 to 100 items"));
    }
    let mut w = Writer::labeled_with_capacity(
        labels::SIG_READ,
        read_statement_len(count) - SIGNATURE_LEN + extra_cap,
    );
    w.bytes(sid)
        .u64(at_ms)
        .u8(if read { STATE_READ } else { STATE_UNREAD })
        .u8(u8::try_from(count).map_err(|_| CoreError::statement("read: too many"))?);
    for id in ids {
        w.bytes(id);
    }
    w.bytes(signer);
    Ok(w.finish())
}

/// `item_ids` as 16-byte UUIDs in canonical order (ascending bytes, duplicates removed).
/// Fails on an id that is not a canonical UUID.
fn canonical_id_bytes<S: AsRef<str>>(item_ids: &[S]) -> Result<Vec<[u8; 16]>> {
    let mut ids = item_ids
        .iter()
        .map(|id| parse_uuid(id.as_ref(), "item id"))
        .collect::<Result<Vec<_>>>()?;
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

impl DeviceKeys {
    /// Signs a read decision from already-canonicalized `raw_ids`, returning both the
    /// [`ReadStatement`] and its wire bytes `TBS || signature`.
    fn sign_read_raw(
        &self,
        space_id: &str,
        sid: &[u8; 16],
        raw_ids: &[[u8; 16]],
        at_ms: u64,
        read: bool,
    ) -> Result<(ReadStatement, Vec<u8>)> {
        check_at_ms(at_ms)?;
        let signer = self.ed_public();
        let mut wire = build_tbs(sid, at_ms, read, raw_ids, &signer, SIGNATURE_LEN)?;
        let signature = self.sign(&wire);
        wire.extend_from_slice(&signature);
        let statement = ReadStatement {
            space_id: space_id.to_owned(),
            at_ms,
            read,
            item_ids: raw_ids.iter().map(format_uuid).collect(),
            signer_ed25519: signer.to_vec(),
            signature,
        };
        Ok((statement, wire))
    }

    /// Signs a read (`read = true`) or unread (`false`) decision for `item_ids` (1 to
    /// [`READ_MAX_ITEMS`] after removing duplicates; any order, the statement sorts them).
    /// `at_ms` above [`READ_AT_MS_MAX`] → `malformed_statement`.
    pub fn sign_read(
        &self,
        space_id: &str,
        item_ids: &[String],
        at_ms: u64,
        read: bool,
    ) -> Result<ReadStatement> {
        let raw_ids = canonical_id_bytes(item_ids)?;
        check_at_ms(at_ms)?;
        let sid = parse_uuid(space_id, "space id")?;
        let (statement, _wire) = self.sign_read_raw(space_id, &sid, &raw_ids, at_ms, read)?;
        Ok(statement)
    }
}

impl TrustStore {
    fn check_read_header(
        &self,
        statement: &ReadStatement,
    ) -> Result<([u8; 16], [u8; PUBLIC_KEY_LEN])> {
        let sid = parse_uuid(&statement.space_id, "space id")?;
        if sid != self.space_id_bytes() {
            return Err(CoreError::SpaceMismatch);
        }
        let signer: [u8; PUBLIC_KEY_LEN] = to_array(&statement.signer_ed25519, "signer")?;
        self.require_signer(&signer)?;
        Ok((sid, signer))
    }

    /// Verifies a read statement: same space (`space_mismatch`), signer trusted and not
    /// revoked (`untrusted_signer` / `revoked_device`), signature (`invalid_signature`).
    /// Revocation is evaluated now, like for a pin (spec §8.8.2).
    pub fn verify_read(&self, statement: &ReadStatement) -> Result<()> {
        let (sid, signer) = self.check_read_header(statement)?;
        let tbs = statement.tbs_with_parts(&sid, &signer)?;
        verify_signature(&signer, &tbs, &statement.signature)
    }

    /// Like [`verify_read`](Self::verify_read), returning the parsed item id bytes so the
    /// caller does not have to parse them again.
    pub(crate) fn verify_read_ids(&self, statement: &ReadStatement) -> Result<Vec<[u8; 16]>> {
        let (sid, signer) = self.check_read_header(statement)?;
        check_at_ms(statement.at_ms)?;
        let ids = statement.ids()?;
        let tbs = build_tbs(&sid, statement.at_ms, statement.read, &ids, &signer, 0)?;
        verify_signature(&signer, &tbs, &statement.signature)?;
        Ok(ids)
    }
}

// ---------------------------------------------------------------------------
// Local read book (spec §8.11.3, api-v1.md §7.3)
// ---------------------------------------------------------------------------

/// Read states known by this device, by `item_id`, independent of the items themselves (a
/// state may arrive before its item, e.g. history transfer). The twin of [`crate::PinBook`]
/// and [`crate::ArchiveBook`]; the registers are independent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadBook {
    /// By the 16 bytes of the id, copy-on-write: this book has an entry for every item ever
    /// read, and `Engine::with_crypto` clones the crypto state at each transaction even when
    /// `reads` is untouched.
    states: Arc<BTreeMap<[u8; 16], ReadState>>,
}

impl ReadBook {
    pub fn new() -> Self {
        Self::default()
    }

    /// Current state of `item_id`, if any decision is known.
    pub fn state(&self, item_id: &str) -> Option<ReadState> {
        let id = parse_uuid(item_id, "item id").ok()?;
        self.states.get(&id).copied()
    }

    /// Applies a state under last-writer-wins. Returns `true` if the state changed.
    /// Callers skip tombstoned items and call [`forget`](Self::forget) when a tombstone
    /// arrives. `state.at_ms` above [`READ_AT_MS_MAX`] → `malformed_statement`.
    pub fn merge(&mut self, item_id: &str, state: ReadState) -> Result<bool> {
        let id = parse_uuid(item_id, "item id")?;
        check_at_ms(state.at_ms)?;
        if self
            .states
            .get(&id)
            .is_some_and(|cur| !state.supersedes(cur))
        {
            return Ok(false);
        }
        Arc::make_mut(&mut self.states).insert(id, state);
        Ok(true)
    }

    /// Verifies a received statement ([`TrustStore::verify_read`]) and merges it for each item
    /// `keep` accepts (the caller refuses the tombstoned ones). Returns references into
    /// `statement.item_ids` for the items whose state changed.
    pub(crate) fn apply_statement_refs<'a>(
        &mut self,
        trust: &TrustStore,
        statement: &'a ReadStatement,
        mut keep: impl FnMut(&str) -> Result<bool>,
    ) -> Result<Vec<&'a str>> {
        let raw_ids = trust.verify_read_ids(statement)?;
        let state = statement.state();
        let mut changed = Vec::new();
        for (id_str, id_bytes) in statement.item_ids.iter().zip(raw_ids) {
            if self
                .states
                .get(&id_bytes)
                .is_some_and(|cur| !state.supersedes(cur))
            {
                continue;
            }
            if keep(id_str)? {
                Arc::make_mut(&mut self.states).insert(id_bytes, state);
                changed.push(id_str.as_str());
            }
        }
        Ok(changed)
    }

    /// Verifies a received statement ([`TrustStore::verify_read`]) and merges it for each item
    /// `keep` accepts (the caller refuses the tombstoned ones). Returns the items whose state
    /// changed.
    pub fn apply_statement(
        &mut self,
        trust: &TrustStore,
        statement: &ReadStatement,
        keep: impl FnMut(&str) -> Result<bool>,
    ) -> Result<Vec<String>> {
        Ok(self
            .apply_statement_refs(trust, statement, keep)?
            .into_iter()
            .map(str::to_owned)
            .collect())
    }

    /// Drops the state of a deleted item (tombstone). Returns the former state.
    pub fn forget(&mut self, item_id: &str) -> Option<ReadState> {
        let id = parse_uuid(item_id, "item id").ok()?;
        if !self.states.contains_key(&id) {
            return None;
        }
        Arc::make_mut(&mut self.states).remove(&id)
    }

    /// Like [`set_read`](Self::set_read), also returning the wire bytes of the signed
    /// statement so the caller can store them in the outbox without serializing it again.
    pub(crate) fn set_read_with_wire<S: AsRef<str>>(
        &mut self,
        keys: &DeviceKeys,
        trust: &TrustStore,
        current_key: &SpaceKey,
        item_ids: &[S],
        read: bool,
        now_ms: u64,
    ) -> Result<Option<(OutgoingItemState, Vec<u8>)>> {
        let raw_ids = canonical_id_bytes(item_ids)?;
        if raw_ids.is_empty() {
            return Ok(None);
        }
        let me = keys.ed_public();
        if me != trust.own_ed() {
            return Err(CoreError::input("keys do not belong to this store"));
        }
        trust.require_signer(&me)?;
        let mut at_ms = 0;
        for id in &raw_ids {
            at_ms = at_ms.max(ReadState::next_at_ms(self.states.get(id).copied(), now_ms)?);
        }
        let (statement, wire) = keys.sign_read_raw(
            &trust.space_id(),
            &trust.space_id_bytes(),
            &raw_ids,
            at_ms,
            read,
        )?;
        let eid_bytes = new_uuid_bytes()?;
        let envelope = seal_item_state_raw(&wire, &eid_bytes, current_key, &random_array()?)?;
        let state = statement.state();
        let states = Arc::make_mut(&mut self.states);
        for id in raw_ids {
            if states.get(&id).is_none_or(|cur| state.supersedes(cur)) {
                states.insert(id, state);
            }
        }
        Ok(Some((
            OutgoingItemState {
                event_id: format_uuid(&eid_bytes),
                key_epoch: current_key.epoch(),
                envelope,
                statement: StateStatement::Read(statement),
            },
            wire,
        )))
    }

    /// User decision on this device: marks `item_ids` read (`read = true`) or unread.
    ///
    /// The caller passes only the items whose shown state differs from `read` (an item
    /// without a state has the one its device first gave it, which the book does not know).
    /// One statement for all of them, signed at the latest [`ReadState::next_at_ms`] of the
    /// lot so that it supersedes every state the user saw; applied locally at once. Returns
    /// the sealed event to upload under the current space key, or `None` when `item_ids` is
    /// empty. More than [`READ_MAX_ITEMS`] distinct ids → `malformed_statement` (the caller
    /// splits).
    pub fn set_read(
        &mut self,
        keys: &DeviceKeys,
        trust: &TrustStore,
        current_key: &SpaceKey,
        item_ids: &[String],
        read: bool,
        now_ms: u64,
    ) -> Result<Option<OutgoingItemState>> {
        Ok(self
            .set_read_with_wire(keys, trust, current_key, item_ids, read, now_ms)?
            .map(|(out, _)| out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::ArchiveStatement;
    use crate::keyring::SpaceKeyRing;
    use crate::pin::{
        open_item_state, read_item_state_header, ItemStateKind, PinStatement, ReceivedItemState,
        ITEM_STATE_ENVELOPE_LEN,
    };

    const SPACE: &str = "11111111-1111-4111-8111-111111111111";
    const ITEM: &str = "22222222-2222-4222-8222-222222222222";
    const ITEM_2: &str = "33333333-3333-4333-8333-333333333333";

    fn stores() -> (DeviceKeys, DeviceKeys, TrustStore, TrustStore) {
        let a = DeviceKeys::generate().unwrap();
        let b = DeviceKeys::generate().unwrap();
        let mut ta = TrustStore::new(SPACE, &a.public(), 1).unwrap();
        ta.add_verified_peer(&b.public()).unwrap();
        let mut tb = TrustStore::new(SPACE, &b.public(), 1).unwrap();
        tb.add_verified_peer(&a.public()).unwrap();
        (a, b, ta, tb)
    }

    fn ids(n: usize) -> Vec<String> {
        (0..n)
            .map(|i| {
                let mut b = [0x40u8; 16];
                b[..8].copy_from_slice(&(i as u64).to_be_bytes());
                b[6] = 0x40;
                b[8] = 0x80;
                format_uuid(&b)
            })
            .collect()
    }

    #[test]
    fn lengths() {
        assert_eq!(labels::SIG_READ.len(), 16);
        assert_eq!(READ_STATEMENT_BASE_LEN, 139);
        assert_eq!(read_statement_len(1), 155);
        // Seven items still fit the block of a pin; the largest statement fits the envelope.
        assert_eq!(READ_ITEMS_IN_ONE_BLOCK, 7);
        const { assert!(read_statement_len(READ_ITEMS_IN_ONE_BLOCK) < PAYLOAD_PAD_BLOCK) };
        const { assert!(read_statement_len(READ_MAX_ITEMS) < crate::pin::MAX_ITEM_STATE_PADDED_LEN) };
        // No label is a prefix of another once terminated by 0x00.
        let term = |l: &[u8]| [l, &[0]].concat();
        let (r, p, a) = (
            term(labels::SIG_READ),
            term(labels::SIG_PIN),
            term(labels::SIG_ARCHIVE),
        );
        assert!(!r.starts_with(&p) && !p.starts_with(&r));
        assert!(!r.starts_with(&a) && !a.starts_with(&r));
    }

    #[test]
    fn last_writer_wins_and_a_tie_reads() {
        let s = |read, at_ms| ReadState { read, at_ms };
        assert!(s(false, 2).supersedes(&s(true, 1)));
        assert!(s(true, 5).supersedes(&s(false, 5)));
        assert!(!s(false, 5).supersedes(&s(true, 5)));
        assert!(!s(true, 5).supersedes(&s(true, 5)));
        let evs = [s(true, 10), s(false, 30), s(true, 20), s(true, 30)];
        let fold = |order: &[usize]| {
            order
                .iter()
                .fold(ReadState::default(), |acc, i| acc.merge(evs[*i]))
        };
        assert_eq!(fold(&[0, 1, 2, 3]), s(true, 30));
        assert_eq!(fold(&[3, 2, 1, 0]), s(true, 30));
        assert_eq!(ReadState::next_at_ms(None, 100).unwrap(), 100);
        assert_eq!(ReadState::next_at_ms(Some(s(true, 500)), 100).unwrap(), 501);
        assert_eq!(
            ReadState::next_at_ms(None, READ_AT_MS_MAX + 1)
                .unwrap_err()
                .code(),
            "malformed_statement"
        );
    }

    #[test]
    fn a_statement_sorts_its_items_and_round_trips() {
        let (a, ..) = stores();
        let s = a
            .sign_read(SPACE, &[ITEM_2.into(), ITEM.into(), ITEM_2.into()], 7, true)
            .unwrap();
        assert_eq!(s.item_ids, vec![ITEM.to_owned(), ITEM_2.to_owned()]);
        let wire = s.to_bytes().unwrap();
        assert_eq!(wire.len(), read_statement_len(2));
        assert_eq!(ReadStatement::from_bytes(&wire).unwrap(), s);
        s.verify_signature().unwrap();
        assert!(a.sign_read(SPACE, &[], 7, true).is_err());
        assert!(a
            .sign_read(SPACE, &ids(READ_MAX_ITEMS + 1), 7, true)
            .is_err());
        assert!(a.sign_read(SPACE, &ids(READ_MAX_ITEMS), 7, false).is_ok());
        assert!(a.sign_read(SPACE, &["nope".into()], 7, true).is_err());
        assert_eq!(
            a.sign_read(SPACE, &[ITEM.into()], READ_AT_MS_MAX + 1, true)
                .unwrap_err()
                .code(),
            "malformed_statement"
        );
    }

    #[test]
    fn malformed_wire_forms_are_refused() {
        let (a, ..) = stores();
        let s = a
            .sign_read(SPACE, &[ITEM.into(), ITEM_2.into()], 5, true)
            .unwrap();
        let wire = s.to_bytes().unwrap();
        let code = |w: &[u8]| ReadStatement::from_bytes(w).unwrap_err().code();
        let head = labels::SIG_READ.len() + 1 + 16 + 8;
        // Unknown state byte.
        let mut w = wire.clone();
        w[head] = 2;
        assert_eq!(code(&w), "malformed_statement");
        // A count that is not the one of the length.
        let mut w = wire.clone();
        w[head + 1] = 1;
        assert_eq!(code(&w), "malformed_statement");
        // Items out of order, and twice the same.
        let mut w = wire.clone();
        let (first, second) = (head + 2, head + 2 + 16);
        let (x, y) = (w[first..second].to_vec(), w[second..second + 16].to_vec());
        w[first..second].copy_from_slice(&y);
        w[second..second + 16].copy_from_slice(&x);
        assert_eq!(code(&w), "malformed_statement");
        let mut w = wire.clone();
        w[second..second + 16].copy_from_slice(&x);
        assert_eq!(code(&w), "malformed_statement");
        // Lengths: one byte short, no item, too many items.
        assert_eq!(code(&wire[..wire.len() - 1]), "malformed_statement");
        assert_eq!(
            code(&wire[..READ_STATEMENT_BASE_LEN]),
            "malformed_statement"
        );
        let too_long = vec![0u8; read_statement_len(READ_MAX_ITEMS + 1)];
        assert_eq!(code(&too_long), "malformed_statement");
    }

    #[test]
    fn read_roundtrip_between_devices_and_back_to_unread() {
        let (a, b, ta, tb) = stores();
        let key = SpaceKey::generate(1).unwrap();
        let mut book_a = ReadBook::new();
        let out = book_a
            .set_read(&a, &ta, &key, &[ITEM.into(), ITEM_2.into()], true, 1_000)
            .unwrap()
            .unwrap();
        assert_eq!(
            book_a.state(ITEM),
            Some(ReadState {
                read: true,
                at_ms: 1_000
            })
        );
        // Same envelope size as a pin, and the ids are nowhere in it.
        assert_eq!(out.envelope.len(), ITEM_STATE_ENVELOPE_LEN);
        let iid = parse_uuid(ITEM, "id").unwrap();
        assert!(!out.envelope.windows(16).any(|w| w == iid));
        assert!(book_a
            .set_read(&a, &ta, &key, &[], true, 2_000)
            .unwrap()
            .is_none());

        let ring = SpaceKeyRing::new(key.clone());
        let mut book_b = ReadBook::new();
        let ReceivedItemState::Opened(o) =
            ring.open_received_state(&out.envelope, &out.event_id, 7)
        else {
            panic!("opened expected")
        };
        let ItemStateKind::Read(s) = &o.state else {
            panic!("read expected")
        };
        // One of the two items is tombstoned on B: only the other one is applied.
        let changed = book_b
            .apply_statement(&tb, s, |id| Ok(id != ITEM_2))
            .unwrap();
        assert_eq!(changed, vec![ITEM.to_owned()]);
        assert!(book_b.state(ITEM_2).is_none());
        assert!(
            book_b.apply_statement(&tb, s, |_| Ok(true)).unwrap() == vec![ITEM_2.to_owned()],
            "the replay changes only what was not applied"
        );

        // B marks one unread with a clock behind: signed after the state it saw.
        let un = book_b
            .set_read(&b, &tb, &key, &[ITEM.into()], false, 500)
            .unwrap()
            .unwrap();
        assert_eq!(un.statement.at_ms(), 1_001);
        let opened = open_item_state(&un.envelope, &un.event_id, &key).unwrap();
        let ItemStateKind::Read(s) = opened.state else {
            panic!("read expected")
        };
        assert_eq!(
            book_a.apply_statement(&ta, &s, |_| Ok(true)).unwrap(),
            vec![ITEM.to_owned()]
        );
        assert_eq!(book_a, book_b);
        assert!(!book_a.state(ITEM).unwrap().read);
        assert!(book_a.state(ITEM_2).unwrap().read);
        assert!(book_a.forget(ITEM).is_some());
        assert!(book_a.state(ITEM).is_none());
    }

    #[test]
    fn a_large_statement_grows_by_blocks_and_stays_a_valid_envelope() {
        let (a, _b, ta, _tb) = stores();
        let key = SpaceKey::generate(1).unwrap();
        let mut book = ReadBook::new();
        let one_block = book
            .set_read(&a, &ta, &key, &ids(READ_ITEMS_IN_ONE_BLOCK), true, 10)
            .unwrap()
            .unwrap();
        assert_eq!(one_block.envelope.len(), ITEM_STATE_ENVELOPE_LEN);
        let two_blocks = book
            .set_read(&a, &ta, &key, &ids(READ_ITEMS_IN_ONE_BLOCK + 1), false, 20)
            .unwrap()
            .unwrap();
        assert_eq!(
            two_blocks.envelope.len(),
            ITEM_STATE_ENVELOPE_LEN + PAYLOAD_PAD_BLOCK
        );
        let most = book
            .set_read(&a, &ta, &key, &ids(READ_MAX_ITEMS), true, 30)
            .unwrap()
            .unwrap();
        // What the relay checks (`api-v1.md` §4.8).
        read_item_state_header(&most.envelope).unwrap();
        let opened = open_item_state(&most.envelope, &most.event_id, &key).unwrap();
        let ItemStateKind::Read(s) = opened.state else {
            panic!("read expected")
        };
        assert_eq!(s.item_ids.len(), READ_MAX_ITEMS);
        assert!(book
            .set_read(&a, &ta, &key, &ids(READ_MAX_ITEMS + 1), true, 40)
            .is_err());
    }

    #[test]
    fn rejections() {
        let (a, _b, ta, _tb) = stores();
        let s = a.sign_read(SPACE, &[ITEM.into()], 5, true).unwrap();
        let mut forged = s.clone();
        forged.read = false;
        assert_eq!(
            ta.verify_read(&forged).unwrap_err(),
            CoreError::InvalidSignature
        );
        let mut more = s.clone();
        more.item_ids.push(ITEM_2.into());
        assert_eq!(
            ta.verify_read(&more).unwrap_err(),
            CoreError::InvalidSignature
        );
        let d = DeviceKeys::generate().unwrap();
        let sd = d.sign_read(SPACE, &[ITEM.into()], 5, true).unwrap();
        assert_eq!(ta.verify_read(&sd).unwrap_err(), CoreError::UntrustedSigner);
        let mut book = ReadBook::new();
        assert!(book.apply_statement(&ta, &sd, |_| Ok(true)).is_err());
        assert!(book.state(ITEM).is_none());
        let other_space = "44444444-4444-4444-8444-444444444444";
        let so = a.sign_read(other_space, &[ITEM.into()], 5, true).unwrap();
        assert_eq!(ta.verify_read(&so).unwrap_err(), CoreError::SpaceMismatch);
    }

    #[test]
    fn a_read_statement_is_no_pin_and_no_archive() {
        let (a, ..) = stores();
        let read = a.sign_read(SPACE, &[ITEM.into()], 5, true).unwrap();
        let wire = read.to_bytes().unwrap();
        assert!(PinStatement::from_bytes(&wire).is_err());
        assert!(ArchiveStatement::from_bytes(&wire).is_err());
        let pin = a.sign_pin(SPACE, ITEM, 5, true).unwrap();
        assert!(ReadStatement::from_bytes(&pin.to_bytes().unwrap()).is_err());
        let arc = a.sign_archive(SPACE, ITEM, 5, true).unwrap();
        assert!(ReadStatement::from_bytes(&arc.to_bytes().unwrap()).is_err());
    }
}
