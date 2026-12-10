//! The contacts half of the relay double, against the cases of `apps/relay/tests/contacts.rs`: the
//! double must answer what the relay answers, because the engine's contact runtime is written and
//! tested against it.

use std::sync::Arc;

use super::*;
use crate::contacts::{DeviceSet, DeviceSetEntry};
use crate::runtime::mock::{MockRelay, MockTransport, MockWake, TestClock};
use crate::{new_space_id, DeviceKeys};

const T0: i64 = 1_793_836_800_000;
const A_ANCHOR: [u8; 32] = [0xa1; 32];
const B_ANCHOR: [u8; 32] = [0xb1; 32];
const SECS: i64 = 1000;

fn id() -> String {
    // A random uuid, in the form of the API.
    new_space_id().unwrap()
}

fn bytes16(s: &str) -> [u8; 16] {
    *uuid::Uuid::parse_str(s).unwrap().as_bytes()
}

struct Dev {
    keys: DeviceKeys,
    id: String,
    t: Arc<MockTransport>,
}

impl Dev {
    fn pk(&self) -> Vec<u8> {
        self.keys.ed_public().to_vec()
    }
}

struct Space {
    id: String,
    relay: MockRelay,
    devs: Vec<Dev>,
}

fn login(t: &MockTransport, keys: &DeviceKeys, device_id: &str, space_id: &str) {
    let c = t.auth_challenge(device_id).unwrap();
    let signature = keys.sign_relay_auth(space_id, &c.challenge).unwrap();
    let grant = t
        .auth_session(&SessionRequest {
            device_id: device_id.to_owned(),
            challenge: c.challenge,
            signature,
            client: ClientInfo {
                format_min: 1,
                format_max: 1,
                app_version: "test".into(),
                platform: "android".into(),
            },
        })
        .unwrap();
    t.set_session_token(Some(grant.token));
}

fn space(clock: &Arc<TestClock>, hub: Option<&Arc<ContactHub>>, devices: usize) -> Space {
    let space_id = id();
    let relay = MockRelay::new(&space_id, clock.clone());
    // Tests move the clock by days: a session must outlive them.
    relay.with(|s| s.session_ttl_ms = 365 * 86_400 * SECS);
    if let Some(hub) = hub {
        relay.join_contact_hub(hub);
    }
    let devs = (0..devices)
        .map(|i| {
            let keys = DeviceKeys::generate().unwrap();
            let device_id = keys.device_id();
            let public = keys.public();
            relay.add_device(DeviceRecord {
                device_id: device_id.clone(),
                name: format!("Device {i}"),
                platform: "android".into(),
                sign_pk: public.ed25519.clone(),
                kx_pk: public.x25519.clone(),
                certificate: Vec::new(),
                issuer_device_id: String::new(),
                joined_seq: 0,
                registered_at_ms: T0,
                last_seen_at_ms: None,
                active: None,
            });
            let t = relay.transport();
            login(&t, &keys, &device_id, &space_id);
            Dev {
                keys,
                id: device_id,
                t,
            }
        })
        .collect();
    Space {
        id: space_id,
        relay,
        devs,
    }
}

/// A statement of `space` signed by `signer` listing `members` with their capability flag.
fn statement(space: &Space, signer: &Dev, n: u64, members: &[(&Dev, u8)]) -> Vec<u8> {
    let entries: Vec<DeviceSetEntry> = members
        .iter()
        .map(|(d, flags)| DeviceSetEntry {
            ed25519: d.keys.ed_public(),
            x25519: d.keys.x_public(),
            flags: *flags,
        })
        .collect();
    DeviceSet::sign(&signer.keys, &bytes16(&space.id), n, 1_000, &entries)
        .unwrap()
        .to_bytes()
        .to_vec()
}

/// A format-1 offer envelope with only the clear header meaningful (the relay reads nothing else).
fn envelope(offer_id: &str, sender: &str, recipient: &str, recipients: &[Vec<u8>]) -> Vec<u8> {
    let mut r: Vec<Vec<u8>> = recipients.to_vec();
    r.sort();
    let mut e = b"TOFR".to_vec();
    e.extend(1u32.to_be_bytes());
    e.extend(bytes16(offer_id));
    e.extend(bytes16(sender));
    e.extend(bytes16(recipient));
    e.push(r.len() as u8);
    for k in &r {
        e.extend(k);
        e.extend([7u8; 104]);
    }
    e.extend([9u8; 24]);
    e.extend([5u8; 300]);
    e
}

fn failure<T: std::fmt::Debug>(r: TResult<T>) -> ContactFailure {
    r.expect_err("the call must fail")
        .contact_failure()
        .unwrap()
}

/// Two spaces of two devices on one relay with contacts on, no link yet.
struct Net {
    hub: Arc<ContactHub>,
    clock: Arc<TestClock>,
    a: Space,
    b: Space,
}

impl Net {
    fn new() -> Self {
        let clock = TestClock::new(T0);
        let hub = ContactHub::new();
        let a = space(&clock, Some(&hub), 2);
        let b = space(&clock, Some(&hub), 2);
        Self { hub, clock, a, b }
    }

    fn half(&self, own: &[u8; 32], peer: &[u8; 32], generation: u64) -> ContactLinkRequest {
        ContactLinkRequest {
            own_anchor: *own,
            peer_anchor: *peer,
            generation,
            state: ContactLinkState::Registered,
        }
    }

    /// Both halves registered, anchors agreeing.
    fn link(&self) {
        self.a.devs[0]
            .t
            .contact_put_link(&self.b.id, &self.half(&A_ANCHOR, &B_ANCHOR, 1))
            .unwrap();
        self.b.devs[0]
            .t
            .contact_put_link(&self.a.id, &self.half(&B_ANCHOR, &A_ANCHOR, 1))
            .unwrap();
    }

    /// B removes the contact (the half becomes a tombstone).
    fn b_removes(&self, generation: u64) {
        let mut r = self.half(&B_ANCHOR, &A_ANCHOR, generation);
        r.state = ContactLinkState::Removed;
        self.b.devs[0].t.contact_put_link(&self.a.id, &r).unwrap();
    }

    /// B publishes a device set at `n` listing both its devices as capable.
    fn publish_b(&self, n: u64) {
        let s = statement(
            &self.b,
            &self.b.devs[0],
            n,
            &[(&self.b.devs[0], 1), (&self.b.devs[1], 1)],
        );
        assert!(self.b.devs[0].t.contact_put_device_set(&s).unwrap().created);
    }

    fn a0(&self) -> &MockTransport {
        &self.a.devs[0].t
    }

    fn b_dev(&self, i: usize) -> &MockTransport {
        &self.b.devs[i].t
    }

    /// Reserves and uploads a blob of `data` from A's first device to B.
    fn deposit_blob(&self, data: &[u8]) -> String {
        let blob = id();
        self.a0()
            .contact_create_blob(&self.b.id, &blob, data.len() as u64)
            .unwrap();
        self.a0()
            .contact_put_blob_part(&self.b.id, &blob, 0, data)
            .unwrap();
        blob
    }

    fn offer_with(&self, recipients: &[Vec<u8>], blobs: &[&str]) -> (String, TResult<OfferPosted>) {
        let offer_id = id();
        let env = envelope(&offer_id, &self.a.id, &self.b.id, recipients);
        let r = self.a0().contact_post_offer(
            &self.b.id,
            &PostOffer {
                offer_id: offer_id.clone(),
                envelope: env,
                blob_ids: blobs.iter().map(|b| (*b).to_owned()).collect(),
                message_blob_id: None,
            },
        );
        (offer_id, r)
    }

    /// An offer sealed to both devices of B.
    fn offer(&self, blobs: &[&str]) -> (String, TResult<OfferPosted>) {
        self.offer_with(&[self.b.devs[0].pk(), self.b.devs[1].pk()], blobs)
    }

    fn sent_state(&self, offer: &str) -> SentOfferState {
        self.a0()
            .contact_offer_status(&self.b.id, offer)
            .unwrap()
            .state
    }

    fn post_item(&self, d: usize) -> String {
        let item_id = id();
        self.b.devs[d]
            .t
            .post_item(&PostItem {
                item_id: item_id.clone(),
                expires_at_ms: T0 + 86_400_000,
                key_epoch: 1,
                envelope: vec![1, 2, 3],
                blob_ids: Vec::new(),
            })
            .unwrap();
        item_id
    }
}

fn rung(w: &MockWake) -> Vec<u64> {
    let mut seqs = Vec::new();
    while let Ok(m) = w.0.try_recv() {
        if let Ok(WakeEvent::Inbox { seq }) = m {
            seqs.push(seq);
        }
    }
    seqs
}

// ---------------------------------------------------------------------------------------------

#[test]
fn a_relay_without_the_feature_answers_every_contact_call_like_an_unknown_path() {
    let clock = TestClock::new(T0);
    let hub = ContactHub::new();
    // One relay never joined a hub, another joined and then lost the feature.
    let plain = space(&clock, None, 1);
    let off = space(&clock, Some(&hub), 1);
    off.relay.with(|s| s.features.retain(|f| f != "contacts"));
    for s in [&plain, &off] {
        let t = &s.devs[0].t;
        assert!(failure(t.contact_links()) == ContactFailure::NotAccepted);
        assert!(failure(t.contact_inbox()) == ContactFailure::NotAccepted);
        assert!(failure(t.contact_own_device_set()) == ContactFailure::NotAccepted);
        assert!(failure(t.contact_create_channel()) == ContactFailure::NotAccepted);
        assert!(!s.relay.with(|s| s.features.iter().any(|f| f == "contacts")));
    }
    // A relay that joined a hub lists the feature.
    let on = space(&clock, Some(&hub), 1);
    assert!(on
        .relay
        .with(|s| s.features.iter().any(|f| f == "contacts")));
    assert!(on.devs[0].t.contact_links().unwrap().is_empty());
    // The default of the trait is the same answer.
    assert!(contacts_unavailable().is_not_accepted());
}

#[test]
fn a_link_is_active_only_when_both_halves_agree_and_nothing_tells_why_not() {
    let n = Net::new();
    let (blob, size) = (id(), 10);
    let never = n.a0().contact_create_blob(&id(), &blob, size).unwrap_err();
    assert_eq!(never.contact_failure(), Some(ContactFailure::NotAccepted));
    // Only A's half.
    n.a0()
        .contact_put_link(&n.b.id, &n.half(&A_ANCHOR, &B_ANCHOR, 1))
        .unwrap();
    let half = n
        .a0()
        .contact_create_blob(&n.b.id, &blob, size)
        .unwrap_err();
    // B's half names another anchor for A: no agreement.
    n.b_dev(0)
        .contact_put_link(&n.a.id, &n.half(&B_ANCHOR, &[0x99; 32], 1))
        .unwrap();
    assert_eq!(
        n.a0()
            .contact_create_blob(&n.b.id, &blob, size)
            .unwrap_err(),
        half
    );
    // Agreement.
    n.b_dev(0)
        .contact_put_link(&n.a.id, &n.half(&B_ANCHOR, &A_ANCHOR, 2))
        .unwrap();
    // Active, but B has published nothing: refused at once, and only now.
    assert_eq!(
        failure(n.a0().contact_create_blob(&n.b.id, &blob, size)),
        ContactFailure::RecipientNotCapable
    );
    n.publish_b(1);
    n.a0().contact_create_blob(&n.b.id, &blob, size).unwrap();
    // All the "no" answers of a sender are the same bytes.
    assert_eq!(never, half);
    // The answer of a removal never says whether the peer registered, removed or exists.
    let halves = n.a0().contact_links().unwrap();
    assert_eq!(halves.len(), 1);
    assert_eq!(halves[0].state, ContactLinkState::Registered);
}

#[test]
fn removed_blocked_and_unknown_give_byte_identical_answers_for_the_sender() {
    let n = Net::new();
    n.link();
    n.publish_b(1);
    let blob = id();
    n.a0().contact_create_blob(&n.b.id, &blob, 10).unwrap();
    n.b_removes(1);
    let unknown_space = id();
    let (offer, other_blob) = (id(), id());
    // Every sender-side call: removed by the recipient, unknown space, space that never registered.
    let calls = |peer: &str| -> Vec<RelayError> {
        vec![
            n.a0().contact_create_blob(peer, &id(), 10).unwrap_err(),
            n.a0().contact_blob_status(peer, &blob).unwrap_err(),
            n.a0()
                .contact_put_blob_part(peer, &blob, 0, &[1])
                .unwrap_err(),
            n.a0().contact_delete_blob(peer, &blob).unwrap_err(),
            n.a0()
                .contact_post_offer(
                    peer,
                    &PostOffer {
                        offer_id: offer.clone(),
                        envelope: vec![1; 40],
                        blob_ids: vec![other_blob.clone()],
                        message_blob_id: None,
                    },
                )
                .unwrap_err(),
            n.a0().contact_offer_status(peer, &offer).unwrap_err(),
            n.a0().contact_withdraw_offer(peer, &offer).unwrap_err(),
            n.a0().contact_device_set(peer).unwrap_err(),
        ]
    };
    let removed = calls(&n.b.id);
    let unknown = calls(&unknown_space);
    assert_eq!(
        removed, unknown,
        "a removal is not told from an unknown space"
    );
    for e in &removed {
        assert_eq!(e, &RelayError::api(404, "not_found"));
        assert!(e.is_not_accepted());
    }
    // A's own half still reads "registered": nothing tells A that B removed it.
    assert_eq!(
        n.a0().contact_links().unwrap()[0].state,
        ContactLinkState::Registered
    );
    // And B cannot bring it back with an old generation, only with a higher one.
    let again = n.half(&B_ANCHOR, &A_ANCHOR, 1);
    assert_eq!(
        failure(n.b_dev(0).contact_put_link(&n.a.id, &again)),
        ContactFailure::LinkConflict
    );
    n.b_dev(0)
        .contact_put_link(&n.a.id, &n.half(&B_ANCHOR, &A_ANCHOR, 2))
        .unwrap();
    n.a0().contact_create_blob(&n.b.id, &id(), 10).unwrap();
}

#[test]
fn one_link_per_peer_anchor_and_per_peer_space_and_never_to_itself() {
    let n = Net::new();
    let t = n.a0();
    t.contact_put_link(&id(), &n.half(&A_ANCHOR, &B_ANCHOR, 1))
        .unwrap();
    assert_eq!(
        failure(t.contact_put_link(&id(), &n.half(&A_ANCHOR, &B_ANCHOR, 1))),
        ContactFailure::LinkConflict
    );
    assert_eq!(
        t.contact_put_link(&n.a.id, &n.half(&A_ANCHOR, &[1; 32], 1))
            .unwrap_err()
            .code(),
        Some("validation_failed")
    );
    assert_eq!(t.contact_links().unwrap().len(), 1);
    // The same peer again with the same anchors is idempotent; other anchors need a higher generation.
    let peer = t.contact_links().unwrap()[0].peer_space_id.clone();
    assert_eq!(
        t.contact_put_link(&peer, &n.half(&A_ANCHOR, &B_ANCHOR, 1))
            .unwrap(),
        ContactLinkState::Registered
    );
    assert_eq!(
        failure(t.contact_put_link(&peer, &n.half(&A_ANCHOR, &[7; 32], 1))),
        ContactFailure::LinkConflict
    );
    t.contact_put_link(&peer, &n.half(&A_ANCHOR, &[7; 32], 2))
        .unwrap();
    // The cap on halves.
    n.hub.set_limits(|l| l.max_links = 2);
    t.contact_put_link(&id(), &n.half(&[2; 32], &[3; 32], 1))
        .unwrap();
    assert_eq!(
        failure(t.contact_put_link(&id(), &n.half(&[4; 32], &[5; 32], 1))),
        ContactFailure::LinkConflict
    );
}

#[test]
fn device_sets_are_the_callers_own_current_members_and_stale_carries_n() {
    let n = Net::new();
    n.link();
    let (d0, d1) = (&n.b.devs[0], &n.b.devs[1]);
    let two = [(d0, 1u8), (d1, 1u8)];
    let put = |signer: &Dev, wire: &[u8]| signer.t.contact_put_device_set(wire);
    let invalid =
        |r: TResult<DeviceSetPut>| assert_eq!(r.unwrap_err().code(), Some("validation_failed"));
    // Signed by the caller, entries are members of the caller's space, the caller's space id.
    invalid(put(d0, &statement(&n.b, d1, 1, &two)));
    invalid(put(
        d0,
        &statement(&n.b, d0, 1, &[(d0, 1), (&n.a.devs[0], 1)]),
    ));
    invalid(put(d0, &statement(&n.a, d0, 1, &two)));
    let mut bad = statement(&n.b, d0, 1, &two);
    *bad.last_mut().unwrap() ^= 1;
    invalid(put(d0, &bad));
    invalid(put(d0, b"not a statement"));
    // New, then the same bytes again.
    let s1 = statement(&n.b, d0, 1, &two);
    assert!(put(d0, &s1).unwrap().created);
    assert!(!put(d0, &s1).unwrap().created);
    // A fork: two statements for n = 2 are both kept and both served, after the chain before them.
    let s2a = statement(&n.b, d0, 2, &two);
    let s2b = statement(&n.b, d1, 2, &two);
    assert!(put(d0, &s2a).unwrap().created);
    assert!(put(d1, &s2b).unwrap().created);
    let got = n.a0().contact_device_set(&n.b.id).unwrap();
    assert_eq!((got.n, got.statements.len()), (2, 3));
    // A third distinct one is refused, an older one is stale and says the stored n.
    let s2c = statement(&n.b, d0, 2, &[(d0, 1), (d1, 0)]);
    assert_eq!(
        failure(put(d0, &s2c)),
        ContactFailure::DeviceSetConflict { n: Some(2) }
    );
    assert_eq!(
        failure(put(d0, &s1)),
        ContactFailure::DeviceSetStale { n: Some(2) }
    );
    // While the set is forked nobody deposits to B; a higher n heals it.
    assert_eq!(
        failure(n.a0().contact_create_blob(&n.b.id, &id(), 5)),
        ContactFailure::DeviceSetConflict { n: Some(2) }
    );
    put(d0, &statement(&n.b, d0, 3, &two)).unwrap();
    n.a0().contact_create_blob(&n.b.id, &id(), 5).unwrap();
    // A revoked member cannot be listed, and a revoked device never counts as capable.
    n.b.relay.set_revoked(&d1.id, true);
    invalid(put(d0, &statement(&n.b, d0, 4, &two)));
}

#[test]
fn a_publisher_reads_back_its_own_stored_set_and_nobody_elses() {
    let n = Net::new();
    let (d0, d1) = (&n.b.devs[0], &n.b.devs[1]);
    // Nothing stored: the same 404 as everything else.
    assert_eq!(
        failure(d0.t.contact_own_device_set()),
        ContactFailure::NotAccepted
    );
    let s1 = statement(&n.b, d0, 1, &[(d0, 1), (d1, 0)]);
    d0.t.contact_put_device_set(&s1).unwrap();
    for d in [d0, d1] {
        let got = d.t.contact_own_device_set().unwrap();
        assert_eq!((got.n, got.statements), (1, vec![s1.clone()]));
    }
    // The other space published nothing, whatever B stored.
    assert_eq!(
        failure(n.a.devs[0].t.contact_own_device_set()),
        ContactFailure::NotAccepted
    );
}

#[test]
fn an_offer_goes_through_claim_and_commit_and_only_then_reads_accepted() {
    let n = Net::new();
    n.link();
    n.publish_b(1);
    let data = vec![3u8; 3000];
    let blob = n.deposit_blob(&data);
    // Reserved and complete, but not an offer yet: B sees nothing.
    assert!(n.b_dev(0).contact_inbox().unwrap().offers.is_empty());
    let (offer, r) = n.offer(&[&blob]);
    assert!(!r.unwrap().replayed);
    // Both devices named in the envelope see it; nothing else does.
    for d in 0..2 {
        let inbox = n.b_dev(d).contact_inbox().unwrap();
        assert_eq!(inbox.offers.len(), 1);
        let o = &inbox.offers[0];
        assert_eq!(
            (o.offer_id.as_str(), o.state),
            (offer.as_str(), InboxOfferState::Pending)
        );
        assert_eq!(
            (o.sender_space_id.as_str(), o.blobs[0].size),
            (n.a.id.as_str(), 3000)
        );
        assert_eq!(o.envelope_size as usize, o.envelope.len());
    }
    assert_eq!(n.sent_state(&offer), SentOfferState::Pending);
    // No byte before the claim.
    assert_eq!(
        failure(n.b_dev(0).contact_download(&offer, &blob, 0, 10)),
        ContactFailure::OfferNotClaimed
    );
    // One device wins.
    let lease = n.b_dev(0).contact_claim(&offer).unwrap();
    assert_eq!(lease, T0 + 900 * SECS);
    assert_eq!(
        failure(n.b_dev(1).contact_claim(&offer)),
        ContactFailure::OfferClaimed
    );
    assert_eq!(
        failure(n.b_dev(1).contact_download(&offer, &blob, 0, 10)),
        ContactFailure::OfferNotClaimed
    );
    // Ranged download of the holder.
    let got = n.b_dev(0).contact_download(&offer, &blob, 0, 3000).unwrap();
    assert_eq!(got, data);
    assert_eq!(
        n.b_dev(0)
            .contact_download(&offer, &blob, 2990, 100)
            .unwrap(),
        data[2990..]
    );
    assert_eq!(
        n.b_dev(0)
            .contact_download(&offer, &blob, 3000, 1)
            .unwrap_err()
            .code(),
        Some("range_not_satisfiable")
    );
    // The sender cannot cut in after the claim; B's other device sees it as claimed.
    assert_eq!(
        failure(n.a0().contact_withdraw_offer(&n.b.id, &offer)),
        ContactFailure::OfferClaimed
    );
    let seen = n.b_dev(1).contact_inbox().unwrap();
    assert_eq!(
        (seen.offers[0].state, seen.offers[0].claimed_by_me),
        (InboxOfferState::Claimed, false)
    );
    assert!(n.b_dev(0).contact_inbox().unwrap().offers[0].claimed_by_me);
    assert_eq!(n.sent_state(&offer), SentOfferState::Pending);
    // A commit needs an item of this device.
    assert_eq!(
        n.b_dev(0).contact_commit(&offer, &id()).unwrap_err().code(),
        Some("validation_failed")
    );
    assert_eq!(
        failure(n.b_dev(1).contact_commit(&offer, &id())),
        ContactFailure::OfferClaimed
    );
    let item = n.post_item(0);
    // An item of another device does not count either.
    let other = n.post_item(1);
    assert_eq!(
        n.b_dev(0)
            .contact_commit(&offer, &other)
            .unwrap_err()
            .code(),
        Some("validation_failed")
    );
    n.b_dev(0).contact_commit(&offer, &item).unwrap();
    n.b_dev(0).contact_commit(&offer, &item).unwrap();
    assert_eq!(
        failure(n.b_dev(0).contact_commit(&offer, &id())),
        ContactFailure::OfferClosed
    );
    assert_eq!(n.sent_state(&offer), SentOfferState::Accepted);
    assert!(
        !n.hub.has_blob(&n.b.id, &blob),
        "the blobs are purged at commit"
    );
    assert_eq!(
        failure(n.a0().contact_withdraw_offer(&n.b.id, &offer)),
        ContactFailure::OfferClosed
    );
    assert_eq!(
        failure(n.b_dev(1).contact_claim(&offer)),
        ContactFailure::OfferClosed
    );
    let closed = n.b_dev(1).contact_inbox().unwrap();
    assert!(closed.offers.is_empty());
    assert_eq!(closed.closed[0].outcome, ClosedOutcome::Accepted);
    // Nothing was written into B's event log: the offer is not an item.
    assert!(n
        .b
        .relay
        .events()
        .iter()
        .filter(|e| matches!(e.data, EventData::Item { .. }))
        .all(|e| matches!(&e.data, EventData::Item { item_id, .. } if *item_id == item || *item_id == other)));
}

#[test]
fn a_lease_that_runs_out_or_is_released_returns_the_offer_to_pending() {
    let n = Net::new();
    n.link();
    n.publish_b(1);
    let blob = n.deposit_blob(&[1u8; 100]);
    let (offer, r) = n.offer(&[&blob]);
    r.unwrap();
    n.b_dev(0).contact_claim(&offer).unwrap();
    assert_eq!(
        failure(n.b_dev(1).contact_claim(&offer)),
        ContactFailure::OfferClaimed
    );
    // The device that claimed gives up.
    n.b_dev(0).contact_release(&offer).unwrap();
    // A release by a device that holds nothing changes nothing.
    n.b_dev(1).contact_release(&offer).unwrap();
    n.b_dev(1).contact_claim(&offer).unwrap();
    // 899 s: still held. 901 s: the lease of device 1 ran out, device 0 can claim.
    n.clock.advance(899 * SECS);
    assert_eq!(
        failure(n.b_dev(0).contact_claim(&offer)),
        ContactFailure::OfferClaimed
    );
    n.clock.advance(2 * SECS);
    let inbox = n.b_dev(0).contact_inbox().unwrap();
    assert_eq!(inbox.offers[0].state, InboxOfferState::Pending);
    // The lapsed holder has no download right any more.
    assert_eq!(
        failure(n.b_dev(1).contact_download(&offer, &blob, 0, 10)),
        ContactFailure::OfferNotClaimed
    );
    // And the sender can withdraw: blobs purged.
    n.a0().contact_withdraw_offer(&n.b.id, &offer).unwrap();
    assert!(!n.hub.has_blob(&n.b.id, &blob));
    assert_eq!(n.sent_state(&offer), SentOfferState::Withdrawn);
    assert_eq!(
        failure(n.b_dev(0).contact_claim(&offer)),
        ContactFailure::OfferClosed
    );
    // A repeated withdrawal is a success.
    n.a0().contact_withdraw_offer(&n.b.id, &offer).unwrap();
}

#[test]
fn a_renewed_lease_is_bounded_to_two_hours() {
    let n = Net::new();
    n.link();
    n.publish_b(1);
    let blob = n.deposit_blob(&[1u8; 10]);
    let (offer, r) = n.offer(&[&blob]);
    r.unwrap();
    // The same device renews every 10 minutes: allowed until two hours after the first claim.
    n.b_dev(0).contact_claim(&offer).unwrap();
    for _ in 0..11 {
        n.clock.advance(600 * SECS);
        n.b_dev(0).contact_claim(&offer).unwrap();
    }
    n.clock.advance(600 * SECS);
    assert_eq!(
        failure(n.b_dev(0).contact_claim(&offer)),
        ContactFailure::OfferClaimed
    );
}

#[test]
fn an_offer_needs_complete_blobs_a_matching_header_and_capable_recipients() {
    let n = Net::new();
    n.link();
    // Before B publishes anything: refused at once.
    let early = n.offer_with(&[n.b.devs[0].pk()], &[&id()]).1;
    assert_eq!(failure(early), ContactFailure::RecipientNotCapable);
    n.publish_b(1);
    // An incomplete blob: the offer is refused and stays invisible, whatever else is in order.
    let blob = id();
    n.a0().contact_create_blob(&n.b.id, &blob, 100).unwrap();
    n.a0()
        .contact_put_blob_part(&n.b.id, &blob, 0, &[1; 40])
        .unwrap();
    assert_eq!(failure(n.offer(&[&blob]).1), ContactFailure::BlobIncomplete);
    assert!(n.b_dev(0).contact_inbox().unwrap().offers.is_empty());
    n.a0()
        .contact_put_blob_part(&n.b.id, &blob, 40, &[1; 60])
        .unwrap();
    // Complete but not offered yet: still invisible.
    assert!(n.b_dev(0).contact_inbox().unwrap().offers.is_empty());
    // Header: another sender space, another recipient space, a device B never listed.
    let post = |env: Vec<u8>, offer: &str, blob: &str| {
        n.a0().contact_post_offer(
            &n.b.id,
            &PostOffer {
                offer_id: offer.to_owned(),
                envelope: env,
                blob_ids: vec![blob.to_owned()],
                message_blob_id: None,
            },
        )
    };
    let oid = id();
    let ok_rec = vec![n.b.devs[0].pk()];
    let code = |r: TResult<OfferPosted>| r.unwrap_err().code().unwrap().to_owned();
    assert_eq!(
        code(post(envelope(&oid, &n.b.id, &n.b.id, &ok_rec), &oid, &blob)),
        "validation_failed"
    );
    assert_eq!(
        code(post(envelope(&oid, &n.a.id, &n.a.id, &ok_rec), &oid, &blob)),
        "validation_failed"
    );
    assert_eq!(
        failure(post(
            envelope(&oid, &n.a.id, &n.b.id, &[n.a.devs[1].pk()]),
            &oid,
            &blob
        )),
        ContactFailure::DeviceSetStale { n: Some(1) }
    );
    assert_eq!(
        code(post(
            envelope(&id(), &n.a.id, &n.b.id, &ok_rec),
            &oid,
            &blob
        )),
        "validation_failed"
    );
    let mut big = envelope(&oid, &n.a.id, &n.b.id, &ok_rec);
    big.extend(vec![0u8; 20_000]);
    assert_eq!(code(post(big, &oid, &blob)), "payload_too_large");
    // Not an offer at all.
    assert_eq!(code(post(vec![0; 100], &oid, &blob)), "validation_failed");
    // A blob of another sender, or none: not found.
    assert_eq!(
        failure(post(envelope(&oid, &n.a.id, &n.b.id, &ok_rec), &oid, &id())),
        ContactFailure::NotAccepted
    );
    // Fine, idempotent, and a different content under the same id is a conflict.
    let good = envelope(&oid, &n.a.id, &n.b.id, &ok_rec);
    assert!(!post(good.clone(), &oid, &blob).unwrap().replayed);
    assert!(post(good, &oid, &blob).unwrap().replayed);
    assert_eq!(
        failure(post(
            envelope(&oid, &n.a.id, &n.b.id, &[n.b.devs[1].pk()]),
            &oid,
            &blob
        )),
        ContactFailure::OfferIdConflict
    );
    // The blob is attached now.
    assert_eq!(
        failure(n.a0().contact_put_blob_part(&n.b.id, &blob, 100, &[1])),
        ContactFailure::BlobAttached
    );
    assert_eq!(
        failure(n.a0().contact_delete_blob(&n.b.id, &blob)),
        ContactFailure::BlobAttached
    );
    // An offer of a format this build does not read is accepted unchecked.
    let blob2 = n.deposit_blob(&[1u8; 5]);
    let mut newer = b"TOFR".to_vec();
    newer.extend(2u32.to_be_bytes());
    newer.extend([0u8; 100]);
    let (oid2, blob2s) = (id(), [blob2]);
    n.a0()
        .contact_post_offer(
            &n.b.id,
            &PostOffer {
                offer_id: oid2.clone(),
                envelope: newer,
                blob_ids: blob2s.to_vec(),
                message_blob_id: None,
            },
        )
        .unwrap();
    assert!(n
        .b_dev(1)
        .contact_inbox()
        .unwrap()
        .offers
        .iter()
        .any(|o| o.offer_id == oid2));
}

/// Parity with the relay (`api-v1.md` §4.15.3): after the link, the idempotence lookup comes before the
/// checks of the recipient's device set.
#[test]
fn a_replayed_post_is_answered_before_the_recipients_device_set_is_judged() {
    let n = Net::new();
    n.link();
    n.publish_b(1);
    let blob = n.deposit_blob(&[7u8; 64]);
    let blob2 = n.deposit_blob(&[8u8; 64]);
    let oid = id();
    let env = envelope(
        &oid,
        &n.a.id,
        &n.b.id,
        &[n.b.devs[0].pk(), n.b.devs[1].pk()],
    );
    let post = |env: Vec<u8>| {
        n.a0().contact_post_offer(
            &n.b.id,
            &PostOffer {
                offer_id: oid.clone(),
                envelope: env,
                blob_ids: vec![blob.clone()],
                message_blob_id: None,
            },
        )
    };
    let first = post(env.clone()).unwrap();
    assert!(!first.replayed);
    // B now lists no capable device at all.
    let s = statement(
        &n.b,
        &n.b.devs[0],
        2,
        &[(&n.b.devs[0], 0), (&n.b.devs[1], 0)],
    );
    assert!(n.b.devs[0].t.contact_put_device_set(&s).unwrap().created);
    let again = post(env.clone()).unwrap();
    assert!(again.replayed);
    assert_eq!(again.created_at_ms, first.created_at_ms);
    assert_eq!(again.expires_at_ms, first.expires_at_ms);
    let other = envelope(&oid, &n.a.id, &n.b.id, &[n.b.devs[0].pk()]);
    assert_eq!(failure(post(other)), ContactFailure::OfferIdConflict);
    assert_eq!(
        failure(n.offer(&[&blob2]).1),
        ContactFailure::RecipientNotCapable
    );
    // An inactive link is the one `404`, replay or not.
    n.b_removes(1);
    assert_eq!(failure(post(env)), ContactFailure::NotAccepted);
}

#[test]
fn pending_offers_are_capped_per_link() {
    let n = Net::new();
    n.link();
    n.publish_b(1);
    for _ in 0..5 {
        let blob = n.deposit_blob(&[1u8; 5]);
        n.offer(&[&blob]).1.unwrap();
    }
    let blob = n.deposit_blob(&[1u8; 5]);
    assert_eq!(failure(n.offer(&[&blob]).1), ContactFailure::OfferLimit);
}

#[test]
fn the_inbox_budget_counts_reservations_and_says_which_scope_is_full() {
    let scope = |tweak: fn(&mut HubLimits), sizes: &[u64]| -> Option<String> {
        let n = Net::new();
        n.link();
        n.publish_b(1);
        n.hub.set_limits(tweak);
        for size in sizes {
            if let Err(e) = n.a0().contact_create_blob(&n.b.id, &id(), *size) {
                return match e.contact_failure().unwrap() {
                    ContactFailure::InboxFull { scope } => scope,
                    other => panic!("{other:?}"),
                };
            }
        }
        None
    };
    // A reservation counts before a single byte arrives.
    assert_eq!(
        scope(|l| l.unattached_bytes = 50, &[60]).as_deref(),
        Some("unattached")
    );
    assert_eq!(
        scope(|l| l.link_bytes = 100, &[60, 60]).as_deref(),
        Some("link")
    );
    assert_eq!(
        scope(|l| l.sender_bytes = 100, &[60, 60]).as_deref(),
        Some("sender")
    );
    assert_eq!(
        scope(|l| l.recipient_bytes = 100, &[60, 60]).as_deref(),
        Some("recipient")
    );
    assert_eq!(scope(|_| {}, &[60, 60]), None);
    // The refusal is a 507 and names a scope, never a figure.
    let n = Net::new();
    n.link();
    n.publish_b(1);
    n.hub.set_limits(|l| l.link_bytes = 10);
    let e = n.a0().contact_create_blob(&n.b.id, &id(), 11).unwrap_err();
    assert_eq!(e.code(), Some("inbox_full"));
    assert!(matches!(&e, RelayError::Api(p) if p.status == 507));
    // The budget is freed by a delete, and an idempotent re-reservation costs nothing.
    let blob = id();
    n.a0().contact_create_blob(&n.b.id, &blob, 10).unwrap();
    n.a0().contact_create_blob(&n.b.id, &blob, 10).unwrap();
    assert_eq!(
        failure(n.a0().contact_create_blob(&n.b.id, &blob, 9)),
        ContactFailure::BlobIdConflict
    );
    // A wrong offset says where the relay's copy ends; a complete blob refuses more parts.
    assert_eq!(
        failure(n.a0().contact_put_blob_part(&n.b.id, &blob, 4, &[1])),
        ContactFailure::UploadOffsetMismatch {
            upload_offset: Some(0)
        }
    );
    n.a0()
        .contact_put_blob_part(&n.b.id, &blob, 0, &[1; 10])
        .unwrap();
    assert_eq!(
        failure(n.a0().contact_put_blob_part(&n.b.id, &blob, 10, &[1])),
        ContactFailure::BlobAttached
    );
    assert!(n.a0().contact_blob_status(&n.b.id, &blob).unwrap().complete);
    assert!(n.a0().contact_create_blob(&n.b.id, &id(), 1).is_err());
    n.a0().contact_delete_blob(&n.b.id, &blob).unwrap();
    n.a0().contact_create_blob(&n.b.id, &id(), 10).unwrap();
}

#[test]
fn a_reservation_nobody_claimed_is_swept_and_a_blob_of_an_offer_is_not() {
    let n = Net::new();
    n.link();
    n.publish_b(1);
    let loose = id();
    n.a0().contact_create_blob(&n.b.id, &loose, 10).unwrap();
    let blob = n.deposit_blob(&[1u8; 10]);
    let (_offer, r) = n.offer(&[&blob]);
    r.unwrap();
    n.clock.advance(3_601 * SECS);
    assert_eq!(
        failure(n.a0().contact_blob_status(&n.b.id, &loose)),
        ContactFailure::NotAccepted
    );
    assert!(n.hub.has_blob(&n.b.id, &blob));
    assert_eq!(n.hub.blob_count(&n.b.id), 1);
}

#[test]
fn an_offer_expires_after_its_lifetime_and_the_sender_reads_not_accepted() {
    let n = Net::new();
    n.link();
    n.publish_b(1);
    let blob = n.deposit_blob(&[1u8; 10]);
    let (offer, r) = n.offer(&[&blob]);
    let posted = r.unwrap();
    assert_eq!(posted.expires_at_ms, T0 + 7 * 86_400 * SECS);
    n.clock.advance(7 * 86_400 * SECS + 1);
    assert_eq!(n.sent_state(&offer), SentOfferState::NotAccepted);
    let inbox = n.b_dev(0).contact_inbox().unwrap();
    assert!(inbox.offers.is_empty());
    assert_eq!(inbox.closed[0].outcome, ClosedOutcome::Expired);
    assert!(!n.hub.has_blob(&n.b.id, &blob));
    assert_eq!(
        failure(n.b_dev(0).contact_claim(&offer)),
        ContactFailure::OfferClosed
    );
    // The closed rows are listed for 48 hours.
    n.clock.advance(49 * 3_600 * SECS);
    assert!(n.b_dev(0).contact_inbox().unwrap().closed.is_empty());
}

#[test]
fn a_live_lease_finishes_before_the_offer_expires() {
    let n = Net::new();
    n.link();
    n.publish_b(1);
    let blob = n.deposit_blob(&[1u8; 10]);
    let (offer, r) = n.offer(&[&blob]);
    r.unwrap();
    n.clock.advance(7 * 86_400 * SECS - 60 * SECS);
    n.b_dev(0).contact_claim(&offer).unwrap();
    n.clock.advance(120 * SECS);
    // Past its lifetime, but the holder is still importing.
    assert_eq!(n.hub.offer_state(&n.b.id, &offer), Some("claimed"));
    assert!(n.b_dev(0).contact_download(&offer, &blob, 0, 10).is_ok());
    n.clock.advance(900 * SECS);
    assert_eq!(n.sent_state(&offer), SentOfferState::NotAccepted);
}

#[test]
fn refusing_withdrawing_and_removing_the_contact() {
    let n = Net::new();
    n.link();
    n.publish_b(1);
    let blob = n.deposit_blob(&[1u8; 10]);
    let (offer, r) = n.offer(&[&blob]);
    r.unwrap();
    // The recipient refuses: the sender reads "not accepted", the blobs are gone, a repeat is fine.
    n.b_dev(1).contact_refuse(&offer).unwrap();
    n.b_dev(1).contact_refuse(&offer).unwrap();
    assert_eq!(n.sent_state(&offer), SentOfferState::NotAccepted);
    assert!(!n.hub.has_blob(&n.b.id, &blob));
    assert_eq!(n.hub.offer_state(&n.b.id, &offer), Some("refused"));
    // A closed row keeps no envelope: it only serves idempotence.
    assert_eq!(n.hub.envelope_of(&n.b.id, &offer), Some(Vec::new()));
    // Another device's live lease blocks a refusal.
    let blob2 = n.deposit_blob(&[1u8; 10]);
    let (offer2, r) = n.offer(&[&blob2]);
    r.unwrap();
    n.b_dev(0).contact_claim(&offer2).unwrap();
    assert_eq!(
        failure(n.b_dev(1).contact_refuse(&offer2)),
        ContactFailure::OfferClaimed
    );
    n.b_dev(0).contact_refuse(&offer2).unwrap();
    // Removing the contact refuses what the peer deposited and withdraws what the caller deposited,
    // blobs of both purged, loose reservations too.
    let blob3 = n.deposit_blob(&[1u8; 10]);
    let (offer3, r) = n.offer(&[&blob3]);
    r.unwrap();
    let loose = id();
    n.a0().contact_create_blob(&n.b.id, &loose, 10).unwrap();
    n.b_removes(2);
    assert_eq!(n.hub.offer_state(&n.b.id, &offer3), Some("refused"));
    assert_eq!(n.hub.blob_count(&n.b.id), 0);
    // And the other way round: A removes after B's half is revived.
    n.b_dev(0)
        .contact_put_link(&n.a.id, &n.half(&B_ANCHOR, &A_ANCHOR, 3))
        .unwrap();
    let blob4 = n.deposit_blob(&[1u8; 10]);
    let (offer4, r) = n.offer(&[&blob4]);
    r.unwrap();
    let mut gone = n.half(&A_ANCHOR, &B_ANCHOR, 2);
    gone.state = ContactLinkState::Removed;
    n.a0().contact_put_link(&n.b.id, &gone).unwrap();
    assert_eq!(n.hub.offer_state(&n.b.id, &offer4), Some("withdrawn"));
    assert_eq!(n.hub.blob_count(&n.b.id), 0);
    assert_eq!(
        failure(n.a0().contact_offer_status(&n.b.id, &offer4)),
        ContactFailure::NotAccepted
    );
}

#[test]
fn a_deposit_needs_a_live_session_of_the_senders_space() {
    let n = Net::new();
    n.link();
    n.publish_b(1);
    let blob = id();
    let t = &n.a.devs[1].t;
    // No session at all.
    t.set_session_token(None);
    assert_eq!(
        t.contact_create_blob(&n.b.id, &blob, 5).unwrap_err().code(),
        Some("unauthorized")
    );
    // A session that expired.
    let first = &n.a.devs[0].t;
    first.contact_create_blob(&n.b.id, &blob, 5).unwrap();
    n.a.relay.expire_sessions();
    assert_eq!(
        first
            .contact_put_blob_part(&n.b.id, &blob, 0, &[1; 5])
            .unwrap_err()
            .code(),
        Some("unauthorized")
    );
    assert_eq!(
        first.contact_inbox().unwrap_err().code(),
        Some("unauthorized")
    );
    // A revoked device is cut at once, mid-upload.
    login(first, &n.a.devs[0].keys, &n.a.devs[0].id, &n.a.id);
    first
        .contact_put_blob_part(&n.b.id, &blob, 0, &[1; 2])
        .unwrap();
    n.a.relay.set_revoked(&n.a.devs[0].id, true);
    assert_eq!(
        first
            .contact_put_blob_part(&n.b.id, &blob, 2, &[1; 3])
            .unwrap_err()
            .code(),
        Some("revoked")
    );
    // The faults of the double apply to the contact calls like to every other.
    login(t, &n.a.devs[1].keys, &n.a.devs[1].id, &n.a.id);
    n.a.relay
        .fail_next("contact_create_blob", RelayError::api(503, "unavailable"));
    assert_eq!(
        t.contact_create_blob(&n.b.id, &id(), 5).unwrap_err().code(),
        Some("unavailable")
    );
    t.contact_create_blob(&n.b.id, &id(), 5).unwrap();
}

#[test]
fn a_revoked_device_of_the_recipient_is_no_longer_a_recipient() {
    let n = Net::new();
    n.link();
    n.publish_b(1);
    let blob = n.deposit_blob(&[1u8; 10]);
    // B's second device is revoked while the published set still lists it.
    n.b.relay.set_revoked(&n.b.devs[1].id, true);
    assert_eq!(
        failure(n.offer(&[&blob]).1),
        ContactFailure::DeviceSetStale { n: Some(1) }
    );
    // An offer sealed to the remaining one is fine.
    n.offer_with(&[n.b.devs[0].pk()], &[&blob]).1.unwrap();
    // If every capable device is gone the sender is refused at once.
    n.b.relay.set_revoked(&n.b.devs[0].id, true);
    assert_eq!(
        failure(n.a0().contact_create_blob(&n.b.id, &id(), 5)),
        ContactFailure::RecipientNotCapable
    );
}

#[test]
fn the_doorbell_rings_the_devices_an_offer_is_sealed_to_and_carries_a_counter_only() {
    let n = Net::new();
    n.link();
    // B's device 1 is not contact-capable.
    let s = statement(
        &n.b,
        &n.b.devs[0],
        1,
        &[(&n.b.devs[0], 1), (&n.b.devs[1], 0)],
    );
    n.b_dev(0).contact_put_device_set(&s).unwrap();
    let (b0, b1, a0) = (
        n.b.relay.wake_source(&n.b.devs[0].id),
        n.b.relay.wake_source(&n.b.devs[1].id),
        n.a.relay.wake_source(&n.a.devs[0].id),
    );
    let blob = n.deposit_blob(&[1u8; 10]);
    let (offer, r) = n.offer_with(&[n.b.devs[0].pk()], &[&blob]);
    r.unwrap();
    let seq = n.hub.inbox_seq(&n.b.id);
    assert_eq!(rung(&b0), vec![seq]);
    assert!(
        rung(&b1).is_empty(),
        "a device that cannot receive is not rung"
    );
    assert!(rung(&a0).is_empty(), "a sender is never rung");
    // An offer of a format this build does not read concerns every capable member, never every member.
    let blob2 = n.deposit_blob(&[1u8; 10]);
    let mut newer = b"TOFR".to_vec();
    newer.extend(2u32.to_be_bytes());
    newer.extend([0u8; 100]);
    n.a0()
        .contact_post_offer(
            &n.b.id,
            &PostOffer {
                offer_id: id(),
                envelope: newer,
                blob_ids: vec![blob2],
                message_blob_id: None,
            },
        )
        .unwrap();
    assert_eq!(rung(&b0).len(), 1);
    assert!(rung(&b1).is_empty());
    // A device that refuses does not ring itself; a change of state rings the others.
    n.publish_b(2);
    let blob3 = n.deposit_blob(&[1u8; 10]);
    let (offer3, r) = n.offer(&[&blob3]);
    r.unwrap();
    assert_eq!(rung(&b0).len(), 1);
    assert_eq!(rung(&b1).len(), 1);
    n.b_dev(0).contact_refuse(&offer3).unwrap();
    assert!(rung(&b0).is_empty());
    assert_eq!(rung(&b1).len(), 1);
    // A repeat changes nothing and rings nobody.
    n.b_dev(0).contact_refuse(&offer3).unwrap();
    assert!(rung(&b1).is_empty());
    // A withdrawal by the sender rings the recipient's devices.
    n.a0().contact_withdraw_offer(&n.b.id, &offer).unwrap();
    assert_eq!(rung(&b0).len(), 1);
    // An offer that expires rings.
    let blob4 = n.deposit_blob(&[1u8; 10]);
    let (_o4, r) = n.offer(&[&blob4]);
    r.unwrap();
    rung(&b0);
    rung(&b1);
    n.clock.advance(8 * 86_400 * SECS);
    n.hub.maintenance(T0 + 8 * 86_400 * SECS);
    assert_eq!(rung(&b0).len(), 2);
}

#[test]
fn a_wake_source_tells_the_log_from_the_inbox() {
    let n = Net::new();
    n.link();
    n.publish_b(1);
    let doorbell = n.b.relay.wake_source(&n.b.devs[1].id);
    let blob = n.deposit_blob(&[1u8; 10]);
    n.offer(&[&blob]).1.unwrap();
    let mut source = doorbell;
    // `next` is the log only: the inbox message is dropped there and reported by `next_event`.
    assert_eq!(source.next().unwrap(), None);
    let blob2 = n.deposit_blob(&[1u8; 10]);
    n.offer(&[&blob2]).1.unwrap();
    assert_eq!(
        source.next_event().unwrap(),
        Some(WakeEvent::Inbox {
            seq: n.hub.inbox_seq(&n.b.id)
        })
    );
}

#[test]
fn contact_channels_are_a_separate_mailbox_a_device_of_another_space_can_join() {
    let n = Net::new();
    let inviter = n.a0();
    let ch = inviter.contact_create_channel().unwrap();
    assert_eq!(ch.state, ChannelState::Open);
    assert!(ch.channel_id.parse::<u16>().is_ok());
    // A device of another space joins without any credential (the joiner path).
    let joiner = &n.b.devs[0].t;
    let claim = joiner.contact_claim_channel(&ch.channel_id).unwrap();
    assert_eq!(
        failure(joiner.contact_claim_channel(&ch.channel_id)),
        ContactFailure::Other {
            status: 409,
            code: "channel_claimed".into()
        }
    );
    // The frames go both ways, side by side, in one index.
    let token = claim.pairing_token.clone();
    let join = PairingAuth::Joiner(&token);
    assert_eq!(
        inviter
            .contact_post_message(&ch.channel_id, PairingAuth::Inviter, b"hello")
            .unwrap(),
        1
    );
    assert_eq!(
        joiner
            .contact_post_message(&ch.channel_id, join, b"world")
            .unwrap(),
        2
    );
    let got = joiner.contact_messages(&ch.channel_id, join, 0, 0).unwrap();
    assert_eq!(got.state, ChannelState::Claimed);
    assert_eq!(got.messages.len(), 1);
    assert_eq!(
        (got.messages[0].index, got.messages[0].side),
        (1, PairingSide::Inviter)
    );
    assert_eq!(got.messages[0].body, b"hello");
    let got = inviter
        .contact_messages(&ch.channel_id, PairingAuth::Inviter, 0, 25)
        .unwrap();
    assert_eq!(got.messages[0].body, b"world");
    assert!(inviter
        .contact_messages(&ch.channel_id, PairingAuth::Inviter, 2, 25)
        .unwrap()
        .messages
        .is_empty());
    // Not the inviter, not the token: nothing.
    assert_eq!(
        failure(
            n.a.devs[1]
                .t
                .contact_post_message(&ch.channel_id, PairingAuth::Inviter, b"x")
        ),
        ContactFailure::NotAccepted
    );
    assert_eq!(
        joiner
            .contact_post_message(&ch.channel_id, PairingAuth::Joiner("tmc1.forged"), b"x")
            .unwrap_err()
            .code(),
        Some("unauthorized")
    );
    // A pairing channel and a contact channel are two pools: the pairing routes do not see it.
    assert_eq!(
        failure(inviter.pairing_messages(&ch.channel_id, PairingAuth::Inviter, 0, 0)),
        ContactFailure::NotAccepted
    );
    // Close erases the messages; the deadline is 120 s.
    inviter
        .contact_close_channel(&ch.channel_id, PairingAuth::Inviter)
        .unwrap();
    let after = inviter
        .contact_messages(&ch.channel_id, PairingAuth::Inviter, 0, 0)
        .unwrap();
    assert_eq!(
        (after.state, after.messages.len()),
        (ChannelState::Closed, 0)
    );
    n.clock.advance(121 * SECS);
    assert_eq!(
        failure(inviter.contact_messages(&ch.channel_id, PairingAuth::Inviter, 0, 0)),
        ContactFailure::NotAccepted
    );
}

#[test]
fn contact_channels_have_their_own_open_limit_and_message_limits() {
    let n = Net::new();
    let t = n.a0();
    let c1 = t.contact_create_channel().unwrap();
    t.contact_create_channel().unwrap();
    assert_eq!(
        t.contact_create_channel().unwrap_err().code(),
        Some("channel_limit")
    );
    // Another space has its own budget of open channels.
    n.b_dev(0).contact_create_channel().unwrap();
    // The pairing pool is separate: pairing channels are not counted.
    t.create_pairing_channel().unwrap();
    // 8 messages per side, 8 192 bytes each, never empty.
    for _ in 0..8 {
        t.contact_post_message(&c1.channel_id, PairingAuth::Inviter, b"x")
            .unwrap();
    }
    assert_eq!(
        t.contact_post_message(&c1.channel_id, PairingAuth::Inviter, b"x")
            .unwrap_err()
            .code(),
        Some("channel_limit")
    );
    assert_eq!(
        t.contact_post_message(&c1.channel_id, PairingAuth::Inviter, &[])
            .unwrap_err()
            .code(),
        Some("validation_failed")
    );
    assert_eq!(
        t.contact_post_message(&c1.channel_id, PairingAuth::Inviter, &vec![0; 8193])
            .unwrap_err()
            .code(),
        Some("payload_too_large")
    );
}
