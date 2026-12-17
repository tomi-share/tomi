//! The contacts runtime against the relay double: two or three spaces on one [`ContactHub`], each
//! with one or more devices, each device an [`Engine`] on its own SQLite file.
//!
//! Placeholder people: Alex (`A`, the inviter unless stated) and Léa (`B`).

use std::sync::Arc;

use super::*;
use crate::contacts::{
    DeviceSet, DeviceSetEntry, LinkDevice, LinkRecord, LinkState, LinkStatement, OfferState,
    OutgoingOffer, OutgoingOfferRecord, VerificationLevel, FLAG_CONTACT_CAPABLE,
};
use crate::pairing::contact::{ContactPrompt, VerificationMode};
use crate::pin::ItemStateKind;
use crate::runtime::engine::{Engine, EngineConfig, Provision};
use crate::runtime::mock::{MockRelay, TestClock};
use crate::runtime::mock_contacts::ContactHub;
use crate::runtime::store::{OutgoingBlob, OutgoingOfferRow, Store};
use crate::runtime::transport::*;
use crate::{new_space_id, DeviceKeys, DevicePublic, SpaceKey, TrustStore};

#[cfg(feature = "ffi")]
mod ffi;
mod hidden;
mod inbox;
mod offers;

const T0: i64 = 1_793_836_800_000;
const IN_PERSON: VerificationMode = VerificationLevel::InPerson;
const REMOTE: VerificationMode = VerificationLevel::Remote;

// ---------------------------------------------------------------------------------------------
// The world: people with devices, on one relay
// ---------------------------------------------------------------------------------------------

struct Node {
    engine: Arc<Engine>,
    seed: Vec<u8>,
    x: Vec<u8>,
    public: DevicePublic,
    id: String,
    _dir: tempfile::TempDir,
}

impl Node {
    fn keys(&self) -> DeviceKeys {
        DeviceKeys::from_secrets(&self.seed, &self.x).unwrap()
    }

    fn ed(&self) -> [u8; 32] {
        self.keys().ed_public()
    }
}

struct Person {
    space_id: String,
    relay: MockRelay,
    clock: Arc<TestClock>,
    space_key: Vec<u8>,
    nodes: Vec<Node>,
    /// What the person presents themselves as, set on every device by [`Person::warm`].
    name: String,
}

impl Person {
    /// A person with `devices` devices that all know each other and are registered at the relay. On
    /// the relay of `hub` when there is one, else on a relay without contacts.
    fn new(clock: &Arc<TestClock>, hub: Option<&Arc<ContactHub>>, devices: usize) -> Self {
        let space_id = new_space_id().unwrap();
        let relay = MockRelay::new(&space_id, clock.clone());
        relay.with(|s| s.session_ttl_ms = 365 * 86_400_000);
        if let Some(hub) = hub {
            relay.join_contact_hub(hub);
        }
        let mut person = Self {
            space_id,
            relay,
            clock: clock.clone(),
            space_key: SpaceKey::generate(1).unwrap().to_bytes().to_vec(),
            nodes: Vec::new(),
            name: "Someone".into(),
        };
        let keys: Vec<DeviceKeys> = (0..devices)
            .map(|_| DeviceKeys::generate().unwrap())
            .collect();
        let publics: Vec<DevicePublic> = keys.iter().map(DeviceKeys::public).collect();
        for k in &keys {
            person.add_node(k, &publics);
        }
        person
    }

    fn add_node(&mut self, k: &DeviceKeys, known: &[DevicePublic]) {
        let mut trust = TrustStore::new(&self.space_id, &k.public(), 1).unwrap();
        for p in known {
            if p.ed25519 != k.public().ed25519 {
                trust.add_verified_peer(p).unwrap();
            }
        }
        let issuer = self.nodes.first();
        let cert = match issuer {
            Some(n) => n
                .keys()
                .sign_device_cert(&self.space_id, &k.public(), T0 as u64),
            None => k.sign_device_cert(&self.space_id, &k.public(), T0 as u64),
        }
        .unwrap()
        .to_bytes()
        .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(
            &dir.path().join("tomi.db"),
            &dir.path().join("files"),
            &[9u8; 32],
        )
        .unwrap();
        let engine = Engine::open(
            EngineConfig {
                platform: "android".into(),
                ..EngineConfig::default()
            },
            store,
            self.relay.transport(),
            self.clock.clone(),
        )
        .unwrap();
        let (seed, x) = (k.ed25519_seed(), k.x25519_secret());
        engine
            .provision(Provision {
                keys: DeviceKeys::from_secrets(&seed, &x).unwrap(),
                trust,
                space_key: SpaceKey::from_bytes(1, &self.space_key).unwrap(),
                device_name: format!("Device {}", self.nodes.len()),
            })
            .unwrap();
        engine.set_offers_capable(true);
        let public = k.public();
        let id = k.device_id();
        self.relay.add_device(DeviceRecord {
            device_id: id.clone(),
            name: format!("Device {}", self.nodes.len()),
            platform: "android".into(),
            sign_pk: public.ed25519.clone(),
            kx_pk: public.x25519.clone(),
            certificate: cert,
            issuer_device_id: issuer.map_or_else(|| id.clone(), |n| n.id.clone()),
            joined_seq: 0,
            registered_at_ms: T0,
            last_seen_at_ms: None,
            active: Some(false),
        });
        self.nodes.push(Node {
            engine: Arc::new(engine),
            seed,
            x,
            public,
            id,
            _dir: dir,
        });
    }

    /// A new device joins the space later: every device learns it, as after a pairing.
    fn add_device(&mut self) -> usize {
        let keys = DeviceKeys::generate().unwrap();
        let mut known: Vec<DevicePublic> = self.nodes.iter().map(|n| n.public.clone()).collect();
        known.push(keys.public());
        for n in &self.nodes {
            let public = keys.public();
            n.engine
                .with_crypto(|c, db, _| {
                    c.trust.add_verified_peer(&public)?;
                    Engine::persist_crypto(c, db)
                })
                .unwrap();
        }
        self.add_node(&keys, &known);
        let i = self.nodes.len() - 1;
        self.ready(i);
        i
    }

    fn e(&self, i: usize) -> &Arc<Engine> {
        &self.nodes[i].engine
    }

    /// The relay answers (a session is open: what `contacts_available` reads) and the device has a
    /// name to present.
    fn ready(&self, i: usize) {
        self.e(i).sync().unwrap();
        self.e(i).set_presented_name(&self.name).unwrap();
    }

    fn warm(&self) {
        for i in 0..self.nodes.len() {
            self.ready(i);
        }
    }
}

fn world(devices_a: usize, devices_b: usize) -> (Arc<TestClock>, Person, Person) {
    let clock = TestClock::new(T0);
    let hub = ContactHub::new();
    let mut a = Person::new(&clock, Some(&hub), devices_a);
    let mut b = Person::new(&clock, Some(&hub), devices_b);
    a.name = "Alex".into();
    b.name = "Léa".into();
    a.warm();
    b.warm();
    (clock, a, b)
}

// ---------------------------------------------------------------------------------------------
// Driving two exchanges on one thread
// ---------------------------------------------------------------------------------------------

type Ex = Arc<ContactExchange>;

fn invite_join(
    a: &Arc<Engine>,
    b: &Arc<Engine>,
    mode_a: VerificationMode,
    mode_b: VerificationMode,
) -> (Ex, Ex) {
    let inviter = a.start_contact_invite(mode_a).unwrap();
    let code = inviter.code().unwrap();
    let joiner = b.join_contact(&code, mode_b).unwrap();
    (inviter, joiner)
}

/// Polls both until `done(a, b)`.
fn pump(a: &Ex, b: &Ex, done: impl Fn(&Ex, &Ex) -> bool) -> Result<()> {
    for _ in 0..60 {
        if done(a, b) {
            return Ok(());
        }
        a.poll(0)?;
        b.poll(0)?;
    }
    panic!(
        "the exchange did not progress: {:?} / {:?}",
        a.phase(),
        b.phase()
    );
}

fn to_prompts(a: &Ex, b: &Ex) -> (ContactPrompt, ContactPrompt) {
    pump(a, b, |a, b| a.prompt().is_some() && b.prompt().is_some()).unwrap();
    (a.prompt().unwrap(), b.prompt().unwrap())
}

fn confirm_both(a: &Ex, b: &Ex, full: bool) -> (ContactView, ContactView) {
    for x in [a, b] {
        x.confirm(ContactConfirm {
            petname: None,
            full_code_compared: full,
        })
        .unwrap();
    }
    pump(a, b, |a, b| {
        a.phase() == ExchangePhase::Done && b.phase() == ExchangePhase::Done
    })
    .unwrap();
    (a.wait_done().unwrap(), b.wait_done().unwrap())
}

/// A complete in-person exchange: `a` invites, `b` joins.
fn link_up(a: &Arc<Engine>, b: &Arc<Engine>) -> (ContactView, ContactView) {
    let (ia, jb) = invite_join(a, b, IN_PERSON, IN_PERSON);
    to_prompts(&ia, &jb);
    confirm_both(&ia, &jb, false)
}

fn code_of<T: std::fmt::Debug>(r: Result<T>) -> &'static str {
    r.unwrap_err().code()
}

fn own_set(e: &Arc<Engine>) -> StoredDeviceSets {
    e.transport.contact_own_device_set().unwrap()
}

fn entries_of(wire: &[u8]) -> Vec<DeviceSetEntry> {
    DeviceSet::from_bytes(wire).unwrap().entries
}

/// `owner` signs a statement of `n` listing `listed`, and puts it at the relay.
fn put_set(owner: &Person, signer: usize, n: u64, at: u64, listed: &[usize]) -> Vec<u8> {
    let entries: Vec<DeviceSetEntry> = listed
        .iter()
        .map(|i| DeviceSetEntry {
            ed25519: owner.nodes[*i].ed(),
            x25519: owner.nodes[*i].keys().x_public(),
            flags: FLAG_CONTACT_CAPABLE,
        })
        .collect();
    let space = crate::crypto::parse_uuid(&owner.space_id, "space").unwrap();
    let set = DeviceSet::sign(&owner.nodes[signer].keys(), &space, n, at, &entries).unwrap();
    owner
        .e(signer)
        .transport
        .contact_put_device_set(set.to_bytes())
        .unwrap();
    set.to_bytes().to_vec()
}

// ---------------------------------------------------------------------------------------------
// The feature
// ---------------------------------------------------------------------------------------------

#[test]
fn a_relay_without_contacts_refuses_every_contact_call_and_sync_is_unchanged() {
    let clock = TestClock::new(T0);
    let a = Person::new(&clock, None, 1);
    let e = a.e(0);
    assert!(!e.contacts_available(), "no session yet");
    let report = e.sync().unwrap();
    assert!(!report.offline);
    assert!(!e.contacts_available(), "the relay does not list contacts");
    let again = e.sync().unwrap();
    assert!(!again.offline);
    let peer = new_space_id().unwrap();
    assert_eq!(
        code_of(e.start_contact_invite(IN_PERSON)),
        "contacts_unavailable"
    );
    assert_eq!(
        code_of(e.join_contact("4821-crayon-renard", IN_PERSON)),
        "contacts_unavailable"
    );
    assert_eq!(code_of(e.list_contacts()), "contacts_unavailable");
    assert_eq!(code_of(e.contact(&peer)), "contacts_unavailable");
    assert_eq!(code_of(e.recent_contacts(5)), "contacts_unavailable");
    assert_eq!(
        code_of(e.rename_contact(&peer, "x")),
        "contacts_unavailable"
    );
    assert_eq!(
        code_of(e.set_favourite(&peer, true)),
        "contacts_unavailable"
    );
    assert_eq!(
        code_of(e.confirm_contact_device(&peer, &[1; 32])),
        "contacts_unavailable"
    );
    assert_eq!(code_of(e.remove_contact(&peer)), "contacts_unavailable");
    assert_eq!(code_of(e.block_contact(&peer)), "contacts_unavailable");
    assert_eq!(code_of(e.publish_device_set()), "contacts_unavailable");
    assert_eq!(
        code_of(e.refresh_contact_devices(&peer)),
        "contacts_unavailable"
    );
    assert_eq!(code_of(e.refresh_contacts()), "contacts_unavailable");
    // No contact call ever reached the relay.
    for method in [
        "contact_create_channel",
        "contact_claim_channel",
        "contact_put_link",
        "contact_links",
        "contact_put_device_set",
        "contact_own_device_set",
        "contact_device_set",
    ] {
        assert_eq!(a.relay.count(method), 0, "{method}");
    }
}

#[test]
fn contacts_are_available_once_a_session_told_that_the_relay_has_them() {
    let clock = TestClock::new(T0);
    let hub = ContactHub::new();
    let a = Person::new(&clock, Some(&hub), 1);
    assert!(!a.e(0).contacts_available(), "unknown until a session");
    a.e(0).sync().unwrap();
    assert!(a.e(0).contacts_available());
    assert!(a.e(0).list_contacts().unwrap().is_empty());
    assert_eq!(Engine::decoder_version().rsplit('+').next(), Some("c1"));
}

// ---------------------------------------------------------------------------------------------
// The exchange
// ---------------------------------------------------------------------------------------------

#[test]
fn an_in_person_exchange_links_both_sides_with_the_same_safety_code() {
    let (_clock, a, b) = world(1, 1);
    let inviter = a.e(0).start_contact_invite(IN_PERSON).unwrap();
    let code = inviter.code().unwrap();
    let link = inviter.link().unwrap();
    assert!(
        link.starts_with("https://relay.example.org/l/contact#"),
        "{link}"
    );
    assert!(link.ends_with(&code));
    assert_eq!(inviter.qr(), Some(link.clone()));
    assert_eq!(inviter.phase(), ExchangePhase::AwaitPeer);
    // The joiner can use the link as well as the code.
    let joiner = b.e(0).join_contact(&link, IN_PERSON).unwrap();
    assert!(joiner.code().is_none() && joiner.link().is_none());
    let (pa, pb) = to_prompts(&inviter, &joiner);
    assert_eq!(pa.sas.digits(), pb.sas.digits());
    assert_eq!(pa.safety_code, pb.safety_code);
    assert_eq!(pa.level, VerificationLevel::InPerson);
    assert!(!pa.reverify && !pa.full_code_required);
    assert_eq!(inviter.phase(), ExchangePhase::Verify);
    let (va, vb) = confirm_both(&inviter, &joiner, false);
    assert_eq!(va.state, ContactState::Active);
    assert_eq!(vb.state, ContactState::Active);
    assert_eq!(va.level, Some(VerificationLevel::InPerson));
    assert_eq!(va.generation, 1);
    assert_eq!(va.safety_code, vb.safety_code);
    assert_eq!(va.safety_code, pa.safety_code);
    assert_eq!(va.peer_space_id, b.space_id);
    assert_eq!(vb.peer_space_id, a.space_id);
    assert_eq!(va.devices.len(), 1);
    assert!(va.devices.iter().all(|d| d.confirmed && d.contact_capable));
    assert!(va.can_send() && vb.can_send());
    assert!(!va.needs_verification);
    // The name the other person presented is the default petname.
    assert_eq!(va.petname, va.presented_name);
    assert_eq!(a.e(0).list_contacts().unwrap(), vec![va.clone()]);
    assert_eq!(b.e(0).contact(&a.space_id).unwrap(), vb);
    // Each side registered its own half, with its own anchor and the pinned one.
    let half_a = a.e(0).transport.contact_links().unwrap();
    let half_b = b.e(0).transport.contact_links().unwrap();
    assert_eq!(half_a.len(), 1);
    assert_eq!(half_a[0].state, ContactLinkState::Registered);
    assert_eq!(half_a[0].generation, 1);
    assert_eq!(half_a[0].own_anchor, half_b[0].peer_anchor);
    assert_eq!(half_a[0].peer_anchor, half_b[0].own_anchor);
    // The relay serves each side the other's device set: the link is active there.
    assert!(a.e(0).transport.contact_device_set(&b.space_id).is_ok());
    // The device is free again.
    assert!(a.e(0).start_contact_invite(IN_PERSON).is_ok());
}

#[test]
fn the_blocking_waits_drive_an_exchange_on_two_threads() {
    let (_clock, a, b) = world(1, 1);
    let inviter = a.e(0).start_contact_invite(IN_PERSON).unwrap();
    let joiner = b
        .e(0)
        .join_contact(&inviter.code().unwrap(), IN_PERSON)
        .unwrap();
    let run = |x: &Ex| {
        let p = x.wait_for_peer().unwrap();
        assert_eq!(p.sas.digits().len(), 6);
        x.confirm(ContactConfirm {
            petname: Some("  Friend  ".into()),
            full_code_compared: false,
        })
        .unwrap();
        x.wait_done().unwrap()
    };
    let (va, vb) = std::thread::scope(|s| {
        let h1 = s.spawn(|| run(&inviter));
        let h2 = s.spawn(|| run(&joiner));
        (h1.join().unwrap(), h2.join().unwrap())
    });
    assert_eq!(va.petname, "Friend");
    assert_eq!(vb.petname, "Friend");
    assert_eq!(va.safety_code, vb.safety_code);
}

#[test]
fn a_remote_exchange_shows_the_code_but_no_link_and_no_qr_and_the_link_takes_the_weaker_level() {
    let (_clock, a, b) = world(1, 1);
    let (ia, jb) = invite_join(a.e(0), b.e(0), REMOTE, IN_PERSON);
    assert!(ia.code().is_some(), "the code is read aloud");
    assert!(ia.link().is_none());
    assert!(ia.qr().is_none());
    assert_eq!(ia.mode(), REMOTE);
    let (pa, pb) = to_prompts(&ia, &jb);
    // The joiner declared in person, the inviter remote: the weaker wins on both sides.
    assert_eq!(pa.level, VerificationLevel::Remote);
    assert_eq!(pb.level, VerificationLevel::Remote);
    // A first exchange is not a re-verification: six digits are enough.
    assert!(!pa.full_code_required);
    let (va, vb) = confirm_both(&ia, &jb, false);
    assert_eq!(va.level, Some(VerificationLevel::Remote));
    assert_eq!(vb.level, Some(VerificationLevel::Remote));
}

#[test]
fn a_remote_reverification_needs_the_full_code_and_a_new_anchor_replaces_the_pin() {
    let (_clock, a, b) = world(2, 1);
    let (first, _) = link_up(a.e(0), b.e(0));
    assert_eq!(first.generation, 1);
    // Another device of Alex presents itself: a new anchor for the same space.
    let (ia, jb) = invite_join(a.e(1), b.e(0), REMOTE, REMOTE);
    let (pa, pb) = to_prompts(&ia, &jb);
    assert!(
        pa.reverify && pb.reverify,
        "an existing link with another anchor"
    );
    assert!(pa.full_code_required && pb.full_code_required);
    assert_ne!(
        pb.safety_code, first.safety_code,
        "the code depends on the anchor"
    );
    // Six digits are not enough, and the session stays usable.
    let refused = jb.confirm(ContactConfirm::default()).unwrap_err();
    assert_eq!(refused.code(), "full_code_required");
    assert_eq!(jb.phase(), ExchangePhase::Verify);
    let refused = ia
        .confirm(ContactConfirm {
            petname: None,
            full_code_compared: false,
        })
        .unwrap_err();
    assert_eq!(refused.code(), "full_code_required");
    let (va, vb) = confirm_both(&ia, &jb, true);
    // The pin of Léa's device now names the new anchor; the generation went up, and the level of
    // the latest verification is the remote one.
    assert_eq!(vb.generation, 2);
    assert_eq!(vb.level, Some(VerificationLevel::Remote));
    assert_eq!(vb.safety_code, pb.safety_code);
    assert_ne!(vb.safety_code, first.safety_code);
    // Alex's second device took the highest generation the relay knew, plus one.
    assert_eq!(va.generation, 2);
    let half = a.e(1).transport.contact_links().unwrap();
    assert_eq!(half[0].generation, 2);
    assert_eq!(half[0].own_anchor, a.nodes[1].ed());
    let half_b = b.e(0).transport.contact_links().unwrap();
    assert_eq!(half_b[0].generation, 2);
    assert_eq!(half_b[0].peer_anchor, a.nodes[1].ed());
}

#[test]
fn a_second_concurrent_exchange_is_refused_until_the_first_ends() {
    let (_clock, a, b) = world(1, 1);
    let first = a.e(0).start_contact_invite(IN_PERSON).unwrap();
    assert_eq!(
        code_of(a.e(0).start_contact_invite(IN_PERSON)),
        "exchange_busy"
    );
    assert_eq!(
        code_of(a.e(0).join_contact(&first.code().unwrap(), IN_PERSON)),
        "exchange_busy"
    );
    first.cancel();
    // The device is free again.
    let second = a.e(0).start_contact_invite(IN_PERSON).unwrap();
    // The other person's device is unaffected by this one's.
    let joined = b
        .e(0)
        .join_contact(&second.code().unwrap(), IN_PERSON)
        .unwrap();
    drop(joined);
    // An abandoned handle gives the device back too.
    assert!(b.e(0).start_contact_invite(IN_PERSON).is_ok());
}

#[test]
fn cancelling_closes_the_channel_and_tells_the_other_person() {
    let (_clock, a, b) = world(1, 1);
    let (ia, jb) = invite_join(a.e(0), b.e(0), IN_PERSON, IN_PERSON);
    to_prompts(&ia, &jb);
    let channel = ia.channel_id().to_owned();
    ia.cancel();
    assert_eq!(ia.phase(), ExchangePhase::Cancelled);
    assert_eq!(code_of(ia.wait_done()), "pairing_cancelled");
    let seen = a
        .e(0)
        .transport
        .contact_messages(&channel, PairingAuth::Inviter, 0, 0)
        .unwrap();
    assert_eq!(seen.state, ChannelState::Closed);
    assert!(seen.messages.is_empty(), "closing erases the frames");
    // The other person's device reads a closed channel as a cancellation.
    assert_eq!(code_of(jb.poll(0)), "pairing_cancelled");
    assert_eq!(jb.phase(), ExchangePhase::Cancelled);
    assert!(b.e(0).list_contacts().unwrap().is_empty());
    assert!(a.e(0).list_contacts().unwrap().is_empty());
}

#[test]
fn a_device_cannot_exchange_with_its_own_space() {
    let (_clock, a, _b) = world(2, 1);
    let (ia, j2) = invite_join(a.e(0), a.e(1), IN_PERSON, IN_PERSON);
    let err = pump(&ia, &j2, |_, _| false).unwrap_err();
    assert_eq!(err.code(), "self_link");
    assert!(a.e(0).list_contacts().unwrap().is_empty());
}

#[test]
fn a_link_that_names_another_relay_or_another_purpose_is_refused_before_anything_is_consumed() {
    let (_clock, a, b) = world(1, 1);
    let inviter = a.e(0).start_contact_invite(IN_PERSON).unwrap();
    let code = inviter.code().unwrap();
    for bad in [
        format!("https://other.example.org/l/contact#{code}"),
        format!("https://relay.example.org/l/pair#{code}"),
        format!("tomi-share://pair#{code}"),
    ] {
        assert_eq!(
            code_of(b.e(0).join_contact(&bad, IN_PERSON)),
            "invalid_input",
            "{bad}"
        );
    }
    assert_eq!(b.relay.count("contact_claim_channel"), 0);
    // The deep link of the same purpose works.
    assert!(b
        .e(0)
        .join_contact(&format!("tomi-share://contact#{code}"), IN_PERSON)
        .is_ok());
}

#[test]
fn a_blocked_contact_refuses_a_new_exchange_and_unblocking_allows_it() {
    let (_clock, a, b) = world(1, 1);
    link_up(a.e(0), b.e(0));
    a.e(0).block_contact(&b.space_id).unwrap();
    let blocked = a.e(0).contact(&b.space_id).unwrap();
    assert_eq!(blocked.state, ContactState::Removed);
    assert!(blocked.blocked);
    // The relay half is removed.
    assert_eq!(
        a.e(0).transport.contact_links().unwrap()[0].state,
        ContactLinkState::Removed
    );
    // Léa invites again, Alex joins: Alex's device refuses once it knows who it is.
    let (ib, ja) = invite_join(b.e(0), a.e(0), IN_PERSON, IN_PERSON);
    let err = pump(&ib, &ja, |_, _| false).unwrap_err();
    assert_eq!(err.code(), "contact_blocked");
    assert_eq!(ja.phase(), ExchangePhase::Failed);
    // The other side sees a cancellation, not a reason.
    assert_eq!(code_of(ib.poll(0)), "pairing_cancelled");
    assert!(a.e(0).list_contacts().unwrap().is_empty());
    // Léa's own device is not blocked by being blocked.
    a.e(0).unblock_contact(&b.space_id).unwrap();
    let (ib, ja) = invite_join(b.e(0), a.e(0), IN_PERSON, IN_PERSON);
    to_prompts(&ib, &ja);
    let (_, va) = confirm_both(&ib, &ja, false);
    assert_eq!(va.state, ContactState::Active);
    assert_eq!(
        va.generation, 2,
        "a removed link comes back only through a new exchange"
    );
}

// ---------------------------------------------------------------------------------------------
// Device sets
// ---------------------------------------------------------------------------------------------

#[test]
fn publishing_keeps_the_capability_bit_of_the_sibling_devices() {
    let (_clock, _a, b) = world(1, 2);
    let n2 = b.e(1).publish_device_set().unwrap();
    let before = own_set(b.e(0));
    assert_eq!(before.n, n2);
    // Device 0 publishes next: it sets its own bit and keeps the one device 1 had set.
    let n1 = b.e(0).publish_device_set().unwrap();
    assert!(n1 > n2);
    let stored = own_set(b.e(0));
    assert_eq!(stored.n, n1);
    let entries = entries_of(&stored.statements[0]);
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().all(|e| e.flags & FLAG_CONTACT_CAPABLE != 0));
}

#[test]
fn a_stale_publication_is_retried_with_the_n_the_relay_names() {
    let (_clock, _a, b) = world(1, 2);
    b.e(0).publish_device_set().unwrap();
    let before = own_set(b.e(0)).n;
    // After device 0 read what the relay holds and before it puts its statement, device 1 publishes
    // twice: the `n` device 0 signs is now below the highest one, and the relay answers stale.
    let sibling = b.e(1).clone();
    b.relay.during_next("contact_own_device_set", move || {
        sibling.publish_device_set().unwrap();
        sibling.publish_device_set().unwrap();
    });
    let n = b.e(0).publish_device_set().unwrap();
    assert_eq!(
        n,
        before + 3,
        "device 1 took two, device 0 retried above them"
    );
    assert_eq!(
        b.relay.count("contact_put_device_set"),
        5,
        "one of them stale"
    );
    let stored = own_set(b.e(0));
    assert_eq!(stored.n, n);
    // The retry re-read the set of the sibling and kept its bit.
    let entries = entries_of(&stored.statements[0]);
    assert!(entries.iter().all(|e| e.flags & FLAG_CONTACT_CAPABLE != 0));
    // The own `n` never goes back.
    assert_eq!(b.e(0).store.read(|db| db.own_contact_n()).unwrap(), n);
}

#[test]
fn a_set_above_32_entries_is_refused() {
    let (_clock, _a, b) = world(1, 1);
    let e = b.e(0);
    for _ in 0..32 {
        let extra = DeviceKeys::generate().unwrap().public();
        e.with_crypto(|c, db, _| {
            c.trust.add_verified_peer(&extra)?;
            Engine::persist_crypto(c, db)
        })
        .unwrap();
    }
    assert_eq!(code_of(e.publish_device_set()), "device_set_too_large");
    assert_eq!(b.relay.count("contact_put_device_set"), 0);
}

#[test]
fn a_fork_of_the_contacts_device_set_suspends_the_link_and_a_higher_statement_heals_it() {
    let (_clock, a, b) = world(1, 2);
    let (va, _) = link_up(a.e(0), b.e(0));
    assert_eq!(va.devices.len(), 2);
    let n = own_set(b.e(0)).n;
    // Two devices of Léa publish the same `n` with different bytes: a fork.
    put_set(&b, 0, n + 1, 1_000, &[0, 1]);
    put_set(&b, 1, n + 1, 2_000, &[0, 1]);
    assert_eq!(own_set(b.e(0)).statements.len(), 2);
    let v = a.e(0).refresh_contact_devices(&b.space_id).unwrap();
    assert_eq!(v.state, ContactState::Suspended);
    assert!(v.devices.is_empty(), "a suspended link trusts no device");
    assert!(!v.can_send());
    assert!(a
        .e(0)
        .store
        .read(|db| db.link_trust(&crate::crypto::parse_uuid(&b.space_id, "s").unwrap()))
        .unwrap()
        .unwrap()
        .is_suspended());
    // Confirming a device of a suspended link is refused.
    assert_eq!(
        code_of(a.e(0).confirm_contact_device(&b.space_id, &b.nodes[1].ed())),
        "contact_suspended"
    );
    // Another statement of the same height does not heal it.
    let v = a.e(0).refresh_contact_devices(&b.space_id).unwrap();
    assert_eq!(v.state, ContactState::Suspended);
    // A higher `n`, signed by a device both branches list, resumes it.
    let healed_n = b.e(0).publish_device_set().unwrap();
    assert_eq!(healed_n, n + 2);
    let v = a.e(0).refresh_contact_devices(&b.space_id).unwrap();
    assert_eq!(v.state, ContactState::Active);
    assert_eq!(v.devices.len(), 2);
    assert!(
        v.devices.iter().all(|d| d.confirmed),
        "every device of the healed set is trusted"
    );
    assert!(!v.needs_verification);
}

#[test]
fn a_statement_signed_outside_the_set_is_ignored_and_does_not_suspend_the_link() {
    let (_clock, a, mut b) = world(1, 2);
    let (va, _) = link_up(a.e(0), b.e(0));
    let n = own_set(b.e(0)).n;
    // A device that joined Léa's space after the exchange signs a newer statement: nobody the link
    // trusts vouches for it.
    let third = b.add_device();
    b.e(third).publish_device_set().unwrap();
    assert!(own_set(b.e(0)).n > n);
    let v = a.e(0).refresh_contact_devices(&b.space_id).unwrap();
    assert_eq!(v.state, ContactState::Active, "not suspended");
    assert!(v.needs_verification, "it shows needs verification");
    assert_eq!(v.devices, va.devices, "the accepted set did not change");
    assert!(v.can_send());
}

#[test]
fn a_new_device_of_the_contact_is_trusted_at_once() {
    let (_clock, a, mut b) = world(1, 2);
    link_up(a.e(0), b.e(0));
    let third = b.add_device();
    // Device 0 (a device the link trusts) publishes the set with the new device.
    b.e(0).publish_device_set().unwrap();
    let v = a.e(0).refresh_contact_devices(&b.space_id).unwrap();
    assert_eq!(v.devices.len(), 3);
    let new = v
        .devices
        .iter()
        .find(|d| d.ed25519 == b.nodes[third].ed())
        .unwrap();
    assert!(new.confirmed, "nothing for the user to confirm");
    assert!(v.devices.iter().all(|d| d.confirmed));
    assert!(!v.needs_verification);
    assert!(v.can_send());
    // The call of an older app only checks that the device is listed.
    assert_eq!(
        code_of(a.e(0).confirm_contact_device(&b.space_id, &[7; 32])),
        "invalid_input"
    );
    let v = a
        .e(0)
        .confirm_contact_device(&b.space_id, &b.nodes[third].ed())
        .unwrap();
    let persisted = a.e(0).contact(&b.space_id).unwrap();
    assert_eq!(persisted, v);
}

// ---------------------------------------------------------------------------------------------
// Links
// ---------------------------------------------------------------------------------------------

#[test]
fn a_contact_can_be_renamed_marked_and_used() {
    let (_clock, a, b) = world(1, 1);
    link_up(a.e(0), b.e(0));
    let e = a.e(0);
    let v = e.rename_contact(&b.space_id, "  Léa  ").unwrap();
    assert_eq!(v.petname, "Léa");
    assert_eq!(
        code_of(e.rename_contact(&b.space_id, "  ")),
        "invalid_input"
    );
    assert_eq!(
        code_of(e.rename_contact(&b.space_id, &"x".repeat(256))),
        "invalid_input"
    );
    assert!(e.set_favourite(&b.space_id, true).unwrap().favourite);
    assert!(e.recent_contacts(5).unwrap().is_empty());
    e.touch_contact(&b.space_id).unwrap();
    let recent = e.recent_contacts(5).unwrap();
    assert_eq!(recent.len(), 1);
    assert!(recent[0].last_used_ms.is_some());
    assert_eq!(
        code_of(e.contact(&new_space_id().unwrap())),
        "contact_not_found"
    );
    assert_eq!(code_of(e.contact("not a uuid")), "invalid_input");
    assert_eq!(
        code_of(e.rename_contact(&new_space_id().unwrap(), "x")),
        "contact_not_found"
    );
}

/// An offer this device is sending to `peer`, as the store of step 7 will hold it.
fn offer_row(peer: &str, id: u8, state: OfferState, at: u64) -> OutgoingOfferRow {
    OutgoingOfferRow {
        hidden: false,
        message: Default::default(),
        message_blob: None,
        offer_id: [id; 16],
        peer_space: crate::crypto::parse_uuid(peer, "peer").unwrap(),
        state,
        created_at_ms: at,
        at_ms: at,
        expires_at_ms: at + 604_800_000,
        recipients: vec![[3; 32]],
        blobs: vec![OutgoingBlob {
            blob_id: new_space_id().unwrap(),
            size: 10,
        }],
        names: vec!["notes.txt".into()],
        total_bytes: 10,
        dismissed: false,
        has_staging: false,
        has_staging_payload: false,
    }
}

#[test]
fn removing_a_contact_withdraws_the_pending_offers_and_closes_its_requests() {
    let (_clock, a, b) = world(2, 1);
    let (va, _) = link_up(a.e(0), b.e(0));
    let e = a.e(0);
    let lsk = e.active().unwrap().lsk.clone();
    let peer = crate::crypto::parse_uuid(&b.space_id, "peer").unwrap();
    e.store
        .tx(|db| {
            db.put_outgoing_offer(&lsk, &offer_row(&b.space_id, 1, OfferState::Pending, 100))?;
            db.put_outgoing_offer(&lsk, &offer_row(&b.space_id, 2, OfferState::Uploading, 200))?;
            db.put_outgoing_offer(&lsk, &offer_row(&b.space_id, 3, OfferState::Accepted, 300))?;
            let preview = crate::contacts::OfferPreview {
                hidden: false,
                message: Default::default(),
                names: vec!["x.txt".into()],
                sizes: vec![1],
                count: 1,
                total_bytes: 1,
                keep_secs: None,
                sender_confirmed: true,
            };
            db.put_contact_request(
                &lsk,
                &crate::runtime::store::NewContactRequest {
                    offer_id: [9; 16],
                    peer_space: peer,
                    sender_device: [4; 32],
                    sender_confirmed: true,
                    created_at_ms: 1,
                    received_at_ms: 1,
                    expires_at_ms: u64::MAX >> 12,
                    envelope: b"sealed",
                    preview: &preview,
                },
            )
            .map(|_| ())
        })
        .unwrap();
    e.remove_contact(&b.space_id).unwrap();
    let states: Vec<OfferState> = e
        .store
        .read(|db| db.outgoing_offers(&lsk, Some(&peer), None))
        .unwrap()
        .into_iter()
        .map(|o| o.state)
        .collect();
    assert_eq!(
        states,
        vec![
            OfferState::Withdrawn,
            OfferState::Withdrawn,
            OfferState::Accepted
        ],
        "the pending ones are withdrawn, an answered one stays"
    );
    let req = e
        .store
        .read(|db| db.contact_request(&[9; 16]))
        .unwrap()
        .unwrap();
    assert!(
        req.state.is_terminal(),
        "the request of a removed contact is closed"
    );
    assert!(e
        .store
        .read(|db| db.contact_ledger_contains(&peer, &[9; 16], u64::try_from(T0).unwrap()))
        .unwrap());
    let v = e.contact(&b.space_id).unwrap();
    assert_eq!(v.state, ContactState::Removed);
    assert!(e.list_contacts().unwrap().is_empty());
    assert_eq!(
        a.e(0).transport.contact_links().unwrap()[0].state,
        ContactLinkState::Removed
    );
    // The other devices of Alex learn of the removal and of the withdrawn offers, but only the
    // removal is something they can merge.
    e.sync().unwrap();
    a.e(1).sync().unwrap();
    assert_eq!(
        a.e(1).contact(&b.space_id).unwrap().state,
        ContactState::Removed
    );
    // Removing again is harmless.
    e.remove_contact(&b.space_id).unwrap();
    assert_eq!(va.generation, 1);
}

#[test]
fn removing_needs_the_relay_and_changes_nothing_without_it() {
    let (_clock, a, b) = world(1, 1);
    link_up(a.e(0), b.e(0));
    a.relay.set_offline(true);
    assert_eq!(code_of(a.e(0).remove_contact(&b.space_id)), "network");
    a.relay.set_offline(false);
    assert_eq!(
        a.e(0).contact(&b.space_id).unwrap().state,
        ContactState::Active
    );
    // Blocking holds even then: the flag is local and set first.
    a.relay.set_offline(true);
    assert!(a.e(0).block_contact(&b.space_id).is_err());
    a.relay.set_offline(false);
    assert!(a.e(0).contact(&b.space_id).unwrap().blocked);
}

// ---------------------------------------------------------------------------------------------
// The records of the person's own devices
// ---------------------------------------------------------------------------------------------

#[test]
fn a_link_written_on_one_device_reaches_the_other_without_registering_anything() {
    let (_clock, a, b) = world(2, 1);
    let (va, _) = link_up(a.e(0), b.e(0));
    let puts = a.relay.count("contact_put_link");
    assert_eq!(
        puts, 1,
        "the device that completed the exchange registered the half"
    );
    a.e(0).sync().unwrap();
    // The relay does not answer the first read of the contact's devices after the sync: the failure
    // is silent and the sync is the same.
    a.relay
        .fail_next("contact_device_set", RelayError::api(503, "unavailable"));
    let report = a.e(1).sync().unwrap();
    assert!(!report.offline);
    assert_eq!(
        a.relay.count("contact_put_link"),
        puts,
        "a merge never registers a half"
    );
    let v = a.e(1).contact(&b.space_id).unwrap();
    assert_eq!(v.petname, va.petname);
    assert_eq!(v.level, va.level);
    assert_eq!(v.generation, va.generation);
    assert_eq!(v.safety_code, va.safety_code);
    assert_eq!(v.state, ContactState::Active);
    // It does not yet know the contact's devices: it learns them from the relay, and the
    // confirmations the record carried apply because they describe that very set.
    assert!(v.needs_verification && v.devices.is_empty());
    // The next sync (a link that needs verification is read again at once) learns them.
    a.e(1).sync().unwrap();
    let v = a.e(1).contact(&b.space_id).unwrap();
    assert!(!v.needs_verification);
    assert_eq!(v.devices.len(), 1);
    assert!(v.can_send());
    assert_eq!(a.relay.count("contact_put_link"), puts);
    // A change made on the second device travels back.
    a.e(1).rename_contact(&b.space_id, "Léa B").unwrap();
    a.e(1).set_favourite(&b.space_id, true).unwrap();
    a.e(1).sync().unwrap();
    a.e(0).sync().unwrap();
    let v = a.e(0).contact(&b.space_id).unwrap();
    assert_eq!(v.petname, "Léa B");
    assert!(v.favourite);
    assert_eq!(a.relay.count("contact_put_link"), puts);
}

/// A link statement as the first device of `person` would sign it.
fn link_statement(
    person: &Person,
    row: &ContactView,
    at_ms: u64,
    generation: u32,
    state: LinkState,
    accepted_n: u64,
    devices: Vec<LinkDevice>,
) -> LinkStatement {
    let sealed = person
        .e(0)
        .store
        .read(|db| {
            db.contact_link(
                &person.e(0).active().unwrap().lsk,
                &crate::crypto::parse_uuid(&row.peer_space_id, "peer").unwrap(),
            )
        })
        .unwrap()
        .unwrap();
    LinkStatement::sign(
        &person.nodes[0].keys(),
        LinkRecord {
            own_space: crate::crypto::parse_uuid(&person.space_id, "own").unwrap(),
            peer_space: sealed.peer_space,
            at_ms,
            generation,
            state,
            level: sealed.level,
            favourite: false,
            peer_anchor: sealed.peer_anchor,
            own_anchor: sealed.own_anchor,
            accepted_n,
            devices,
            petname: "Léa".into(),
            presented_name: "Léa".into(),
        },
    )
    .unwrap()
}

fn merge(e: &Arc<Engine>, s: LinkStatement) {
    e.with_crypto(|c, db, a| {
        e.apply_contact_state(c, db, a, &ItemStateKind::Link(Box::new(s)), T0)
            .map(|_| ())
    })
    .unwrap();
}

#[test]
fn a_sibling_trusts_a_new_device_of_the_contact_without_any_record() {
    let (_clock, a, mut b) = world(2, 2);
    link_up(a.e(0), b.e(0));
    a.e(0).sync().unwrap();
    a.e(1).sync().unwrap();
    let v = a.e(1).contact(&b.space_id).unwrap();
    assert_eq!(v.devices.len(), 2);
    // Léa gains a device; her first device publishes the next statement, which Alex's second device
    // reads: the new device is trusted at once, nobody had to confirm it anywhere.
    let third = b.add_device();
    b.e(0).publish_device_set().unwrap();
    let v = a.e(1).refresh_contact_devices(&b.space_id).unwrap();
    assert_eq!(v.devices.len(), 3);
    assert!(v.devices.iter().all(|d| d.confirmed));
    assert!(v.devices.iter().any(|d| d.ed25519 == b.nodes[third].ed()));
}

#[test]
fn a_clock_cannot_undo_a_removal_and_only_a_new_exchange_revives_a_link() {
    let (_clock, a, b) = world(2, 1);
    let (va, _) = link_up(a.e(0), b.e(0));
    a.e(0).sync().unwrap();
    a.e(1).sync().unwrap();
    a.e(0).remove_contact(&b.space_id).unwrap();
    a.e(0).sync().unwrap();
    a.e(1).sync().unwrap();
    assert_eq!(
        a.e(1).contact(&b.space_id).unwrap().state,
        ContactState::Removed
    );
    // An "active" record of the same generation with a far later time loses to the removal.
    merge(
        a.e(1),
        link_statement(&a, &va, 9_000_000_000_000, 1, LinkState::Active, 1, vec![]),
    );
    assert_eq!(
        a.e(1).contact(&b.space_id).unwrap().state,
        ContactState::Removed
    );
    // An older record of a lower generation is no better.
    // A higher generation (a new exchange) revives it.
    merge(
        a.e(1),
        link_statement(&a, &va, 1_000, 2, LinkState::Active, 1, vec![]),
    );
    let v = a.e(1).contact(&b.space_id).unwrap();
    assert_eq!(v.state, ContactState::Active);
    assert_eq!(v.generation, 2);
}

#[test]
fn a_record_signed_outside_the_space_is_refused() {
    let (_clock, a, b) = world(2, 1);
    let (va, _) = link_up(a.e(0), b.e(0));
    a.e(0).sync().unwrap();
    // Signed by a device that is not a member of Alex's space.
    let stranger = DeviceKeys::generate().unwrap();
    let forged = LinkStatement::sign(
        &stranger,
        LinkRecord {
            own_space: crate::crypto::parse_uuid(&a.space_id, "own").unwrap(),
            peer_space: crate::crypto::parse_uuid(&b.space_id, "peer").unwrap(),
            at_ms: 9_000_000_000_000,
            generation: 7,
            state: LinkState::Removed,
            level: None,
            favourite: false,
            peer_anchor: [1; 32],
            own_anchor: [2; 32],
            accepted_n: 0,
            devices: vec![],
            petname: "x".into(),
            presented_name: "x".into(),
        },
    )
    .unwrap();
    merge(a.e(0), forged);
    assert_eq!(a.e(0).contact(&b.space_id).unwrap(), va);
}

#[test]
fn records_kept_raw_by_an_older_build_are_read_again_after_the_update() {
    let (_clock, a, b) = world(2, 1);
    let (va, _) = link_up(a.e(0), b.e(0));
    a.e(0).sync().unwrap();
    // The event of the link statement, as an older build kept it: raw, unapplied.
    let (event_id, seq, epoch, envelope) = a
        .relay
        .events()
        .into_iter()
        .filter_map(|ev| match ev.data {
            EventData::ItemState {
                event_id,
                key_epoch,
                envelope,
                ..
            } => Some((event_id, ev.seq, key_epoch, envelope)),
            _ => None,
        })
        .next_back()
        .unwrap();
    let sibling = a.e(1);
    sibling
        .store
        .tx(|db| db.put_pending_state(&event_id, seq, epoch, &envelope))
        .unwrap();
    assert!(sibling.list_contacts().unwrap().is_empty());
    sibling.retry_update_required().unwrap();
    assert_eq!(sibling.contact(&b.space_id).unwrap().petname, va.petname);
    assert!(sibling
        .store
        .read(|db| db.pending_states())
        .unwrap()
        .is_empty());
}

#[test]
fn an_offer_status_is_merged_into_the_offer_this_device_sent_and_kept_raw_otherwise() {
    let (_clock, a, b) = world(2, 1);
    link_up(a.e(0), b.e(0));
    let e = a.e(1);
    let lsk = e.active().unwrap().lsk.clone();
    e.store
        .tx(|db| db.put_outgoing_offer(&lsk, &offer_row(&b.space_id, 5, OfferState::Pending, 100)))
        .unwrap();
    let record = |id: u8, state: OfferState, at: u64| OutgoingOfferRecord {
        own_space: crate::crypto::parse_uuid(&a.space_id, "own").unwrap(),
        peer_space: crate::crypto::parse_uuid(&b.space_id, "peer").unwrap(),
        offer_id: [id; 16],
        at_ms: at,
        created_at_ms: 100,
        state,
        n_files: 1,
        total_bytes: 10,
        first_name: "notes.txt".into(),
    };
    let apply = |s: OutgoingOffer| {
        e.with_crypto(|c, db, a| {
            e.apply_contact_state(c, db, a, &ItemStateKind::OutgoingOffer(Box::new(s)), T0)
        })
        .unwrap()
    };
    let keys = a.nodes[0].keys();
    assert!(apply(
        OutgoingOffer::sign(&keys, record(5, OfferState::Accepted, 500)).unwrap()
    ));
    let row = e
        .store
        .read(|db| db.outgoing_offer(&lsk, &[5; 16]))
        .unwrap()
        .unwrap();
    assert_eq!(row.state, OfferState::Accepted);
    // An older status does not go back.
    assert!(apply(
        OutgoingOffer::sign(&keys, record(5, OfferState::Pending, 200)).unwrap()
    ));
    let row = e
        .store
        .read(|db| db.outgoing_offer(&lsk, &[5; 16]))
        .unwrap()
        .unwrap();
    assert_eq!(row.state, OfferState::Accepted);
    // An offer made on another device: a row from the record alone, consumed (not kept raw), with
    // its state, the number of files, the first name, the total and no file.
    let mut r6 = record(6, OfferState::Pending, 300);
    r6.n_files = 3;
    r6.total_bytes = 30;
    assert!(apply(OutgoingOffer::sign(&keys, r6).unwrap()));
    let row = e
        .store
        .read(|db| db.outgoing_offer(&lsk, &[6; 16]))
        .unwrap()
        .unwrap();
    assert_eq!(row.state, OfferState::Pending);
    assert_eq!(row.names.len(), 3);
    assert_eq!(row.names[0], "notes.txt");
    assert_eq!(row.total_bytes, 30);
    assert!(row.blobs.is_empty() && row.recipients.is_empty());
    assert!(e.store.read(|db| db.pending_states()).unwrap().is_empty());
    // And it can be updated by a later record.
    assert!(apply(
        OutgoingOffer::sign(&keys, record(6, OfferState::Withdrawn, 400)).unwrap()
    ));
    let row = e
        .store
        .read(|db| db.outgoing_offer(&lsk, &[6; 16]))
        .unwrap()
        .unwrap();
    assert_eq!(row.state, OfferState::Withdrawn);
}

#[test]
fn two_statuses_of_one_offer_with_the_same_time_converge_on_the_greater_bytes() {
    let (_clock, a, b) = world(2, 1);
    link_up(a.e(0), b.e(0));
    let record = |state: OfferState| OutgoingOfferRecord {
        own_space: crate::crypto::parse_uuid(&a.space_id, "own").unwrap(),
        peer_space: crate::crypto::parse_uuid(&b.space_id, "peer").unwrap(),
        offer_id: [7; 16],
        at_ms: 400,
        created_at_ms: 100,
        state,
        n_files: 1,
        total_bytes: 10,
        first_name: "notes.txt".into(),
    };
    let keys = a.nodes[0].keys();
    let x = OutgoingOffer::sign(&keys, record(OfferState::Accepted)).unwrap();
    let y = OutgoingOffer::sign(&keys, record(OfferState::NotAccepted)).unwrap();
    let winner = if x.to_bytes() > y.to_bytes() { &x } else { &y };
    let apply = |e: &Arc<Engine>, s: &OutgoingOffer| {
        e.with_crypto(|c, db, a| {
            e.apply_contact_state(
                c,
                db,
                a,
                &ItemStateKind::OutgoingOffer(Box::new(s.clone())),
                T0,
            )
        })
        .unwrap();
    };
    let state_of = |e: &Arc<Engine>| {
        let lsk = e.active().unwrap().lsk.clone();
        e.store
            .read(|db| db.outgoing_offer(&lsk, &[7; 16]))
            .unwrap()
            .unwrap()
            .state
    };
    apply(a.e(0), &x);
    apply(a.e(0), &y);
    apply(a.e(1), &y);
    apply(a.e(1), &x);
    assert_eq!(state_of(a.e(0)), winner.record.state);
    assert_eq!(state_of(a.e(1)), winner.record.state);
}

#[test]
fn an_outcome_of_another_device_fills_the_ledger_and_closes_the_request() {
    let (_clock, a, b) = world(2, 1);
    link_up(a.e(0), b.e(0));
    let e = a.e(1);
    let lsk = e.active().unwrap().lsk.clone();
    let peer = crate::crypto::parse_uuid(&b.space_id, "peer").unwrap();
    let preview = crate::contacts::OfferPreview {
        hidden: false,
        message: Default::default(),
        names: vec!["x.txt".into()],
        sizes: vec![1],
        count: 1,
        total_bytes: 1,
        keep_secs: None,
        sender_confirmed: true,
    };
    e.store
        .tx(|db| {
            db.put_contact_request(
                &lsk,
                &crate::runtime::store::NewContactRequest {
                    offer_id: [8; 16],
                    peer_space: peer,
                    sender_device: [4; 32],
                    sender_confirmed: true,
                    created_at_ms: 1,
                    received_at_ms: 1,
                    expires_at_ms: u64::MAX >> 12,
                    envelope: b"sealed",
                    preview: &preview,
                },
            )
            .map(|_| ())
        })
        .unwrap();
    let outcome = crate::contacts::OfferOutcome::sign(
        &a.nodes[0].keys(),
        crate::contacts::OutcomeRecord {
            own_space: crate::crypto::parse_uuid(&a.space_id, "own").unwrap(),
            peer_space: peer,
            offer_id: [8; 16],
            at_ms: u64::try_from(T0).unwrap(),
            outcome: crate::contacts::OutcomeKind::Accepted,
        },
    )
    .unwrap();
    e.with_crypto(|c, db, a| {
        e.apply_contact_state(
            c,
            db,
            a,
            &ItemStateKind::OfferOutcome(Box::new(outcome)),
            T0,
        )
    })
    .unwrap();
    let req = e
        .store
        .read(|db| db.contact_request(&[8; 16]))
        .unwrap()
        .unwrap();
    assert_eq!(req.state, crate::runtime::store::RequestState::Accepted);
    assert!(e
        .store
        .read(|db| db.contact_ledger_contains(&peer, &[8; 16], u64::try_from(T0).unwrap()))
        .unwrap());
}

#[test]
fn the_generation_of_a_new_link_is_the_highest_the_relay_knows_plus_one() {
    let (_clock, a, b) = world(1, 1);
    // The relay already holds a half of a higher generation for Léa (a previous life of the link).
    a.e(0)
        .transport
        .contact_put_link(
            &b.space_id,
            &ContactLinkRequest {
                own_anchor: [1; 32],
                peer_anchor: [2; 32],
                generation: 4,
                state: ContactLinkState::Registered,
            },
        )
        .unwrap();
    let (va, _) = link_up(a.e(0), b.e(0));
    assert_eq!(va.generation, 5, "the highest the relay knows, plus one");
    assert_eq!(a.e(0).transport.contact_links().unwrap()[0].generation, 5);
}

#[test]
fn a_link_the_relay_refuses_ends_the_exchange_with_nothing_stored() {
    let (_clock, a, b) = world(1, 1);
    // The relay already holds a registered half for this anchor under another space id.
    a.e(0)
        .transport
        .contact_put_link(
            &new_space_id().unwrap(),
            &ContactLinkRequest {
                own_anchor: a.nodes[0].ed(),
                peer_anchor: b.nodes[0].ed(),
                generation: 1,
                state: ContactLinkState::Registered,
            },
        )
        .unwrap();
    let (ia, jb) = invite_join(a.e(0), b.e(0), IN_PERSON, IN_PERSON);
    to_prompts(&ia, &jb);
    for x in [&ia, &jb] {
        x.confirm(ContactConfirm::default()).unwrap();
    }
    let err = pump(&ia, &jb, |_, _| false).unwrap_err();
    assert_eq!(
        err,
        CoreError::Relay {
            status: 409,
            code: "link_conflict".into()
        }
    );
    assert_eq!(ia.phase(), ExchangePhase::Failed);
    assert!(
        a.e(0).list_contacts().unwrap().is_empty(),
        "nothing was stored"
    );
}

// ---------------------------------------------------------------------------------------------
// The review of step 6
// ---------------------------------------------------------------------------------------------

#[test]
fn an_exchange_needs_a_name_to_present_and_never_uses_the_name_of_a_device() {
    let clock = TestClock::new(T0);
    let hub = ContactHub::new();
    let a = Person::new(&clock, Some(&hub), 1);
    let mut b = Person::new(&clock, Some(&hub), 1);
    b.name = "Léa".into();
    b.warm();
    a.e(0).sync().unwrap();
    let e = a.e(0);
    assert_eq!(code_of(e.presented_name()), "presented_name_required");
    assert_eq!(
        code_of(e.start_contact_invite(IN_PERSON)),
        "presented_name_required"
    );
    let code = b
        .e(0)
        .start_contact_invite(IN_PERSON)
        .unwrap()
        .code()
        .unwrap();
    assert_eq!(
        code_of(e.join_contact(&code, IN_PERSON)),
        "presented_name_required"
    );
    assert_eq!(a.relay.count("contact_create_channel"), 0);
    assert_eq!(a.relay.count("contact_claim_channel"), 0);
    // A stored value that is not a valid name is the same as none.
    e.store
        .tx(|db| db.meta_set("contact_presented_name", b"a\x07b"))
        .unwrap();
    assert_eq!(code_of(e.presented_name()), "presented_name_required");
    assert_eq!(code_of(e.set_presented_name("  ")), "invalid_input");
    e.set_presented_name("  Alex ").unwrap();
    assert_eq!(e.presented_name().unwrap(), "Alex");
    assert!(e.start_contact_invite(IN_PERSON).is_ok());
}

#[test]
fn the_capability_bit_is_set_only_by_a_build_that_can_receive_offers() {
    // This build receives offers (`inbox`, `accept`): a fresh engine announces the bit by default.
    const { assert!(CAN_RECEIVE_OFFERS) };
    let dir = tempfile::tempdir().unwrap();
    let fresh = Engine::open(
        EngineConfig::default(),
        Store::open(
            &dir.path().join("tomi.db"),
            &dir.path().join("files"),
            &[9u8; 32],
        )
        .unwrap(),
        MockRelay::new(&new_space_id().unwrap(), TestClock::new(T0)).transport(),
        TestClock::new(T0),
    )
    .unwrap();
    assert!(fresh.can_receive_offers());
    let (_clock, _a, b) = world(1, 2);
    // A device that is told it cannot receive does not set the bit; the first can.
    b.e(1).set_offers_capable(false);
    b.e(0).publish_device_set().unwrap();
    b.e(1).publish_device_set().unwrap();
    for e in entries_of(&own_set(b.e(0)).statements[0]) {
        let capable = e.flags & FLAG_CONTACT_CAPABLE != 0;
        assert_eq!(capable, e.ed25519 == b.nodes[0].ed(), "own bit only");
    }
    // A device that cannot receive carries the bit of the others forward as it was published.
    b.e(1).set_offers_capable(true);
    b.e(1).publish_device_set().unwrap();
    b.e(0).set_offers_capable(false);
    b.e(0).publish_device_set().unwrap();
    let entries = entries_of(&own_set(b.e(0)).statements[0]);
    assert!(entries
        .iter()
        .any(|e| e.ed25519 == b.nodes[1].ed() && e.flags & FLAG_CONTACT_CAPABLE != 0));
    assert!(entries
        .iter()
        .any(|e| e.ed25519 == b.nodes[0].ed() && e.flags & FLAG_CONTACT_CAPABLE == 0));
    // Nobody can send to a contact whose devices do not announce it.
    let (_clock, a2, b2) = world(1, 1);
    b2.e(0).set_offers_capable(false);
    let (va, _) = link_up(a2.e(0), b2.e(0));
    assert!(!va.can_send());
}

/// A statement of Léa's space for `n`, signed by `signer`, listing `listed` (indexes into her
/// nodes) and `extra` (devices of nobody). Not put at the relay.
fn crafted_set(b: &Person, signer: usize, n: u64, listed: &[usize], extra: &[[u8; 32]]) -> Vec<u8> {
    let mut entries: Vec<DeviceSetEntry> = listed
        .iter()
        .map(|i| DeviceSetEntry {
            ed25519: b.nodes[*i].ed(),
            x25519: b.nodes[*i].keys().x_public(),
            flags: FLAG_CONTACT_CAPABLE,
        })
        .collect();
    entries.extend(extra.iter().map(|k| DeviceSetEntry {
        ed25519: *k,
        x25519: [8; 32],
        flags: FLAG_CONTACT_CAPABLE,
    }));
    let space = crate::crypto::parse_uuid(&b.space_id, "space").unwrap();
    DeviceSet::sign(&b.nodes[signer].keys(), &space, n, 1_000, &entries)
        .unwrap()
        .to_bytes()
        .to_vec()
}

fn apply_sets(e: &Arc<Engine>, peer: &str, wires: &[Vec<u8>]) -> ContactView {
    let peer = crate::crypto::parse_uuid(peer, "peer").unwrap();
    e.with_crypto(|c, db, a| e.apply_peer_sets(c, db, a, T0, &peer, wires))
        .unwrap()
}

#[test]
fn a_sibling_learns_the_contacts_devices_from_the_record_when_the_anchor_is_no_longer_the_latest_signer(
) {
    let (_clock, a, b) = world(2, 2);
    link_up(a.e(0), b.e(0));
    a.e(0).sync().unwrap();
    // Léa's second device (not the anchor) publishes the next statement before Alex's second
    // device reads anything.
    let n = own_set(b.e(0)).n;
    b.e(1).publish_device_set().unwrap();
    assert!(own_set(b.e(0)).n > n);
    a.e(1).sync().unwrap();
    let v = a.e(1).contact(&b.space_id).unwrap();
    assert!(!v.needs_verification, "continuity from the record");
    assert_eq!(v.devices.len(), 2);
    assert_eq!(
        v.devices.iter().filter(|d| !d.confirmed).count(),
        0,
        "the record confirmed both"
    );
}

#[test]
fn what_the_relay_serves_starts_a_sibling_only_if_the_record_vouches_for_it() {
    let (_clock, a, mut b) = world(2, 2);
    // Léa's space has published a few statements: the exchange presents `n = 3`.
    b.e(0).publish_device_set().unwrap();
    b.e(0).publish_device_set().unwrap();
    link_up(a.e(0), b.e(0));
    let n = own_set(b.e(0)).n;
    assert_eq!(n, 3);
    a.e(0).sync().unwrap();
    a.relay
        .fail_next("contact_device_set", RelayError::api(503, "unavailable"));
    a.e(1).sync().unwrap();
    let peer = b.space_id.clone();
    assert!(a.e(1).contact(&peer).unwrap().needs_verification);
    let stranger = [9u8; 32];
    let third = b.add_device();
    let bad = [
        // A replay of an old statement the anchor signed, that lists a device nobody knows.
        crafted_set(&b, 0, 1, &[0], &[stranger]),
        // The same `n` as the record, with other devices.
        crafted_set(&b, 0, n, &[0], &[stranger]),
        // A newer statement signed by a device the record does not list.
        crafted_set(&b, third, n + 1, &[0, 1, third], &[]),
    ];
    for wire in bad {
        let v = apply_sets(a.e(1), &peer, &[wire]);
        assert!(v.needs_verification, "not a start");
        assert!(v.devices.is_empty());
    }
    // The set the record describes does.
    let stored = own_set(b.e(0)).statements;
    let v = apply_sets(a.e(1), &peer, &stored);
    assert!(!v.needs_verification);
    assert_eq!(v.devices.len(), 2);
    assert_eq!(v.devices.iter().filter(|d| !d.confirmed).count(), 0);
}

#[test]
fn a_suspended_record_with_a_healthy_newer_set_resumes_the_link_here() {
    let (_clock, a, mut b) = world(2, 2);
    let (va, _) = link_up(a.e(0), b.e(0));
    a.e(0).sync().unwrap();
    a.e(1).sync().unwrap();
    let n = own_set(b.e(0)).n;
    b.e(0).publish_device_set().unwrap();
    a.e(1).refresh_contact_devices(&b.space_id).unwrap();
    // Another device of Alex saw a fork of the set `n` and suspended the link.
    let both: Vec<LinkDevice> = [0, 1]
        .iter()
        .map(|i| LinkDevice {
            ed25519: b.nodes[*i].ed(),
            confirmed: true,
        })
        .collect();
    merge(
        a.e(1),
        link_statement(&a, &va, 6_000_000_000_000, 1, LinkState::Suspended, n, both),
    );
    let v = a.e(1).contact(&b.space_id).unwrap();
    assert_eq!(
        v.state,
        ContactState::Suspended,
        "what the record says, for now"
    );
    assert_eq!(
        code_of(a.e(1).confirm_contact_device(&b.space_id, &b.nodes[1].ed())),
        "contact_suspended"
    );
    // This device looks again: its own trust is healthy and newer than the set that was suspended.
    let v = a.e(1).refresh_contact_devices(&b.space_id).unwrap();
    assert_eq!(v.state, ContactState::Active);
    assert_eq!(
        v.generation, 2,
        "a resumption raises the generation to win over the record"
    );
    assert!(v.can_send());
    // It trusts a new device of the contact again.
    b.add_device();
    b.e(0).publish_device_set().unwrap();
    let v = a.e(1).refresh_contact_devices(&b.space_id).unwrap();
    assert_eq!(v.devices.len(), 3);
    assert_eq!(v.devices.iter().filter(|d| !d.confirmed).count(), 0);
    // The other device of Alex follows the record, and keeps what it trusts.
    a.e(1).sync().unwrap();
    a.e(0).sync().unwrap();
    let v = a.e(0).contact(&b.space_id).unwrap();
    assert_eq!(v.state, ContactState::Active);
    assert_eq!(v.generation, 2);
    assert!(!v.devices.is_empty());
}

#[test]
fn a_generation_the_record_cannot_hold_is_refused_before_the_relay_is_asked() {
    let (_clock, a, b) = world(1, 1);
    a.e(0)
        .transport
        .contact_put_link(
            &b.space_id,
            &ContactLinkRequest {
                own_anchor: [1; 32],
                peer_anchor: [2; 32],
                generation: u64::from(u32::MAX),
                state: ContactLinkState::Registered,
            },
        )
        .unwrap();
    let puts = a.relay.count("contact_put_link");
    let (ia, jb) = invite_join(a.e(0), b.e(0), IN_PERSON, IN_PERSON);
    to_prompts(&ia, &jb);
    for x in [&ia, &jb] {
        x.confirm(ContactConfirm::default()).unwrap();
    }
    let err = pump(&ia, &jb, |_, _| false).unwrap_err();
    assert_eq!(err.code(), "invalid_input");
    assert_eq!(a.relay.count("contact_put_link"), puts, "nothing was sent");
    assert!(a.e(0).list_contacts().unwrap().is_empty());
}

#[test]
fn cancelling_while_another_call_registers_the_link_does_not_free_the_device_early() {
    let (_clock, a, b) = world(1, 1);
    let (ia, jb) = invite_join(a.e(0), b.e(0), IN_PERSON, IN_PERSON);
    to_prompts(&ia, &jb);
    for x in [&ia, &jb] {
        x.confirm(ContactConfirm::default()).unwrap();
    }
    // The user presses "Cancel" while the half is being registered, and another exchange is tried.
    let seen: Arc<std::sync::Mutex<Option<&'static str>>> = Arc::default();
    let (ex, engine, slot) = (ia.clone(), a.e(0).clone(), seen.clone());
    a.relay.during_next("contact_put_link", move || {
        ex.cancel();
        *slot.lock().unwrap() = engine
            .start_contact_invite(IN_PERSON)
            .err()
            .map(|e| e.code());
    });
    // Cancelling closed the channel: the other person sees it, whatever was registered here.
    for _ in 0..10 {
        ia.poll(0).unwrap();
        if ia.phase() == ExchangePhase::Done {
            break;
        }
    }
    assert_eq!(ia.phase(), ExchangePhase::Done);
    assert_eq!(*seen.lock().unwrap(), Some("exchange_busy"));
    // The registration ended; the device is free again.
    assert!(a.e(0).start_contact_invite(IN_PERSON).is_ok());
}

#[test]
fn the_contacts_are_read_again_after_a_sync_once_an_hour_and_all_of_them_whatever_fails() {
    let clock = TestClock::new(T0);
    let hub = ContactHub::new();
    let mut a = Person::new(&clock, Some(&hub), 1);
    let mut b = Person::new(&clock, Some(&hub), 1);
    let mut c = Person::new(&clock, Some(&hub), 1);
    a.name = "Alex".into();
    b.name = "Léa".into();
    c.name = "Sam".into();
    a.warm();
    b.warm();
    c.warm();
    link_up(a.e(0), b.e(0));
    link_up(a.e(0), c.e(0));
    let reads = || a.relay.count("contact_device_set");
    let base = reads();
    a.e(0).sync().unwrap();
    assert_eq!(reads(), base, "not due yet: once an hour");
    clock.advance(61 * 60_000);
    a.e(0).sync().unwrap();
    assert_eq!(reads(), base + 2, "due: both contacts");
    a.e(0).sync().unwrap();
    assert_eq!(reads(), base + 2, "and not again at once");
    // One failing read does not stop the others, and is reported at the end.
    a.relay
        .fail_next("contact_device_set", RelayError::api(503, "unavailable"));
    assert!(a.e(0).refresh_contacts().is_err());
    assert_eq!(reads(), base + 4);
}

#[test]
fn a_removed_link_then_an_exchange_with_another_anchor_is_a_new_link_of_a_higher_generation() {
    let (_clock, a, b) = world(1, 2);
    let (first, _) = link_up(a.e(0), b.e(0));
    a.e(0).remove_contact(&b.space_id).unwrap();
    // Léa's second device presents itself: a new anchor, but the old link was removed.
    let (ib, ja) = invite_join(b.e(1), a.e(0), IN_PERSON, IN_PERSON);
    let (pb, pa) = to_prompts(&ib, &ja);
    assert!(
        !pa.reverify && !pb.reverify,
        "a removed link is a plain new link"
    );
    let (_, va) = confirm_both(&ib, &ja, false);
    assert_eq!(va.state, ContactState::Active);
    assert_eq!(va.generation, 2, "above the removed one");
    assert_ne!(va.safety_code, first.safety_code);
    assert_eq!(a.e(0).transport.contact_links().unwrap()[0].generation, 2);
}

// ---------------------------------------------------------------------------------------------
// A device that joins gets the links again, whatever it answered about the history
// ---------------------------------------------------------------------------------------------

#[test]
fn the_links_go_again_to_the_log_when_a_device_joins_and_nothing_is_signed_anew() {
    let (_clock, a, b) = world(1, 1);
    let (view, _) = link_up(a.e(0), b.e(0));
    a.e(0).sync().unwrap();
    // The first statement went out and the outbox is empty.
    let sent = a.e(0).store.read(|db| db.pending_ops()).unwrap();
    assert!(sent.is_empty(), "the outbox is flushed by the sync");
    let stored = a
        .e(0)
        .with_crypto(|c, db, act| {
            let row = db.contact_link(&act.lsk, &peer_bytes(&view.peer_space_id)?)?;
            Ok((row.and_then(|r| r.statement), c.trust.members().len()))
        })
        .unwrap();
    let wire = stored.0.expect("a link keeps its signed statement");

    // A device of Alex joins: the links are queued again, once each, and they are the same bytes.
    let queued = a
        .e(0)
        .with_crypto(|c, db, act| crate::runtime::contacts::republish_links(c, db, act, T0))
        .unwrap();
    assert_eq!(queued, 1);
    let ops = a.e(0).store.read(|db| db.pending_ops()).unwrap();
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0].kind, crate::runtime::store::OpKind::ItemState);
    assert!(
        ops[0]
            .aux
            .as_deref()
            .is_some_and(|aux| aux.windows(wire.len()).any(|w| w == wire.as_slice())),
        "the statement is the one already signed, not a new one"
    );
}

#[test]
fn a_contact_that_missed_a_statement_follows_the_chain_to_a_new_device() {
    let (_clock, a, mut b) = world(1, 1);
    link_up(a.e(0), b.e(0));
    let n = own_set(b.e(0)).n;
    // Léa pairs a new device. Her first device lists it at its next look (the new one's flags are
    // not known yet), then the new device, listed, publishes its own flags: two statements.
    let third = b.add_device();
    b.e(0).refresh_contacts().unwrap();
    assert_eq!(own_set(b.e(0)).n, n + 1);
    // The links reach the new device through the log, as after a pairing.
    b.e(0)
        .with_crypto(|c, db, act| crate::runtime::contacts::republish_links(c, db, act, T0))
        .unwrap();
    b.e(0).sync().unwrap();
    b.e(third).sync().unwrap();
    assert!(
        !b.e(third).list_contacts().unwrap().is_empty(),
        "the new device knows the link"
    );
    b.e(third).refresh_contacts().unwrap();
    let top = own_set(b.e(0));
    assert_eq!(top.n, n + 2);
    assert_eq!(
        DeviceSet::from_bytes(&top.statements[0]).unwrap().signer,
        b.nodes[third].ed()
    );
    // Alex never saw n + 1: the relay serves the chain, so the new device's signature is followed.
    let v = a.e(0).refresh_contact_devices(&b.space_id).unwrap();
    assert_eq!(v.state, ContactState::Active);
    assert!(!v.needs_verification);
    assert_eq!(v.devices.len(), 2);
    assert!(v.devices.iter().all(|d| d.contact_capable));
    // Nothing is stale any more: nobody publishes again.
    b.e(0).refresh_contacts().unwrap();
    b.e(third).refresh_contacts().unwrap();
    assert_eq!(own_set(b.e(0)).n, n + 2);
}

#[test]
fn a_fork_of_the_own_device_set_is_healed_by_a_device_both_statements_list() {
    let (_clock, a, b) = world(1, 2);
    link_up(a.e(0), b.e(0));
    let n = own_set(b.e(0)).n;
    put_set(&b, 0, n + 1, 1_000, &[0, 1]);
    put_set(&b, 1, n + 1, 2_000, &[0, 1]);
    let v = a.e(0).refresh_contact_devices(&b.space_id).unwrap();
    assert_eq!(v.state, ContactState::Suspended);
    // The next look of a device both list publishes the next `n`; the contact resumes the link.
    b.e(0).refresh_contacts().unwrap();
    assert_eq!(own_set(b.e(0)).n, n + 2);
    let v = a.e(0).refresh_contact_devices(&b.space_id).unwrap();
    assert_eq!(v.state, ContactState::Active);
    assert!(!v.needs_verification);
}

#[test]
fn a_failure_of_the_own_device_set_does_not_fail_the_refresh_of_the_contacts() {
    let (_clock, a, b) = world(1, 1);
    link_up(a.e(0), b.e(0));
    a.relay.fail_next(
        "contact_own_device_set",
        RelayError::api(503, "unavailable"),
    );
    a.e(0).refresh_contacts().unwrap();
}
