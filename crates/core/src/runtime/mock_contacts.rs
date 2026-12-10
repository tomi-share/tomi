//! The contacts half of the in-memory relay double (`api-v1.md` §4.15, feature `contacts`).
//!
//! A [`MockRelay`](super::mock::MockRelay) is **one space**. Contacts cross two spaces of **one**
//! relay, so several mock relays share a [`ContactHub`] ([`MockRelay::join_contact_hub`]): the hub is
//! the relay's contact tables (links, device sets, inboxes, channels) and reaches the spaces it
//! holds only for what a space owns (its members, the items its devices posted, its doorbells).
//!
//! It implements the same contract as `apps/relay/src/routes/contacts.rs` and is checked against the
//! cases of `apps/relay/tests/contacts.rs`: a link is active only when both halves agree; every "no"
//! of a sender (inactive, removed, blocked, unknown, never registered) is **the same `404`**; a
//! deposit needs a live session and, in this order, an active link, then a recipient that lists a
//! contact-capable device (`409 recipient_not_capable`); an offer is visible to its recipients only
//! once committed with complete blobs; `claim` leases for 900 s and one device wins; a withdrawal
//! cannot cut in after a claim; budgets are the five of §8.4 (without the relay-wide ones).
//!
//! Deterministic: nothing here reads a clock of its own (the caller's relay gives `now`, the
//! shared test clock) and nothing runs in the background: every call first applies what the
//! relay's maintenance would have done by `now` (leases that ran out, offers past their lifetime,
//! reservations nobody claimed), ringing the recipients like the relay does. Locks: the hub's lock
//! is taken first and a space's state lock below it, never the other way round; a transport call
//! releases its own space's lock before it enters the hub.

#![cfg_attr(not(test), allow(dead_code))]

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine as _;

use crate::contacts::{DeviceSet, MAX_RECIPIENT_DEVICES};

/// How many values of `n` of a space's device sets are kept and served to its contacts.
const DEVICE_SET_CHAIN: usize = 16;
use crate::runtime::mock::State;
use crate::runtime::transport::*;

/// The relay's wire limit of one part of a blob (`max_upload_part_bytes`).
const MAX_PART_BYTES: u64 = 1_048_576;
/// A lease is renewed by the same device for at most this long in all (`§4.15.4`).
const LEASE_MAX_MS: i64 = 2 * 3_600_000;
/// `closed` of the inbox lists the last 48 hours.
const CLOSED_WINDOW_MS: i64 = 48 * 3_600_000;
const OFFER_MAGIC: &[u8; 4] = b"TOFR";
const RECIPIENT_ENTRY: usize = 136;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn api<T>(status: u16, code: &str) -> TResult<T> {
    Err(RelayError::api(status, code))
}

/// The one answer of every "no" of a sender, whatever the reason (`§4.15.3`).
fn not_found<T>() -> TResult<T> {
    api(404, "not_found")
}

fn with_n(status: u16, code: &str, n: u64) -> RelayError {
    RelayError::problem(ApiProblem {
        status,
        code: code.to_owned(),
        n: Some(n),
        ..ApiProblem::default()
    })
}

fn inbox_full<T>(scope: &str) -> TResult<T> {
    Err(RelayError::problem(ApiProblem {
        status: 507,
        code: "inbox_full".into(),
        scope: Some(scope.to_owned()),
        ..ApiProblem::default()
    }))
}

/// Who calls: the caller's space and device, from its session, and the time of its relay.
#[derive(Debug, Clone)]
pub struct Caller {
    pub space: String,
    pub device: String,
    pub sign_pk: Vec<u8>,
    pub now: i64,
}

/// Who calls a contact channel route: a device with its session, or the holder of a channel token.
#[derive(Clone, Copy)]
pub enum ChanAuth<'a> {
    Device(&'a Caller),
    Token(&'a str),
}

/// Limits of the double: the defaults of `api-v1.md` §8, changeable by a test.
#[derive(Debug, Clone)]
pub struct HubLimits {
    pub max_links: usize,
    pub offer_ttl_ms: i64,
    pub lease_ms: i64,
    pub reservation_ttl_ms: i64,
    pub max_pending_offers: usize,
    /// Reserved or attached bytes per link (`contact_max_pending_bytes`).
    pub link_bytes: u64,
    /// Bytes one sender space holds in all inboxes (`contact_sender_bytes`).
    pub sender_bytes: u64,
    /// Bytes one sender space keeps reserved without an offer (`contact_sender_unattached_bytes`).
    pub unattached_bytes: u64,
    /// Bytes one recipient space holds (`contact_inbox_bytes`).
    pub recipient_bytes: u64,
    pub max_envelope_bytes: usize,
    pub max_blobs_per_item: usize,
    pub max_blob_bytes: u64,
    pub max_item_blob_bytes: u64,
    pub channels_max_open: usize,
    pub channel_ttl_ms: i64,
    pub channel_max_messages: usize,
    pub channel_max_message_bytes: usize,
    /// Real time a long poll waits at most, whatever `wait` asks.
    pub long_poll_cap_ms: u64,
}

impl Default for HubLimits {
    fn default() -> Self {
        Self {
            max_links: 500,
            offer_ttl_ms: 604_800_000,
            lease_ms: 900_000,
            reservation_ttl_ms: 3_600_000,
            max_pending_offers: 5,
            link_bytes: 104_857_600,
            sender_bytes: 134_217_728,
            unattached_bytes: 104_857_600,
            recipient_bytes: 524_288_000,
            max_envelope_bytes: 16_384,
            max_blobs_per_item: 32,
            max_blob_bytes: 26_279_936,
            max_item_blob_bytes: 105_119_744,
            channels_max_open: 2,
            channel_ttl_ms: 120_000,
            channel_max_messages: 8,
            channel_max_message_bytes: 8192,
            long_poll_cap_ms: 20,
        }
    }
}

/// One half of a link.
#[derive(Debug, Clone)]
struct Half {
    own: [u8; 32],
    peer: [u8; 32],
    generation: u64,
    registered: bool,
    at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OState {
    Pending,
    Claimed,
    Accepted,
    Refused,
    Withdrawn,
    Expired,
}

#[derive(Debug, Clone)]
struct Offer {
    sender: String,
    envelope: Vec<u8>,
    /// `SHA-256(envelope || sorted blob ids)`: what idempotence compares, kept after the offer closes.
    hash: [u8; 32],
    /// Empty: the offer concerns every contact-capable member (a format this build does not read).
    recipients: Vec<[u8; 32]>,
    state: OState,
    created: i64,
    expires: i64,
    claim_device: Option<String>,
    lease_until: Option<i64>,
    claim_started: Option<i64>,
    closed_at: Option<i64>,
    item_id: Option<String>,
    seq: u64,
    /// The blob of the message, which the recipient's devices read before any claim.
    message_blob: Option<String>,
}

impl Offer {
    fn live_lease(&self, now: i64) -> bool {
        self.state == OState::Claimed && self.lease_until.is_some_and(|l| l > now)
    }

    /// The state as it stands at `now`: a lease that ran out is a pending offer again.
    fn effective(&self, now: i64) -> OState {
        let live = self.live_lease(now);
        match self.state {
            OState::Pending | OState::Claimed if !live && self.expires <= now => OState::Expired,
            OState::Claimed if !live => OState::Pending,
            s => s,
        }
    }

    fn visible_to(&self, who: &Caller) -> bool {
        self.recipients.is_empty() || self.recipients.iter().any(|r| r.as_slice() == who.sign_pk)
    }
}

#[derive(Debug, Clone)]
struct InboxBlob {
    sender: String,
    size: u64,
    data: Vec<u8>,
    offer: Option<String>,
    last_activity: i64,
}

#[derive(Debug, Default)]
struct Inbox {
    seq: u64,
    offers: BTreeMap<String, Offer>,
    blobs: BTreeMap<String, InboxBlob>,
}

/// A closed offer: its envelope dropped, its lease cleared, its blobs purged, a new `seq`.
fn close(inbox: &mut Inbox, id: &str, state: OState, now: i64) {
    inbox.seq += 1;
    if let Some(o) = inbox.offers.get_mut(id) {
        o.state = state;
        o.closed_at = Some(now);
        o.envelope = Vec::new();
        o.claim_device = None;
        o.lease_until = None;
        o.claim_started = None;
        o.seq = inbox.seq;
    }
    inbox.blobs.retain(|_, b| b.offer.as_deref() != Some(id));
}

struct HubChannel {
    space: String,
    creator: String,
    state: ChannelState,
    expires: i64,
    token: Option<String>,
    inviter: Vec<(u64, Vec<u8>)>,
    joiner: Vec<(u64, Vec<u8>)>,
    next_index: u64,
}

struct Hub {
    limits: HubLimits,
    spaces: BTreeMap<String, Weak<Mutex<State>>>,
    /// Link halves by space, then by peer.
    links: BTreeMap<String, BTreeMap<String, Half>>,
    /// The statements of the highest `n` of each space (one, or two for a fork).
    sets: BTreeMap<String, Vec<(u64, Vec<u8>)>>,
    /// The statements below the highest `n` that are kept for contacts (ascending `n`), so that one
    /// that missed a statement still follows the chain: with `sets`, the last 16 values of `n`.
    history: BTreeMap<String, Vec<(u64, Vec<u8>)>>,
    inboxes: BTreeMap<String, Inbox>,
    channels: BTreeMap<String, HubChannel>,
}

/// The contact tables of one relay, shared by the mock relays that stand for its spaces.
pub struct ContactHub {
    st: Mutex<Hub>,
    cv: Condvar,
}

/// Parsed clear header of a format-1 offer envelope (`contacts-v1.md` §6.2).
struct Header {
    offer_id: [u8; 16],
    sender_space: [u8; 16],
    recipient_space: [u8; 16],
    recipients: Vec<[u8; 32]>,
}

/// `Ok(None)` for another `offer_format` (a newer sender: accepted unchecked); `422` for a
/// format-1 envelope that is not well formed.
fn read_offer_header(env: &[u8]) -> TResult<Option<Header>> {
    let bad = || api::<Option<Header>>(422, "validation_failed");
    if env.len() < 8 || &env[..4] != OFFER_MAGIC {
        return bad();
    }
    if env[4..8] != 1u32.to_be_bytes() {
        return Ok(None);
    }
    if env.len() < 57 {
        return bad();
    }
    let n = usize::from(env[56]);
    if !(1..=MAX_RECIPIENT_DEVICES).contains(&n) || env.len() < 57 + RECIPIENT_ENTRY * n + 24 + 16 {
        return bad();
    }
    let arr16 = |a: usize| <[u8; 16]>::try_from(&env[a..a + 16]).unwrap_or([0; 16]);
    let recipients: Vec<[u8; 32]> = (0..n)
        .map(|k| {
            let at = 57 + RECIPIENT_ENTRY * k;
            <[u8; 32]>::try_from(&env[at..at + 32]).unwrap_or([0; 32])
        })
        .collect();
    if !recipients.windows(2).all(|w| w[0] < w[1]) {
        return bad();
    }
    Ok(Some(Header {
        offer_id: arr16(8),
        sender_space: arr16(24),
        recipient_space: arr16(40),
        recipients,
    }))
}

fn space_bytes(space: &str) -> Option<[u8; 16]> {
    uuid::Uuid::parse_str(space).ok().map(|u| *u.as_bytes())
}

impl ContactHub {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            st: Mutex::new(Hub {
                limits: HubLimits::default(),
                spaces: BTreeMap::new(),
                links: BTreeMap::new(),
                sets: BTreeMap::new(),
                history: BTreeMap::new(),
                inboxes: BTreeMap::new(),
                channels: BTreeMap::new(),
            }),
            cv: Condvar::new(),
        })
    }

    /// Declares that `space` lives in `state`: the hub reaches it for its members, its items and its
    /// doorbells. Called by [`MockRelay::join_contact_hub`](super::mock::MockRelay::join_contact_hub).
    pub fn register(&self, space: &str, state: Weak<Mutex<State>>) {
        lock(&self.st).spaces.insert(space.to_owned(), state);
    }

    /// Changes the limits (a test that wants a small budget).
    pub fn set_limits(&self, f: impl FnOnce(&mut HubLimits)) {
        f(&mut lock(&self.st).limits);
    }

    // --- inspection, for assertions ---

    /// The state of an offer in the inbox of `space`, by its wire name, or `None` if unknown.
    pub fn offer_state(&self, space: &str, offer_id: &str) -> Option<&'static str> {
        let h = lock(&self.st);
        let o = h.inboxes.get(space)?.offers.get(offer_id)?;
        Some(match o.state {
            OState::Pending => "pending",
            OState::Claimed => "claimed",
            OState::Accepted => "accepted",
            OState::Refused => "refused",
            OState::Withdrawn => "withdrawn",
            OState::Expired => "expired",
        })
    }

    /// The `seq` counter of the inbox of `space`.
    pub fn inbox_seq(&self, space: &str) -> u64 {
        lock(&self.st).inboxes.get(space).map_or(0, |i| i.seq)
    }

    /// How many blobs (reserved or attached) the inbox of `space` holds.
    pub fn blob_count(&self, space: &str) -> usize {
        lock(&self.st)
            .inboxes
            .get(space)
            .map_or(0, |i| i.blobs.len())
    }

    /// Whether the inbox of `space` still holds the bytes of a blob.
    pub fn has_blob(&self, space: &str, blob_id: &str) -> bool {
        lock(&self.st)
            .inboxes
            .get(space)
            .is_some_and(|i| i.blobs.contains_key(blob_id))
    }

    /// The envelope an offer was deposited with (a recipient never reads it from here).
    pub fn envelope_of(&self, space: &str, offer_id: &str) -> Option<Vec<u8>> {
        lock(&self.st)
            .inboxes
            .get(space)?
            .offers
            .get(offer_id)
            .map(|o| o.envelope.clone())
    }

    /// Runs what the relay's maintenance would have done by `now` (also done by every call).
    pub fn maintenance(&self, now: i64) {
        lock(&self.st).sweep(now);
    }

    // --- links (§4.15.2) ---

    pub fn put_link(
        &self,
        who: &Caller,
        peer: &str,
        req: &ContactLinkRequest,
    ) -> TResult<ContactLinkState> {
        let mut h = lock(&self.st);
        h.sweep(who.now);
        if peer == who.space || peer.is_empty() || req.generation == 0 {
            return api(422, "validation_failed");
        }
        let now = who.now;
        if req.state == ContactLinkState::Removed {
            h.remove_link(who, peer, req.generation);
            return Ok(ContactLinkState::Removed);
        }
        let max = h.limits.max_links;
        let halves = h.links.entry(who.space.clone()).or_default();
        let conflict = || api::<ContactLinkState>(409, "link_conflict");
        // The peer anchor of a registered half is unique in the space.
        let taken = halves
            .iter()
            .any(|(p, l)| p != peer && l.registered && l.peer == req.peer_anchor);
        match halves.get(peer).cloned() {
            None => {
                if halves.len() >= max || taken {
                    return conflict();
                }
            }
            Some(l) => {
                let same = l.registered && l.own == req.own_anchor && l.peer == req.peer_anchor;
                if same && req.generation <= l.generation {
                    return Ok(ContactLinkState::Registered);
                }
                if req.generation <= l.generation || taken {
                    return conflict();
                }
            }
        }
        halves.insert(
            peer.to_owned(),
            Half {
                own: req.own_anchor,
                peer: req.peer_anchor,
                generation: req.generation,
                registered: true,
                at: now,
            },
        );
        Ok(ContactLinkState::Registered)
    }

    pub fn links(&self, who: &Caller) -> TResult<Vec<ContactLinkHalf>> {
        let mut h = lock(&self.st);
        h.sweep(who.now);
        let mut v: Vec<ContactLinkHalf> = h
            .links
            .get(&who.space)
            .into_iter()
            .flatten()
            .map(|(peer, l)| ContactLinkHalf {
                peer_space_id: peer.clone(),
                own_anchor: l.own,
                peer_anchor: l.peer,
                generation: l.generation,
                state: if l.registered {
                    ContactLinkState::Registered
                } else {
                    ContactLinkState::Removed
                },
                registered_at_ms: l.at,
            })
            .collect();
        v.sort_by(|a, b| {
            (a.registered_at_ms, &a.peer_space_id).cmp(&(b.registered_at_ms, &b.peer_space_id))
        });
        Ok(v)
    }

    // --- device sets (§4.15.2) ---

    pub fn put_device_set(&self, who: &Caller, statement: &[u8]) -> TResult<DeviceSetPut> {
        let mut h = lock(&self.st);
        h.sweep(who.now);
        let invalid = || api::<DeviceSetPut>(422, "validation_failed");
        let Ok(set) = DeviceSet::from_bytes(statement) else {
            return invalid();
        };
        if set.verify_signature().is_err()
            || Some(set.space_id) != space_bytes(&who.space)
            || set.signer.as_slice() != who.sign_pk.as_slice()
        {
            return invalid();
        }
        // Every listed entry is a current non-revoked member with the same keys.
        let members = h.live_members(&who.space);
        let listed_live = set.entries.iter().all(|e| {
            members
                .iter()
                .any(|(_, sign, kx)| sign == &e.ed25519 && kx == &e.x25519)
        });
        if !listed_live {
            return invalid();
        }
        let stored = h.sets.entry(who.space.clone()).or_default();
        let top = stored.first().map(|s| s.0);
        match top {
            Some(t) if set.n < t => Err(with_n(409, "device_set_stale", t)),
            Some(t) if set.n == t => {
                if stored.iter().any(|s| s.1 == statement) {
                    return Ok(DeviceSetPut { created: false });
                }
                if stored.len() >= 2 {
                    return Err(with_n(409, "device_set_conflict", t));
                }
                stored.push((set.n, statement.to_vec()));
                Ok(DeviceSetPut { created: true })
            }
            _ => {
                let older = std::mem::replace(stored, vec![(set.n, statement.to_vec())]);
                let kept = h.history.entry(who.space.clone()).or_default();
                kept.extend(older);
                let mut ns: Vec<u64> = kept.iter().map(|s| s.0).collect();
                ns.dedup();
                if let Some(&floor) = ns.iter().rev().nth(DEVICE_SET_CHAIN - 2) {
                    kept.retain(|s| s.0 >= floor);
                }
                Ok(DeviceSetPut { created: true })
            }
        }
    }

    pub fn own_device_set(&self, who: &Caller) -> TResult<StoredDeviceSets> {
        let mut h = lock(&self.st);
        h.sweep(who.now);
        h.stored_sets(&who.space)
    }

    pub fn device_set(&self, who: &Caller, peer: &str) -> TResult<StoredDeviceSets> {
        let mut h = lock(&self.st);
        h.sweep(who.now);
        h.active_peer(&who.space, peer)?;
        let mut top = h.stored_sets(peer)?;
        let mut chain: Vec<Vec<u8>> = h
            .history
            .get(peer)
            .map(|v| v.iter().map(|s| s.1.clone()).collect())
            .unwrap_or_default();
        chain.append(&mut top.statements);
        top.statements = chain;
        Ok(top)
    }

    // --- deposit (§4.15.3) ---

    pub fn create_blob(
        &self,
        who: &Caller,
        peer: &str,
        blob_id: &str,
        size: u64,
    ) -> TResult<BlobStatus> {
        let mut h = lock(&self.st);
        h.sweep(who.now);
        h.depositable(who, peer)?;
        if size == 0 {
            return api(422, "validation_failed");
        }
        if size > h.limits.max_blob_bytes {
            return api(413, "payload_too_large");
        }
        if let Some(b) = h.inboxes.get(peer).and_then(|i| i.blobs.get(blob_id)) {
            if b.sender == who.space && b.size == size {
                return Ok(blob_status(blob_id, b));
            }
            return api(409, "blob_id_conflict");
        }
        h.check_budget(peer, &who.space, size)?;
        let blob = InboxBlob {
            sender: who.space.clone(),
            size,
            data: Vec::new(),
            offer: None,
            last_activity: who.now,
        };
        let status = blob_status(blob_id, &blob);
        h.inboxes
            .entry(peer.to_owned())
            .or_default()
            .blobs
            .insert(blob_id.to_owned(), blob);
        Ok(status)
    }

    pub fn blob_status(&self, who: &Caller, peer: &str, blob_id: &str) -> TResult<BlobStatus> {
        let mut h = lock(&self.st);
        h.sweep(who.now);
        h.active_peer(&who.space, peer)?;
        match h.sender_blob(peer, &who.space, blob_id) {
            Some(b) => Ok(blob_status(blob_id, b)),
            None => not_found(),
        }
    }

    pub fn put_blob_part(
        &self,
        who: &Caller,
        peer: &str,
        blob_id: &str,
        offset: u64,
        data: &[u8],
    ) -> TResult<u64> {
        let mut h = lock(&self.st);
        h.sweep(who.now);
        h.active_peer(&who.space, peer)?;
        let Some(b) = h.sender_blob(peer, &who.space, blob_id).cloned() else {
            return not_found();
        };
        if b.data.len() as u64 == b.size || b.offer.is_some() {
            return api(409, "blob_attached");
        }
        if offset != b.data.len() as u64 {
            return Err(RelayError::problem(ApiProblem {
                status: 409,
                code: "upload_offset_mismatch".into(),
                upload_offset: Some(b.data.len() as u64),
                ..ApiProblem::default()
            }));
        }
        if data.is_empty() {
            return api(422, "validation_failed");
        }
        if data.len() as u64 > MAX_PART_BYTES || offset + data.len() as u64 > b.size {
            return api(413, "payload_too_large");
        }
        let Some(row) = h
            .inboxes
            .get_mut(peer)
            .and_then(|i| i.blobs.get_mut(blob_id))
        else {
            return not_found();
        };
        row.data.extend_from_slice(data);
        row.last_activity = who.now;
        Ok(row.data.len() as u64)
    }

    pub fn delete_blob(&self, who: &Caller, peer: &str, blob_id: &str) -> TResult<()> {
        let mut h = lock(&self.st);
        h.sweep(who.now);
        h.active_peer(&who.space, peer)?;
        match h.sender_blob(peer, &who.space, blob_id) {
            None => return not_found(),
            Some(b) if b.offer.is_some() => return api(409, "blob_attached"),
            Some(_) => {}
        }
        if let Some(i) = h.inboxes.get_mut(peer) {
            i.blobs.remove(blob_id);
        }
        Ok(())
    }

    pub fn post_offer(&self, who: &Caller, peer: &str, req: &PostOffer) -> TResult<OfferPosted> {
        let mut h = lock(&self.st);
        h.sweep(who.now);
        // The link first, then the idempotence lookup, then the recipient's device set (`api-v1.md`
        // section 4.15.3): a post whose answer was lost is answered with the original.
        h.active_peer(&who.space, peer)?;
        let mut sorted = req.blob_ids.clone();
        sorted.sort();
        let distinct: BTreeSet<&String> = sorted.iter().collect();
        if sorted.is_empty() || distinct.len() != sorted.len() {
            return api(422, "validation_failed");
        }
        // The files, then the message's blob (`contact_messages`): the protocol's bound on the list,
        // the operator's on the files.
        if req
            .message_blob_id
            .as_ref()
            .is_some_and(|m| !req.blob_ids.contains(m))
        {
            return api(422, "validation_failed");
        }
        let n_files = sorted.len() - usize::from(req.message_blob_id.is_some());
        if sorted.len() > crate::contacts::MAX_OFFER_BLOBS
            || n_files > crate::contacts::MAX_OFFER_FILES
            || n_files > h.limits.max_blobs_per_item
        {
            return api(422, "validation_failed");
        }
        if req.envelope.len() > h.limits.max_envelope_bytes {
            return api(413, "payload_too_large");
        }
        let hash = {
            let ids: Vec<&[u8]> = sorted.iter().map(|b| b.as_bytes()).collect();
            let mut parts: Vec<&[u8]> = vec![&req.envelope];
            parts.extend(ids);
            crate::crypto::sha256(&parts)
        };
        // Idempotence first.
        if let Some(o) = h
            .inboxes
            .get(peer)
            .and_then(|i| i.offers.get(&req.offer_id))
        {
            return if o.sender == who.space && o.hash == hash {
                Ok(OfferPosted {
                    created_at_ms: o.created,
                    expires_at_ms: o.expires,
                    replayed: true,
                })
            } else {
                api(409, "offer_id_conflict")
            };
        }
        let (n, capable) = h.depositable(who, peer)?;
        let recipients = match read_offer_header(&req.envelope)? {
            None => Vec::new(),
            Some(head) => {
                let mine = space_bytes(&who.space);
                let theirs = space_bytes(peer);
                let offer = space_bytes(&req.offer_id);
                let good = Some(head.offer_id) == offer
                    && Some(head.sender_space) == mine
                    && Some(head.recipient_space) == theirs;
                if !good {
                    return api(422, "validation_failed");
                }
                if head.recipients.iter().any(|r| !capable.contains(r)) {
                    return Err(with_n(409, "device_set_stale", n));
                }
                head.recipients
            }
        };
        // Blobs: reserved for this link by this sender, complete, attached to nothing.
        let mut total = 0u64;
        for id in &req.blob_ids {
            let Some(b) = h.sender_blob(peer, &who.space, id) else {
                return not_found();
            };
            if (b.data.len() as u64) != b.size {
                return api(409, "blob_incomplete");
            }
            if b.offer.is_some() {
                return api(409, "blob_attached");
            }
            // The message is bounded like an item's payload, and not counted with the files.
            if req.message_blob_id.as_ref() == Some(id) {
                if b.size
                    > crate::format::encrypted_attachment_len(crate::format::MAX_PAYLOAD_LEN as u64)
                {
                    return api(413, "payload_too_large");
                }
            } else {
                total = total.saturating_add(b.size);
            }
        }
        if total > h.limits.max_item_blob_bytes {
            return api(413, "payload_too_large");
        }
        let (ttl, max_pending) = (h.limits.offer_ttl_ms, h.limits.max_pending_offers);
        let inbox = h.inboxes.entry(peer.to_owned()).or_default();
        let pending = inbox
            .offers
            .values()
            .filter(|o| {
                o.sender == who.space && matches!(o.state, OState::Pending | OState::Claimed)
            })
            .count();
        if pending >= max_pending {
            return api(409, "offer_limit");
        }
        inbox.seq += 1;
        let (created, expires) = (who.now, who.now.saturating_add(ttl));
        inbox.offers.insert(
            req.offer_id.clone(),
            Offer {
                sender: who.space.clone(),
                envelope: req.envelope.clone(),
                hash,
                recipients,
                state: OState::Pending,
                created,
                expires,
                claim_device: None,
                lease_until: None,
                claim_started: None,
                closed_at: None,
                item_id: None,
                seq: inbox.seq,
                message_blob: req.message_blob_id.clone(),
            },
        );
        for id in &req.blob_ids {
            if let Some(b) = inbox.blobs.get_mut(id) {
                b.offer = Some(req.offer_id.clone());
            }
        }
        h.ring(peer, &req.offer_id, None);
        Ok(OfferPosted {
            created_at_ms: created,
            expires_at_ms: expires,
            replayed: false,
        })
    }

    pub fn offer_status(
        &self,
        who: &Caller,
        peer: &str,
        offer_id: &str,
    ) -> TResult<SentOfferStatus> {
        let mut h = lock(&self.st);
        h.sweep(who.now);
        h.active_peer(&who.space, peer)?;
        let Some(o) = h
            .inboxes
            .get(peer)
            .and_then(|i| i.offers.get(offer_id))
            .filter(|o| o.sender == who.space)
        else {
            return not_found();
        };
        let state = match o.effective(who.now) {
            OState::Pending | OState::Claimed => SentOfferState::Pending,
            OState::Accepted => SentOfferState::Accepted,
            OState::Withdrawn => SentOfferState::Withdrawn,
            // Refused, expired and any offer dropped by a removal: nothing says which.
            OState::Refused | OState::Expired => SentOfferState::NotAccepted,
        };
        Ok(SentOfferStatus {
            state,
            created_at_ms: o.created,
            expires_at_ms: o.expires,
        })
    }

    pub fn withdraw_offer(&self, who: &Caller, peer: &str, offer_id: &str) -> TResult<()> {
        let mut h = lock(&self.st);
        h.sweep(who.now);
        h.active_peer(&who.space, peer)?;
        let Some(o) = h
            .inboxes
            .get(peer)
            .and_then(|i| i.offers.get(offer_id))
            .filter(|o| o.sender == who.space)
        else {
            return not_found();
        };
        let live = o.live_lease(who.now);
        match o.state {
            OState::Withdrawn => return Ok(()),
            OState::Accepted => return api(409, "offer_closed"),
            _ if live => return api(409, "offer_claimed"),
            OState::Pending | OState::Claimed => {}
            // Refused, expired or dropped: the sender only ever reads "not accepted".
            _ => return Ok(()),
        }
        if let Some(i) = h.inboxes.get_mut(peer) {
            close(i, offer_id, OState::Withdrawn, who.now);
        }
        h.ring(peer, offer_id, None);
        Ok(())
    }

    // --- inbox (§4.15.4) ---

    pub fn inbox(&self, who: &Caller) -> TResult<ContactInbox> {
        let mut h = lock(&self.st);
        h.sweep(who.now);
        let (mut offers, mut closed, mut top) = (Vec::new(), Vec::new(), 0u64);
        if let Some(inbox) = h.inboxes.get(&who.space) {
            let mut rows: Vec<(&String, &Offer)> = inbox.offers.iter().collect();
            rows.sort_by_key(|(_, o)| o.seq);
            for (id, o) in rows {
                if !o.visible_to(who) {
                    continue;
                }
                top = top.max(o.seq);
                match o.effective(who.now) {
                    s @ (OState::Pending | OState::Claimed) => {
                        let mut blobs: Vec<BlobRef> = inbox
                            .blobs
                            .iter()
                            .filter(|(_, b)| b.offer.as_deref() == Some(id.as_str()))
                            .map(|(bid, b)| BlobRef {
                                blob_id: bid.clone(),
                                size: b.size,
                            })
                            .collect();
                        blobs.sort_by(|a, b| a.blob_id.cmp(&b.blob_id));
                        offers.push(InboxOffer {
                            offer_id: id.clone(),
                            sender_space_id: o.sender.clone(),
                            envelope: o.envelope.clone(),
                            envelope_size: o.envelope.len() as u64,
                            blobs,
                            state: if s == OState::Claimed {
                                InboxOfferState::Claimed
                            } else {
                                InboxOfferState::Pending
                            },
                            claimed_by_me: s == OState::Claimed
                                && o.claim_device.as_deref() == Some(who.device.as_str()),
                            created_at_ms: o.created,
                            expires_at_ms: o.expires,
                        });
                    }
                    other => {
                        let outcome = match other {
                            OState::Accepted => ClosedOutcome::Accepted,
                            OState::Refused => ClosedOutcome::Refused,
                            OState::Expired => ClosedOutcome::Expired,
                            _ => ClosedOutcome::Withdrawn,
                        };
                        if o.closed_at.unwrap_or(o.expires) > who.now - CLOSED_WINDOW_MS {
                            closed.push(ClosedOffer {
                                offer_id: id.clone(),
                                outcome,
                            });
                        }
                    }
                }
            }
        }
        Ok(ContactInbox {
            inbox_seq: top,
            offers,
            closed,
        })
    }

    pub fn download(
        &self,
        who: &Caller,
        offer_id: &str,
        blob_id: &str,
        offset: u64,
        len: u64,
    ) -> TResult<Vec<u8>> {
        let mut h = lock(&self.st);
        h.sweep(who.now);
        let Some(inbox) = h.inboxes.get(&who.space) else {
            return not_found();
        };
        let Some(o) = inbox.offers.get(offer_id).filter(|o| o.visible_to(who)) else {
            return not_found();
        };
        let holder =
            o.live_lease(who.now) && o.claim_device.as_deref() == Some(who.device.as_str());
        // The message's blob: any device the offer is sealed to, while it is open.
        let message = matches!(o.effective(who.now), OState::Pending | OState::Claimed)
            && o.message_blob.as_deref() == Some(blob_id);
        if !holder && !message {
            return api(409, "offer_not_claimed");
        }
        let Some(b) = inbox
            .blobs
            .get(blob_id)
            .filter(|b| b.offer.as_deref() == Some(offer_id))
        else {
            return not_found();
        };
        if offset >= b.size {
            return api(416, "range_not_satisfiable");
        }
        let end = (offset + len).min(b.size) as usize;
        Ok(b.data[offset as usize..end].to_vec())
    }

    pub fn claim(&self, who: &Caller, offer_id: &str) -> TResult<i64> {
        let mut h = lock(&self.st);
        h.sweep(who.now);
        let lease = h.limits.lease_ms;
        let Some(inbox) = h.inboxes.get_mut(&who.space) else {
            return not_found();
        };
        let Some(o) = inbox
            .offers
            .get(offer_id)
            .filter(|o| o.visible_to(who))
            .cloned()
        else {
            return not_found();
        };
        match o.effective(who.now) {
            OState::Pending => {}
            OState::Claimed => {
                if o.claim_device.as_deref() != Some(who.device.as_str()) {
                    return api(409, "offer_claimed");
                }
                if o.claim_started.is_some_and(|s| who.now - s >= LEASE_MAX_MS) {
                    return api(409, "offer_claimed");
                }
            }
            _ => return api(409, "offer_closed"),
        }
        let until = who.now.saturating_add(lease);
        let started =
            if o.live_lease(who.now) && o.claim_device.as_deref() == Some(who.device.as_str()) {
                o.claim_started.unwrap_or(who.now)
            } else {
                who.now
            };
        inbox.seq += 1;
        let seq = inbox.seq;
        if let Some(row) = inbox.offers.get_mut(offer_id) {
            row.state = OState::Claimed;
            row.claim_device = Some(who.device.clone());
            row.lease_until = Some(until);
            row.claim_started = Some(started);
            row.seq = seq;
        }
        Ok(until)
    }

    pub fn release(&self, who: &Caller, offer_id: &str) -> TResult<()> {
        let mut h = lock(&self.st);
        h.sweep(who.now);
        let Some(inbox) = h.inboxes.get_mut(&who.space) else {
            return not_found();
        };
        let Some(o) = inbox.offers.get(offer_id).filter(|o| o.visible_to(who)) else {
            return not_found();
        };
        if o.state == OState::Claimed && o.claim_device.as_deref() == Some(who.device.as_str()) {
            inbox.seq += 1;
            let seq = inbox.seq;
            if let Some(row) = inbox.offers.get_mut(offer_id) {
                row.state = OState::Pending;
                row.claim_device = None;
                row.lease_until = None;
                row.claim_started = None;
                row.seq = seq;
            }
        }
        Ok(())
    }

    pub fn commit(&self, who: &Caller, offer_id: &str, item_id: &str) -> TResult<()> {
        let mut h = lock(&self.st);
        h.sweep(who.now);
        let Some(o) = h
            .inboxes
            .get(&who.space)
            .and_then(|i| i.offers.get(offer_id))
            .filter(|o| o.visible_to(who))
            .cloned()
        else {
            return not_found();
        };
        if o.state == OState::Accepted {
            return if o.item_id.as_deref() == Some(item_id) {
                Ok(())
            } else {
                api(409, "offer_closed")
            };
        }
        if !(o.live_lease(who.now) && o.claim_device.as_deref() == Some(who.device.as_str())) {
            return if o.live_lease(who.now) {
                api(409, "offer_claimed")
            } else {
                api(409, "offer_closed")
            };
        }
        // The item must exist in this space, posted by this device: no receipt without a copy.
        let exists = h
            .with_state(&who.space, |s| s.item_posted_by(item_id, &who.device))
            .unwrap_or(false);
        if !exists {
            return api(422, "validation_failed");
        }
        if let Some(i) = h.inboxes.get_mut(&who.space) {
            close(i, offer_id, OState::Accepted, who.now);
            if let Some(row) = i.offers.get_mut(offer_id) {
                row.item_id = Some(item_id.to_owned());
            }
        }
        h.ring(&who.space, offer_id, Some(&who.device));
        Ok(())
    }

    pub fn refuse(&self, who: &Caller, offer_id: &str) -> TResult<()> {
        let mut h = lock(&self.st);
        h.sweep(who.now);
        let Some(o) = h
            .inboxes
            .get(&who.space)
            .and_then(|i| i.offers.get(offer_id))
            .filter(|o| o.visible_to(who))
            .cloned()
        else {
            return not_found();
        };
        match o.effective(who.now) {
            OState::Accepted => return api(409, "offer_closed"),
            OState::Pending => {}
            OState::Claimed if o.claim_device.as_deref() == Some(who.device.as_str()) => {}
            OState::Claimed => return api(409, "offer_claimed"),
            // Already refused, withdrawn or expired: nothing changes, nothing rings.
            _ => return Ok(()),
        }
        if let Some(i) = h.inboxes.get_mut(&who.space) {
            close(i, offer_id, OState::Refused, who.now);
        }
        h.ring(&who.space, offer_id, Some(&who.device));
        Ok(())
    }

    // --- channels (§4.15.1) ---

    pub fn create_channel(&self, who: &Caller) -> TResult<PairingChannel> {
        let mut h = lock(&self.st);
        h.purge_channels(who.now);
        let open = h
            .channels
            .values()
            .filter(|c| {
                c.space == who.space
                    && matches!(c.state, ChannelState::Open | ChannelState::Claimed)
            })
            .count();
        if open >= h.limits.channels_max_open {
            return api(409, "channel_limit");
        }
        // Random in 1..=9999, not used by a channel that exists.
        let id = loop {
            let Ok(random) = crate::crypto::random_array::<4>() else {
                return api(500, "internal");
            };
            let id = (u32::from_le_bytes(random) % 9999 + 1).to_string();
            if !h.channels.contains_key(&id) {
                break id;
            }
        };
        let expires = who.now + h.limits.channel_ttl_ms;
        h.channels.insert(
            id.clone(),
            HubChannel {
                space: who.space.clone(),
                creator: who.device.clone(),
                state: ChannelState::Open,
                expires,
                token: None,
                inviter: Vec::new(),
                joiner: Vec::new(),
                next_index: 1,
            },
        );
        drop(h);
        self.cv.notify_all();
        Ok(PairingChannel {
            channel_id: id,
            state: ChannelState::Open,
            expires_at_ms: expires,
        })
    }

    pub fn claim_channel(&self, now: i64, id: &str) -> TResult<PairingClaim> {
        let mut h = lock(&self.st);
        h.purge_channels(now);
        let ttl = h.limits.channel_ttl_ms;
        let Some(c) = h.channels.get_mut(id) else {
            return not_found();
        };
        let r = match c.state {
            ChannelState::Open => {
                let Ok(random) = crate::crypto::random_array::<24>() else {
                    return api(500, "internal");
                };
                let token = format!("tmc1.{}", B64.encode(random));
                c.state = ChannelState::Claimed;
                c.token = Some(token.clone());
                // One prolongation: the lifetime restarts at the claim.
                c.expires = now + ttl;
                Ok(PairingClaim {
                    pairing_token: token,
                    expires_at_ms: c.expires,
                })
            }
            ChannelState::Claimed => api(409, "channel_claimed"),
            ChannelState::Completed | ChannelState::Closed => api(409, "channel_closed"),
        };
        drop(h);
        self.cv.notify_all();
        r
    }

    pub fn post_message(
        &self,
        now: i64,
        id: &str,
        auth: ChanAuth<'_>,
        body: &[u8],
    ) -> TResult<u64> {
        let mut h = lock(&self.st);
        h.purge_channels(now);
        let side = h.channel_side(id, auth)?;
        let (max_bytes, max_msgs) = (
            h.limits.channel_max_message_bytes,
            h.limits.channel_max_messages,
        );
        if body.is_empty() {
            return api(422, "validation_failed");
        }
        if body.len() > max_bytes {
            return api(413, "payload_too_large");
        }
        let Some(c) = h.channels.get_mut(id) else {
            return not_found();
        };
        if matches!(c.state, ChannelState::Completed | ChannelState::Closed) {
            return api(409, "channel_closed");
        }
        let mine = match side {
            PairingSide::Inviter => &mut c.inviter,
            PairingSide::Joiner => &mut c.joiner,
        };
        if mine.len() >= max_msgs {
            return api(409, "channel_limit");
        }
        let index = c.next_index;
        c.next_index += 1;
        mine.push((index, body.to_vec()));
        drop(h);
        self.cv.notify_all();
        Ok(index)
    }

    pub fn messages(
        &self,
        now: i64,
        id: &str,
        auth: ChanAuth<'_>,
        after: u64,
        wait_secs: u32,
    ) -> TResult<PairingMessages> {
        let mut h = lock(&self.st);
        let cap = Duration::from_millis(h.limits.long_poll_cap_ms.min(u64::from(wait_secs) * 1000));
        let started = Instant::now();
        let mut baseline: Option<ChannelState> = None;
        loop {
            h.purge_channels(now);
            let side = h.channel_side(id, auth)?;
            let Some(c) = h.channels.get(id) else {
                return not_found();
            };
            let (other, other_side) = match side {
                PairingSide::Inviter => (&c.joiner, PairingSide::Joiner),
                PairingSide::Joiner => (&c.inviter, PairingSide::Inviter),
            };
            let messages: Vec<PairingMessage> = other
                .iter()
                .filter(|(index, _)| *index > after)
                .map(|(index, body)| PairingMessage {
                    index: *index,
                    side: other_side,
                    body: body.clone(),
                })
                .collect();
            let (state, expires_at_ms) = (c.state, c.expires);
            let terminated = matches!(state, ChannelState::Completed | ChannelState::Closed);
            let base = *baseline.get_or_insert(state);
            if terminated || !messages.is_empty() || state != base || started.elapsed() >= cap {
                return Ok(PairingMessages {
                    state,
                    expires_at_ms,
                    messages,
                });
            }
            let remaining = cap.saturating_sub(started.elapsed());
            h = self
                .cv
                .wait_timeout(h, remaining)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    pub fn close_channel(&self, now: i64, id: &str, auth: ChanAuth<'_>) -> TResult<()> {
        let mut h = lock(&self.st);
        h.purge_channels(now);
        h.channel_side(id, auth)?;
        if let Some(c) = h.channels.get_mut(id) {
            // Closed: the messages are erased; the channel stays until its deadline.
            c.state = ChannelState::Closed;
            c.inviter.clear();
            c.joiner.clear();
        }
        drop(h);
        self.cv.notify_all();
        Ok(())
    }
}

fn blob_status(id: &str, b: &InboxBlob) -> BlobStatus {
    BlobStatus {
        blob_id: id.to_owned(),
        size: b.size,
        upload_offset: b.data.len() as u64,
        complete: b.data.len() as u64 == b.size,
        attached: b.offer.is_some(),
    }
}

impl Hub {
    /// Runs `f` on the state of a space, if the hub knows it and it is still alive. The hub's lock is
    /// held (hub first, state below it); nothing here ever takes the hub's lock under a state lock.
    fn with_state<R>(&self, space: &str, f: impl FnOnce(&mut State) -> R) -> Option<R> {
        let arc = self.spaces.get(space)?.upgrade()?;
        let mut s = lock(&arc);
        Some(f(&mut s))
    }

    fn live_members(&self, space: &str) -> Vec<(String, Vec<u8>, Vec<u8>)> {
        self.with_state(space, |s| s.live_members())
            .unwrap_or_default()
    }

    fn stored_sets(&self, space: &str) -> TResult<StoredDeviceSets> {
        match self.sets.get(space) {
            Some(v) if !v.is_empty() => Ok(StoredDeviceSets {
                n: v[0].0,
                statements: v.iter().map(|s| s.1.clone()).collect(),
            }),
            _ => not_found(),
        }
    }

    /// `(highest n, statements stored for it, contact-capable devices that are still members)` of a
    /// space: what a deposit to it is judged against.
    fn capable(&self, space: &str) -> (u64, usize, BTreeSet<[u8; 32]>) {
        let Some(stored) = self.sets.get(space) else {
            return (0, 0, BTreeSet::new());
        };
        let members = self.live_members(space);
        let mut capable = BTreeSet::new();
        // Only the first statement of a fork counts, like the relay.
        if let Some(Ok(set)) = stored.first().map(|s| DeviceSet::from_bytes(&s.1)) {
            for e in set.capable() {
                let live = members
                    .iter()
                    .any(|(_, sign, kx)| sign == &e.ed25519 && kx == &e.x25519);
                if live {
                    capable.insert(e.ed25519);
                }
            }
        }
        (stored.first().map_or(0, |s| s.0), stored.len(), capable)
    }

    /// The link is **active**: both halves registered and agreeing on both anchors. Anything else
    /// (never registered, removed by either side, an anchor that differs, an unknown space) is the
    /// same `404` (`§4.15.3`).
    fn active_peer(&self, me: &str, peer: &str) -> TResult<()> {
        let mine = self
            .links
            .get(me)
            .and_then(|l| l.get(peer))
            .filter(|l| l.registered);
        let theirs = self
            .links
            .get(peer)
            .and_then(|l| l.get(me))
            .filter(|l| l.registered);
        match (mine, theirs) {
            (Some(a), Some(b)) if b.own == a.peer && b.peer == a.own => Ok(()),
            _ => not_found(),
        }
    }

    /// An active link, then at least one contact-capable device (`409 recipient_not_capable`), and a
    /// set that is not forked: `(n, capable keys)`.
    fn depositable(&self, who: &Caller, peer: &str) -> TResult<(u64, BTreeSet<[u8; 32]>)> {
        self.active_peer(&who.space, peer)?;
        let (n, statements, capable) = self.capable(peer);
        if statements > 1 {
            return Err(with_n(409, "device_set_conflict", n));
        }
        if capable.is_empty() {
            return api(409, "recipient_not_capable");
        }
        Ok((n, capable))
    }

    fn sender_blob(&self, recipient: &str, sender: &str, id: &str) -> Option<&InboxBlob> {
        self.inboxes
            .get(recipient)?
            .blobs
            .get(id)
            .filter(|b| b.sender == sender)
    }

    /// The limits of `§8.4` for `size` more reserved bytes, in order: unattached, link, sender,
    /// recipient.
    fn check_budget(&self, recipient: &str, sender: &str, size: u64) -> TResult<()> {
        let sum = |filter: &dyn Fn(&str, &InboxBlob) -> bool| -> u64 {
            self.inboxes
                .iter()
                .flat_map(|(space, i)| i.blobs.values().map(move |b| (space.as_str(), b)))
                .filter(|(space, b)| filter(space, b))
                .map(|(_, b)| b.size)
                .sum()
        };
        let l = &self.limits;
        let loose = sum(&|_, b| b.sender == sender && b.offer.is_none());
        if loose.saturating_add(size) > l.unattached_bytes {
            return inbox_full("unattached");
        }
        let link = sum(&|space, b| space == recipient && b.sender == sender);
        if link.saturating_add(size) > l.link_bytes {
            return inbox_full("link");
        }
        let all = sum(&|_, b| b.sender == sender);
        if all.saturating_add(size) > l.sender_bytes {
            return inbox_full("sender");
        }
        let total = sum(&|space, _| space == recipient);
        if total.saturating_add(size) > l.recipient_bytes {
            return inbox_full("recipient");
        }
        Ok(())
    }

    /// Rings the devices an offer concerns except `except`: only contact-capable members of the
    /// latest device set, and, when the offer lists recipients, only those (an empty list is every
    /// capable member, never every member). The doorbell carries the inbox `seq` and nothing else.
    fn ring(&self, space: &str, offer_id: &str, except: Option<&str>) {
        let Some(o) = self.inboxes.get(space).and_then(|i| i.offers.get(offer_id)) else {
            return;
        };
        let (_, _, capable) = self.capable(space);
        let devices: Vec<String> = self
            .live_members(space)
            .into_iter()
            .filter(|(id, _, _)| except != Some(id.as_str()))
            .filter(|(_, sign, _)| {
                <[u8; 32]>::try_from(sign.as_slice()).is_ok_and(|k| capable.contains(&k))
                    && (o.recipients.is_empty()
                        || o.recipients.iter().any(|r| r.as_slice() == sign.as_slice()))
            })
            .map(|(id, _, _)| id)
            .collect();
        let seq = o.seq;
        self.with_state(space, |s| s.ring_inbox(&devices, seq));
    }

    /// What the relay's maintenance does by `now`: leases that ran out make an offer pending again,
    /// offers past their lifetime expire (a live lease finishes first), reservations nobody claimed
    /// are dropped. The recipients are rung for the offers that changed.
    fn sweep(&mut self, now: i64) {
        let ttl = self.limits.reservation_ttl_ms;
        let mut changed: Vec<(String, String)> = Vec::new();
        for (space, inbox) in &mut self.inboxes {
            let ids: Vec<String> = inbox.offers.keys().cloned().collect();
            for id in ids {
                let Some(o) = inbox.offers.get(&id) else {
                    continue;
                };
                let (lapsed, expired) = (
                    o.state == OState::Claimed && o.lease_until.is_some_and(|l| l <= now),
                    o.expires <= now,
                );
                if lapsed {
                    inbox.seq += 1;
                    let seq = inbox.seq;
                    if let Some(o) = inbox.offers.get_mut(&id) {
                        o.state = OState::Pending;
                        o.claim_device = None;
                        o.lease_until = None;
                        o.claim_started = None;
                        o.seq = seq;
                    }
                }
                let pending = inbox
                    .offers
                    .get(&id)
                    .is_some_and(|o| o.state == OState::Pending);
                if pending && expired {
                    close(inbox, &id, OState::Expired, now);
                }
                if lapsed || (pending && expired) {
                    changed.push((space.clone(), id));
                }
            }
            inbox
                .blobs
                .retain(|_, b| b.offer.is_some() || b.last_activity.saturating_add(ttl) > now);
        }
        for (space, id) in changed {
            self.ring(&space, &id, None);
        }
    }

    /// `removed` on a half: the link stops being active **and**, at once, the caller's pending offers
    /// to the peer are withdrawn and the peer's pending offers in the caller's inbox are refused,
    /// their blobs purged (`§4.15.2`). A half that never existed leaves nothing behind.
    fn remove_link(&mut self, who: &Caller, peer: &str, generation: u64) {
        let now = who.now;
        if let Some(l) = self.links.get_mut(&who.space).and_then(|l| l.get_mut(peer)) {
            l.registered = false;
            l.generation = l.generation.max(generation);
        }
        // The peer's pending offers in my inbox: refused. My other devices dismiss the request.
        let mut mine = Vec::new();
        if let Some(inbox) = self.inboxes.get_mut(&who.space) {
            let ids: Vec<String> = inbox
                .offers
                .iter()
                .filter(|(_, o)| o.sender == peer && matches!(o.effective(now), OState::Pending))
                .map(|(id, _)| id.clone())
                .collect();
            for id in ids {
                close(inbox, &id, OState::Refused, now);
                mine.push(id);
            }
            inbox
                .blobs
                .retain(|_, b| !(b.sender == peer && b.offer.is_none()));
        }
        // My pending offers in the peer's inbox: withdrawn.
        let mut theirs = Vec::new();
        if let Some(inbox) = self.inboxes.get_mut(peer) {
            let ids: Vec<String> = inbox
                .offers
                .iter()
                .filter(|(_, o)| {
                    o.sender == who.space && matches!(o.effective(now), OState::Pending)
                })
                .map(|(id, _)| id.clone())
                .collect();
            for id in ids {
                close(inbox, &id, OState::Withdrawn, now);
                theirs.push(id);
            }
            inbox
                .blobs
                .retain(|_, b| !(b.sender == who.space && b.offer.is_none()));
        }
        for id in mine {
            self.ring(&who.space, &id, Some(&who.device));
        }
        for id in theirs {
            self.ring(peer, &id, None);
        }
    }

    fn purge_channels(&mut self, now: i64) {
        self.channels.retain(|_, c| c.expires > now);
    }

    /// Which side the caller of a channel route is, or the answer of the relay (`§4.15.1`, as `§4.6`):
    /// the inviter by its session, only on a channel it created; the other device by the token of
    /// the claim.
    fn channel_side(&self, id: &str, auth: ChanAuth<'_>) -> TResult<PairingSide> {
        let Some(c) = self.channels.get(id) else {
            return not_found();
        };
        match auth {
            ChanAuth::Device(who) => {
                if c.creator == who.device && c.space == who.space {
                    Ok(PairingSide::Inviter)
                } else {
                    not_found()
                }
            }
            ChanAuth::Token(t) => {
                if c.token.as_deref() == Some(t) {
                    Ok(PairingSide::Joiner)
                } else {
                    api(401, "unauthorized")
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "mock_contacts_tests.rs"]
mod tests;
