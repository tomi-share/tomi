//! The core's own contact exchange (`tomi_core::pairing::contact`) against
//! `spec/vectors/contacts-v1/exchange.json` and against the negative cases of
//! `spec/contacts-v1.md` §4 (milestone 3, step 3).
//!
//! `tests/contacts_vectors.rs` checks the vectors against the independent reference; here the same
//! frames are produced and read by `tomi-core`'s state machines. The reference module is included
//! as a **peer simulator**: it seals the crafted bodies of the failure cases under the session keys
//! of the vector, as another implementation would. None of its code computes a result under test.
//!
//! CI entry point: `cargo test -p tomi-core --test contacts_exchange`.

#[path = "common/contacts_reference.rs"]
mod contacts_reference;
#[path = "common/pairing_reference.rs"]
mod pairing_reference;

use std::fs;
use std::path::PathBuf;

use serde_json::Value;

use contacts_reference as c;
use pairing_reference as p;
use pairing_reference::Device;
use tomi_core::contacts::{safety_code, DeviceSet, VerificationLevel};
use tomi_core::pairing::contact::{
    is_valid_presented_name, kat as xkat, presented_name_for_display, weaker_level, ContactEvent,
    ContactInviter, ContactInviterParams, ContactJoiner, ContactJoinerParams, ContactPhase,
    ContactPresentation, ContactStep, ExistingLink, FrameKind, VerificationMode, CONTACT_VERSION,
};
use tomi_core::pairing::{
    self, Inviter, InviterParams, Joiner, JoinerParams, LinkPurpose, PairingCode,
};
use tomi_core::{ContactError, CoreError, DeviceKeys, SpaceKey, TrustStore};

const AUTHORITY: &str = "relay.example.org";
const CHANNEL: &str = "4821";
const ALEX: &str = c::ALEX_SPACE;
const LEA: &str = c::LEA_SPACE;
const T0: u64 = c::T0;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../spec/vectors/contacts-v1")
}

fn load() -> Value {
    serde_json::from_str(&fs::read_to_string(dir().join("exchange.json")).unwrap()).unwrap()
}

fn hx(v: &Value) -> Vec<u8> {
    hex::decode(v.as_str().unwrap()).unwrap()
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn keys_of(d: &Device) -> DeviceKeys {
    DeviceKeys::from_secrets(&d.ed_seed, &d.x_secret).unwrap()
}

/// What a step of a machine gave, as the vectors name it.
fn outcome(r: Result<ContactStep, CoreError>) -> String {
    match r {
        Ok(_) => "ok".to_string(),
        Err(e) => e.code().to_string(),
    }
}

/// The values of one vector run, and the two parties of the trace.
struct Fx {
    v: Value,
    e: c::Exchange,
    vals: c::ExchangeValues,
    alex: [Device; 3],
    lea: [Device; 3],
}

impl Fx {
    fn new() -> Self {
        let e = c::exchange_inputs();
        let vals = c::exchange_values(&e);
        Self {
            v: load(),
            e,
            vals,
            alex: c::alex(),
            lea: c::lea(),
        }
    }

    fn frame(&self, name: &str) -> Vec<u8> {
        hx(&self.v["frames"][name])
    }

    /// The statements of the vector, read by the core.
    fn alex_set(&self) -> DeviceSet {
        DeviceSet::from_bytes(&hx(&self.v["device_sets"]["alex"])).unwrap()
    }

    fn lea_set(&self) -> DeviceSet {
        DeviceSet::from_bytes(&hx(&self.v["device_sets"]["lea"])).unwrap()
    }

    fn inviter_script(&self) -> Vec<Vec<u8>> {
        vec![
            self.e.ranks[0].to_be_bytes().to_vec(),
            self.e.ranks[1].to_be_bytes().to_vec(),
            self.e.sid.to_vec(),
            self.e.ya.to_vec(),
        ]
    }

    fn joiner_script(&self) -> Vec<Vec<u8>> {
        vec![self.e.yb.to_vec()]
    }

    fn present(
        set: DeviceSet,
        name: &str,
        mode: VerificationMode,
        reverify: bool,
    ) -> ContactPresentation {
        ContactPresentation {
            device_set: set,
            presented_name: name.to_string(),
            mode,
            reverify,
            existing_links: Vec::new(),
        }
    }

    fn alex_presentation(&self, mode: VerificationMode, reverify: bool) -> ContactPresentation {
        Self::present(self.alex_set(), "Alex", mode, reverify)
    }

    fn lea_presentation(&self, mode: VerificationMode, reverify: bool) -> ContactPresentation {
        Self::present(self.lea_set(), "Léa D.", mode, reverify)
    }

    fn inviter_with(&self, presentation: ContactPresentation, keys: &Device) -> ContactInviter {
        xkat::inviter_start(
            ContactInviterParams {
                relay_authority: AUTHORITY.to_string(),
                channel_id: CHANNEL.to_string(),
                presentation,
            },
            &keys_of(keys),
            self.inviter_script(),
        )
        .unwrap()
    }

    fn joiner_with_code(
        &self,
        code: PairingCode,
        presentation: ContactPresentation,
        keys: &Device,
    ) -> ContactJoiner {
        xkat::joiner_new(
            ContactJoinerParams {
                relay_authority: AUTHORITY.to_string(),
                code,
                presentation,
            },
            &keys_of(keys),
            self.joiner_script(),
        )
        .unwrap()
    }

    fn code(&self) -> PairingCode {
        PairingCode::parse("4821-crayon-renard").unwrap()
    }

    /// Alex (A1, anchor, declares in person) and Léa (L1, anchor, declares a live call), as in the
    /// vector.
    fn alex_inviter(&self) -> ContactInviter {
        self.inviter_with(
            self.alex_presentation(VerificationMode::InPerson, false),
            &self.alex[0],
        )
    }

    fn lea_joiner(&self) -> ContactJoiner {
        self.joiner_with_code(
            self.code(),
            self.lea_presentation(VerificationMode::Remote, false),
            &self.lea[0],
        )
    }

    /// Léa's machine after `commit` (its `share` is the vector's).
    fn lea_after_commit(&self) -> ContactJoiner {
        let mut j = self.lea_joiner();
        let step = j.receive(&self.frame("commit")).unwrap();
        assert_eq!(step.send.unwrap(), self.frame("share"));
        j
    }

    /// A `reveal` frame as another implementation would write it: `Ya` and `body` sealed under the
    /// vector's `K_I`.
    fn reveal_with(&self, body: &[u8]) -> Vec<u8> {
        c::xchg_frame(
            0x03,
            &[
                self.vals.ya_pub.as_slice(),
                &c::xchg_seal(&self.vals.keys, 0x03, &self.e.sid, body),
            ]
            .concat(),
        )
    }

    /// A `joiner_hello` frame sealed under the vector's `K_J`.
    fn joiner_hello_with(&self, body: &[u8]) -> Vec<u8> {
        c::xchg_frame(
            0x04,
            &c::xchg_seal(&self.vals.keys, 0x04, &self.e.sid, body),
        )
    }

    /// Alex's machine after `share` and `reveal` (its `reveal` is the vector's).
    fn alex_after_reveal(&self) -> ContactInviter {
        let mut i = self.alex_inviter();
        let step = i.receive(&self.frame("share")).unwrap();
        assert_eq!(step.send.unwrap(), self.frame("reveal"));
        i
    }

    fn proof_ctx(&self, sender_role: u8) -> c::ProofCtx {
        c::ProofCtx {
            sid: self.e.sid,
            ya: self.vals.ya_pub,
            yb: self.vals.yb_pub,
            sender_role,
        }
    }
}

/// Runs the first three frames between two machines and returns what was deposited.
struct Handshake {
    commit: Vec<u8>,
    share: Vec<u8>,
    reveal: Vec<u8>,
    joiner_hello: Vec<u8>,
}

fn handshake(inviter: &mut ContactInviter, joiner: &mut ContactJoiner) -> Handshake {
    let commit = inviter.commit_frame().to_vec();
    let share = joiner.receive(&commit).unwrap();
    assert_eq!(share.event, ContactEvent::Shared);
    let share = share.send.unwrap();
    let reveal = inviter.receive(&share).unwrap();
    assert_eq!(reveal.event, ContactEvent::Revealed);
    let reveal = reveal.send.unwrap();
    let hello = joiner.receive(&reveal).unwrap();
    assert_eq!(hello.event, ContactEvent::PeerHello);
    let joiner_hello = hello.send.unwrap();
    let got = inviter.receive(&joiner_hello).unwrap();
    assert_eq!(got.event, ContactEvent::PeerHello);
    assert!(got.send.is_none());
    Handshake {
        commit,
        share,
        reveal,
        joiner_hello,
    }
}

// ---------------------------------------------------------------------------
// The whole trace
// ---------------------------------------------------------------------------

#[test]
fn core_exchange_trace_replays_the_vector_byte_for_byte() {
    let fx = Fx::new();
    let mut inviter = fx.alex_inviter();
    let mut joiner = fx.lea_joiner();
    assert_eq!(inviter.phase(), ContactPhase::AwaitShare);
    assert_eq!(joiner.phase(), ContactPhase::AwaitCommit);
    // The code the vector uses, and the first frame.
    assert_eq!(
        inviter.code().unwrap().to_code_string(),
        "4821-crayon-renard"
    );
    assert_eq!(inviter.commit_frame(), fx.frame("commit"));
    assert_eq!(inviter.commit_frame().len(), 50);
    assert!(inviter.prompt().is_none() && joiner.prompt().is_none());

    let hs = handshake(&mut inviter, &mut joiner);
    assert_eq!(hs.commit, fx.frame("commit"));
    assert_eq!(hs.share, fx.frame("share"));
    assert_eq!(hs.share.len(), 34);
    assert_eq!(hs.reveal, fx.frame("reveal"));
    assert_eq!(hs.joiner_hello, fx.frame("joiner_hello"));
    assert_eq!(inviter.phase(), ContactPhase::AwaitConfirmations);
    assert_eq!(joiner.phase(), ContactPhase::AwaitConfirmations);

    // What each user compares: the same six digits and the same safety code.
    let pi = inviter.prompt().unwrap().clone();
    let pj = joiner.prompt().unwrap().clone();
    let sas = s(&fx.v["values"]["SAS"]);
    assert_eq!(sas, "969943");
    assert_eq!(pi.sas.digits(), sas);
    assert_eq!(pj.sas.digits(), sas);
    assert_eq!(pi.sas.grouped(), "969 943");
    let code = s(&fx.v["link"]["safety_code"]);
    assert_eq!(code, "9257 6426 4818 1552 7200");
    assert_eq!(pi.safety_code, code);
    assert_eq!(pj.safety_code, code);
    // The level is the weaker declaration: Alex in person, Léa a live call.
    assert_eq!(pi.level, VerificationLevel::Remote);
    assert_eq!(pj.level, VerificationLevel::Remote);
    assert!(s(&fx.v["link"]["level"]).starts_with("remote"));
    assert_eq!(pi.presented_name, "Léa D.");
    assert_eq!(pj.presented_name, "Alex");
    assert!(!pi.reverify && !pj.reverify);
    assert!(!pi.full_code_required && !pj.full_code_required);
    // Each side pinned the other's space and anchor.
    assert_eq!(
        pi.peer_space_id,
        *uuid::Uuid::parse_str(LEA).unwrap().as_bytes()
    );
    assert_eq!(pi.peer_anchor, fx.lea[0].ed_pk);
    assert_eq!(
        pj.peer_space_id,
        *uuid::Uuid::parse_str(ALEX).unwrap().as_bytes()
    );
    assert_eq!(pj.peer_anchor, fx.alex[0].ed_pk);
    assert_eq!((pi.peer_device_count, pj.peer_device_count), (2, 2));
    // The pins are those of the vector, and the code is the one of `contacts::safety`.
    assert_eq!(
        hex::encode(tomi_core::contacts::pin(&pj.peer_space_id, &pj.peer_anchor)),
        s(&fx.v["link"]["pin_alex"])
    );
    assert_eq!(
        hex::encode(tomi_core::contacts::pin(&pi.peer_space_id, &pi.peer_anchor)),
        s(&fx.v["link"]["pin_lea"])
    );

    // Nothing is sent before a user confirmed; neither side is done.
    assert!(inviter.finish().is_err() && joiner.finish().is_err());

    // The confirm frames are the vector's, whoever confirms first.
    let jc = joiner.confirm(false).unwrap();
    assert_eq!(jc.event, ContactEvent::Confirmed);
    assert_eq!(jc.send.as_deref().unwrap(), fx.frame("joiner_confirm"));
    assert_eq!(jc.send.as_ref().unwrap().len(), 22);
    // Léa confirmed, Alex's user has not: the machine still waits, `finish` refuses.
    let got = inviter.receive(&jc.send.unwrap()).unwrap();
    assert_eq!(got.event, ContactEvent::PeerConfirmed);
    assert_eq!(inviter.phase(), ContactPhase::AwaitConfirmations);
    assert!(inviter.finish().is_err());
    let ic = inviter.confirm(false).unwrap();
    assert_eq!(ic.send.as_deref().unwrap(), fx.frame("inviter_confirm"));
    assert_eq!(inviter.phase(), ContactPhase::Done);
    // Léa's machine has sent but not received: not done yet.
    assert_eq!(joiner.phase(), ContactPhase::AwaitConfirmations);
    assert!(joiner.finish().is_err());
    let got = joiner.receive(&ic.send.unwrap()).unwrap();
    assert_eq!(got.event, ContactEvent::PeerConfirmed);
    assert_eq!(joiner.phase(), ContactPhase::Done);

    // The two outcomes: the pins, the first accepted set (confirmed by the exchange itself), the
    // level, the safety code.
    let oi = inviter.finish().unwrap();
    let oj = joiner.finish().unwrap();
    assert_eq!(oi.presented_name, "Léa D.");
    assert_eq!(oj.presented_name, "Alex");
    assert_eq!(oi.accepted_set.to_bytes(), fx.lea_set().to_bytes());
    assert_eq!(oj.accepted_set.to_bytes(), fx.alex_set().to_bytes());
    assert_eq!(oi.accepted_set.n, 1);
    assert!(oi.accepted_set.entries.iter().all(|e| e.confirmed));
    assert!(oj.accepted_set.entries.iter().all(|e| e.confirmed));
    assert_eq!(oi.accepted_set.entries.len(), 2);
    assert_eq!(
        (oi.level, oj.level),
        (VerificationLevel::Remote, VerificationLevel::Remote)
    );
    assert_eq!(oi.safety_code, code);
    assert_eq!(oj.safety_code, code);
    assert!(!oi.reverify && !oj.reverify);
    assert_eq!(oi.peer_anchor, fx.lea[0].ed_pk);
    assert_eq!(oj.peer_anchor, fx.alex[0].ed_pk);
    // The core's safety code of the pins equals the vector's, and does not depend on the order.
    let pin_a = tomi_core::contacts::pin(&oj.peer_space_id, &oj.peer_anchor);
    let pin_l = tomi_core::contacts::pin(&oi.peer_space_id, &oi.peer_anchor);
    assert_eq!(safety_code(&pin_a, &pin_l), code);
    assert_eq!(safety_code(&pin_l, &pin_a), code);

    // Once over, nothing more happens: a frame is ignored, the outcome is taken once, the code is gone.
    assert_eq!(
        inviter.receive(&[0u8; 3]).unwrap().event,
        ContactEvent::Ignored
    );
    assert_eq!(
        joiner.receive(&hs.commit).unwrap().event,
        ContactEvent::Ignored
    );
    assert!(inviter.finish().is_err() && joiner.finish().is_err());
    assert!(inviter.code().is_none());
    assert_eq!(inviter.phase(), ContactPhase::Done);
}

#[test]
fn core_confirmations_come_in_either_order_and_never_before_the_user() {
    let fx = Fx::new();
    // The peer's confirm arrives before this user confirmed: it is kept, nothing is sent.
    let mut inviter = fx.alex_inviter();
    let mut joiner = fx.lea_joiner();
    handshake(&mut inviter, &mut joiner);
    let jc = joiner.confirm(false).unwrap().send.unwrap();
    let ic = inviter.confirm(false).unwrap().send.unwrap();
    // Each receives the other's after having confirmed itself.
    assert_eq!(
        joiner.receive(&ic).unwrap().event,
        ContactEvent::PeerConfirmed
    );
    assert_eq!(
        inviter.receive(&jc).unwrap().event,
        ContactEvent::PeerConfirmed
    );
    assert_eq!(inviter.phase(), ContactPhase::Done);
    assert_eq!(joiner.phase(), ContactPhase::Done);
    assert!(inviter.finish().is_ok() && joiner.finish().is_ok());

    // Inviter first on the wire; Léa's user has not confirmed when Alex's frame arrives.
    let mut inviter = fx.alex_inviter();
    let mut joiner = fx.lea_joiner();
    handshake(&mut inviter, &mut joiner);
    let ic = inviter.confirm(false).unwrap().send.unwrap();
    let got = joiner.receive(&ic).unwrap();
    assert_eq!(got.event, ContactEvent::PeerConfirmed);
    assert!(got.send.is_none());
    assert_eq!(joiner.phase(), ContactPhase::AwaitConfirmations);
    assert!(joiner.finish().is_err());
    let jc = joiner.confirm(false).unwrap().send.unwrap();
    assert_eq!(joiner.phase(), ContactPhase::Done);
    inviter.receive(&jc).unwrap();
    assert_eq!(inviter.phase(), ContactPhase::Done);
    assert!(inviter.finish().is_ok() && joiner.finish().is_ok());

    // A user confirms once; a second copy of the peer's confirm is a violation.
    let mut inviter = fx.alex_inviter();
    let mut joiner = fx.lea_joiner();
    handshake(&mut inviter, &mut joiner);
    let jc = joiner.confirm(false).unwrap().send.unwrap();
    assert_eq!(joiner.confirm(false).unwrap_err().code(), "invalid_input");
    inviter.receive(&jc).unwrap();
    assert_eq!(inviter.receive(&jc).unwrap_err().code(), "pairing_failed");
    assert_eq!(inviter.phase(), ContactPhase::Failed);

    // No confirm before the other side's hello was verified.
    let mut inviter = fx.alex_inviter();
    assert_eq!(inviter.confirm(false).unwrap_err().code(), "invalid_input");
    let mut joiner = fx.lea_joiner();
    assert_eq!(joiner.confirm(false).unwrap_err().code(), "invalid_input");
}

#[test]
fn core_confirm_frames_are_authenticated_typed_and_exact() {
    let fx = Fx::new();
    let keys = &fx.vals.keys;
    let sid = &fx.e.sid;
    let confirm_frame = |t: u8, body: &[u8]| c::xchg_frame(t, &c::xchg_seal(keys, t, sid, body));
    let ready_joiner = || {
        let mut j = fx.lea_after_commit();
        let reveal = fx.frame("reveal");
        j.receive(&reveal).unwrap();
        j
    };
    // The good one, for reference.
    assert_eq!(
        confirm_frame(0x06, &c::confirm_body()),
        fx.frame("inviter_confirm")
    );
    let mut j = ready_joiner();
    assert_eq!(
        j.receive(&fx.frame("inviter_confirm")).unwrap().event,
        ContactEvent::PeerConfirmed
    );
    // A flipped bit anywhere fails (the box is authenticated).
    let good = fx.frame("inviter_confirm");
    for i in 2..good.len() {
        let mut bad = good.clone();
        bad[i] ^= 1;
        assert_eq!(
            outcome(ready_joiner().receive(&bad)),
            "pairing_failed",
            "byte {i}"
        );
    }
    // The wrong type for this direction: Léa's own frame fed to Léa; Alex's key and counter.
    assert_eq!(
        outcome(ready_joiner().receive(&fx.frame("joiner_confirm"))),
        "pairing_failed"
    );
    // The body must be exactly tag 0x01 = 0x01 (a refusal is the absence of the frame).
    for body in [
        p::tlv(&[(0x01, &[0x00])]),
        p::tlv(&[(0x01, &[0x01, 0x01])]),
        p::tlv(&[(0x02, &[0x01])]),
        Vec::new(),
    ] {
        assert_eq!(
            outcome(ready_joiner().receive(&confirm_frame(0x06, &body))),
            "pairing_failed",
            "{}",
            hex::encode(&body)
        );
    }
    // A critical tag in a confirm body is unsupported, as anywhere.
    let body = p::tlv(&[(0x01, &[0x01]), (0x80, &[0x00])]);
    assert_eq!(
        outcome(ready_joiner().receive(&confirm_frame(0x06, &body))),
        "pairing_unsupported"
    );
    // An unknown tag below 0x80 is ignored.
    let body = p::tlv(&[(0x01, &[0x01]), (0x07, &[0x00])]);
    assert_eq!(
        outcome(ready_joiner().receive(&confirm_frame(0x06, &body))),
        "ok"
    );
    // The inviter side too: only `joiner_confirm`, sealed under K_J, counter 1.
    let ready_inviter = || {
        let mut i = fx.alex_after_reveal();
        i.receive(&fx.frame("joiner_hello")).unwrap();
        i
    };
    assert_eq!(
        outcome(ready_inviter().receive(&fx.frame("joiner_confirm"))),
        "ok"
    );
    assert_eq!(
        outcome(ready_inviter().receive(&fx.frame("inviter_confirm"))),
        "pairing_failed"
    );
}

// ---------------------------------------------------------------------------
// Domain separation and the labels
// ---------------------------------------------------------------------------

#[test]
fn core_domain_separation_pairing_and_contact_isk_differ() {
    let fx = Fx::new();
    let v = &fx.v;
    let e = &fx.e;
    // The labels, as the vector lists them.
    assert_eq!(
        hex::encode(xkat::channel_identifier(
            LinkPurpose::Contact,
            AUTHORITY,
            CHANNEL
        )),
        s(&v["values"]["CI"])
    );
    let (ada, adb) = xkat::associated_data(LinkPurpose::Contact);
    assert_eq!(hex::encode(&ada), s(&v["values"]["ADa"]));
    assert_eq!(hex::encode(&adb), s(&v["values"]["ADb"]));
    assert_eq!(*ada.last().unwrap(), CONTACT_VERSION);
    let (pada, padb) = xkat::associated_data(LinkPurpose::Pair);
    assert_eq!(*pada.last().unwrap(), pairing::PAIR_VERSION);
    assert_ne!(ada, pada);
    assert_ne!(adb, padb);
    assert_ne!(
        xkat::channel_identifier(LinkPurpose::Pair, AUTHORITY, CHANNEL),
        xkat::channel_identifier(LinkPurpose::Contact, AUTHORITY, CHANNEL)
    );

    // The same code, `sid`, `ya`, `yb`: two protocols, two session keys.
    let run = |purpose| {
        xkat::cpace_trace(purpose, AUTHORITY, CHANNEL, e.ranks, &e.sid, &e.ya, &e.yb).unwrap()
    };
    let contact = run(LinkPurpose::Contact);
    let pairing = run(LinkPurpose::Pair);
    assert_eq!(
        hex::encode(&contact.generator_string),
        s(&v["values"]["gen_str"])
    );
    assert_eq!(hex::encode(contact.ya_public), s(&v["values"]["Ya"]));
    assert_eq!(hex::encode(contact.yb_public), s(&v["values"]["Yb"]));
    assert_eq!(contact.isk_initiator, contact.isk_responder);
    assert_eq!(
        hex::encode(&contact.isk_initiator),
        s(&v["domain_separation"]["contact_ISK"])
    );
    assert_eq!(hex::encode(&contact.isk_initiator), s(&v["values"]["ISK"]));
    assert_eq!(
        hex::encode(&pairing.isk_initiator),
        s(&v["domain_separation"]["pairing_ISK_same_inputs"])
    );
    assert_eq!(v["domain_separation"]["differ"], Value::Bool(true));
    assert_ne!(contact.isk_initiator, pairing.isk_initiator);
    // Not even the generator is shared: the label of `CI` is in it.
    assert_ne!(contact.generator_string, pairing.generator_string);
    assert_ne!(contact.ya_public, pairing.ya_public);
}

#[test]
fn core_keys_of_a_pairing_session_do_not_open_a_contact_box() {
    let fx = Fx::new();
    // Positive control: under the contact K_I the box opens (the whole trace does).
    let mut j = fx.lea_after_commit();
    let hello = hx(&fx.v["bodies"]["inviter_hello"]);
    assert_eq!(outcome(j.receive(&fx.reveal_with(&hello))), "ok");
    // The same body sealed under the key a pairing session derives from the same inputs.
    let pairing_k_i: [u8; 32] = hx(&fx.v["domain_separation"]["pairing_K_I"])
        .try_into()
        .unwrap();
    assert_ne!(pairing_k_i, fx.vals.keys.k_i);
    let boxed = p::xc_seal(
        &pairing_k_i,
        &p::nonce(0),
        &c::xchg_aad(0x03, &fx.e.sid),
        &hello,
    );
    let frame = c::xchg_frame(0x03, &[fx.vals.ya_pub.as_slice(), &boxed].concat());
    let mut j = fx.lea_after_commit();
    assert_eq!(outcome(j.receive(&frame)), "pairing_failed");
    assert_eq!(j.phase(), ContactPhase::Failed);
    // The key of the contact session, but the pairing AAD (label and version): fails as well.
    let mut pairing_aad = b"tomi/v1/aad/pair".to_vec();
    pairing_aad.extend_from_slice(&[0, 1, 3]);
    pairing_aad.extend_from_slice(&fx.e.sid);
    let boxed = p::xc_seal(&fx.vals.keys.k_i, &p::nonce(0), &pairing_aad, &hello);
    let frame = c::xchg_frame(0x03, &[fx.vals.ya_pub.as_slice(), &boxed].concat());
    assert_eq!(
        outcome(fx.lea_after_commit().receive(&frame)),
        "pairing_failed"
    );
}

// ---------------------------------------------------------------------------
// The failure cases of the vector
// ---------------------------------------------------------------------------

/// Léa's machine for a case: its own space is the case's `own_space`.
fn joiner_for_own_space(fx: &Fx, own_space: &str) -> ContactJoiner {
    if own_space == LEA {
        return fx.lea_joiner();
    }
    assert_eq!(own_space, ALEX, "the cases use two spaces");
    // Another device of Alex's space: it presents its own statement, so it is its own anchor.
    let a2 = &fx.alex[1];
    let set = c::device_set(
        a2,
        ALEX,
        2,
        T0,
        &[c::entry(&fx.alex[0], 1), c::entry(a2, 1)],
    );
    fx.joiner_with_code(
        fx.code(),
        Fx::present(
            DeviceSet::from_bytes(&set).unwrap(),
            "Alex (other device)",
            VerificationMode::Remote,
            false,
        ),
        a2,
    )
}

#[test]
fn core_every_failure_case_of_the_vector_replays() {
    let fx = Fx::new();
    let cases = fx.v["failures"].as_array().unwrap();
    assert_eq!(cases.len(), 21);
    let mut replayed = Vec::new();
    for case in cases {
        let id = s(&case["id"]);
        let want = s(&case["expect"]);
        let input = &case["input"];
        let got = match id {
            // A pairing frame fed to a contact machine, as the first frame.
            "pairing_share_into_contact_inviter" => {
                assert_eq!(input["first"], Value::Bool(true));
                let frame = hx(&input["frame"]);
                assert_eq!(frame[0], pairing::PAIR_VERSION);
                let mut i = fx.alex_inviter();
                let r = outcome(i.receive(&frame));
                assert_eq!(i.phase(), ContactPhase::Failed);
                // The joiner too, whatever the type.
                assert_eq!(outcome(fx.lea_joiner().receive(&frame)), r);
                r
            }
            // The OLD INVITER: a PAIR_VERSION 1 inviter fed a contact `share`.
            "contact_share_into_pairing_inviter" => {
                let frame = hx(&input["frame"]);
                assert_eq!(frame[0], CONTACT_VERSION);
                outcome_pairing_inviter(&frame)
            }
            "contact_commit_into_pairing_joiner" => {
                let frame = hx(&input["frame"]);
                assert_eq!(frame[0], CONTACT_VERSION);
                outcome_pairing_joiner(&frame)
            }
            "contact_frame_in_pairing_not_first" => {
                assert_eq!(input["first"], Value::Bool(false));
                let mut i = fx.alex_after_reveal();
                outcome(i.receive(&hx(&input["frame"])))
            }
            "wrong_code" => {
                // The joiner typed other words: the box of the first frame does not open.
                let ranks = input["ranks_used"].as_array().unwrap();
                let (r0, r1) = (
                    ranks[0].as_u64().unwrap() as u16,
                    ranks[1].as_u64().unwrap() as u16,
                );
                assert_ne!([r0, r1], fx.e.ranks);
                let code = PairingCode::parse(&format!(
                    "{CHANNEL}-{}-{}",
                    pairing::word(r0).unwrap(),
                    pairing::word(r1).unwrap()
                ))
                .unwrap();
                let mut j = fx.joiner_with_code(
                    code,
                    fx.lea_presentation(VerificationMode::Remote, false),
                    &fx.lea[0],
                );
                let share = j.receive(&fx.frame("commit")).unwrap().send.unwrap();
                // Other words give another generator: another share.
                assert_ne!(share, fx.frame("share"));
                assert_eq!(hx(&input["frame_box"]), fx.frame("reveal")[34..].to_vec());
                outcome(j.receive(&fx.frame("reveal")))
            }
            "pairing_keys_do_not_open_contact_box" => {
                // The box of the vector opens under the contact keys only (positive control)...
                let mut j = fx.lea_after_commit();
                assert_eq!(hx(&input["frame_box"]), fx.frame("reveal")[34..].to_vec());
                assert_eq!(outcome(j.receive(&fx.frame("reveal"))), "ok");
                // ...and the same hello sealed under the key a pairing session derives from the
                // same inputs is refused by the machine.
                let pairing_k_i: [u8; 32] = hx(&fx.v["domain_separation"]["pairing_K_I"])
                    .try_into()
                    .unwrap();
                let hello = hx(&fx.v["bodies"]["inviter_hello"]);
                let boxed = p::xc_seal(
                    &pairing_k_i,
                    &p::nonce(0),
                    &c::xchg_aad(0x03, &fx.e.sid),
                    &hello,
                );
                let frame = c::xchg_frame(0x03, &[fx.vals.ya_pub.as_slice(), &boxed].concat());
                let mut j = fx.lea_after_commit();
                let r = outcome(j.receive(&frame));
                assert_eq!(j.phase(), ContactPhase::Failed);
                r
            }
            _ => {
                // A `ContactHello` read by Léa's machine.
                assert_eq!(s(&case["receiver"]), "contact_machine", "{id}");
                let body = hx(&input["body"]);
                let ctx = &input["ctx"];
                assert_eq!(hx(&ctx["sid"]), fx.e.sid.to_vec(), "{id}");
                assert_eq!(hx(&ctx["ya"]), fx.vals.ya_pub.to_vec(), "{id}");
                assert_eq!(hx(&ctx["yb"]), fx.vals.yb_pub.to_vec(), "{id}");
                assert_eq!(ctx["sender_role"].as_u64(), Some(0), "{id}");
                let mut j = joiner_for_own_space(&fx, s(&input["own_space"]));
                let share = j.receive(&fx.frame("commit")).unwrap().send.unwrap();
                assert_eq!(share, fx.frame("share"), "{id}");
                let r = j.receive(&fx.reveal_with(&body));
                match &r {
                    Ok(step) => {
                        assert_eq!(step.event, ContactEvent::PeerHello, "{id}");
                        assert_eq!(j.prompt().unwrap().presented_name, "Alex", "{id}");
                        assert_eq!(j.phase(), ContactPhase::AwaitConfirmations, "{id}");
                    }
                    Err(_) => {
                        assert_eq!(j.phase(), ContactPhase::Failed, "{id}");
                        assert!(j.prompt().is_none(), "{id}");
                    }
                }
                outcome(r)
            }
        };
        assert_eq!(got, want, "{id}");
        replayed.push(id.to_string());
    }
    replayed.sort();
    replayed.dedup();
    assert_eq!(replayed.len(), 21, "every case replayed once");
}

fn pairing_inviter_fixture() -> (Inviter, DeviceKeys, TrustStore) {
    let a1 = c::alex();
    let keys = keys_of(&a1[0]);
    let trust = TrustStore::new(ALEX, &keys.public(), 1).unwrap();
    let inviter = Inviter::start(
        InviterParams {
            relay_authority: AUTHORITY.to_string(),
            channel_id: CHANNEL.to_string(),
            device_name: "Desktop".to_string(),
            platform: "windows".to_string(),
            history_offer: None,
        },
        &keys,
        &trust,
    )
    .unwrap();
    (inviter, keys, trust)
}

/// A `PAIR_VERSION` 1 inviter, waiting for `share`, receives `frame`: the answer, after checking
/// that it never reaches `provision`.
fn outcome_pairing_inviter(frame: &[u8]) -> String {
    let (mut inviter, keys, trust) = pairing_inviter_fixture();
    let r = inviter.receive(frame);
    let got = match &r {
        Ok(_) => "ok".to_string(),
        Err(e) => e.code().to_string(),
    };
    assert_eq!(inviter.phase(), pairing::InviterPhase::Failed);
    // It sends nothing and never builds a provisioning batch.
    assert!(r.is_err());
    assert!(!inviter.ready_to_provision());
    assert!(inviter.sas().is_none() && inviter.peer().is_none() && inviter.code().is_none());
    let space_key = SpaceKey::from_bytes(1, &[7u8; 32]).unwrap();
    assert!(inviter.provision(&keys, &trust, &space_key, T0).is_err());
    assert!(inviter.finish().is_err());
    // Whatever follows (even a real pairing frame) is a failure too.
    assert_eq!(
        inviter.receive(&[1, 2]).unwrap_err().code(),
        "pairing_failed"
    );
    got
}

fn outcome_pairing_joiner(frame: &[u8]) -> String {
    let mut joiner = Joiner::new(JoinerParams {
        relay_authority: AUTHORITY.to_string(),
        code: PairingCode::parse("4821-crayon-renard").unwrap(),
        device_name: "Phone".to_string(),
        platform: "android".to_string(),
    })
    .unwrap();
    let r = joiner.receive(frame);
    let got = match &r {
        Ok(_) => "ok".to_string(),
        Err(e) => e.code().to_string(),
    };
    assert_eq!(joiner.phase(), pairing::JoinerPhase::Failed);
    assert!(joiner.sas().is_none() && joiner.inviter().is_none());
    assert!(joiner.take_provision().is_err());
    got
}

// ---------------------------------------------------------------------------
// Cross-protocol: neither side can be driven by the other
// ---------------------------------------------------------------------------

#[test]
fn core_pairing_machines_fed_contact_frames_fail_on_the_first_frame() {
    let fx = Fx::new();
    // Every frame of the exchange: the old inviter and the old joiner fail at once, with
    // `pairing_unsupported`, and nothing is sent.
    for name in [
        "commit",
        "share",
        "reveal",
        "joiner_hello",
        "joiner_confirm",
        "inviter_confirm",
    ] {
        let frame = fx.frame(name);
        assert_eq!(frame[0], 0xc1);
        assert_eq!(
            outcome_pairing_inviter(&frame),
            "pairing_unsupported",
            "{name}"
        );
        assert_eq!(
            outcome_pairing_joiner(&frame),
            "pairing_unsupported",
            "{name}"
        );
    }
    // The type of a contact frame that a pairing machine would otherwise accept in that place:
    // the pairing inviter waits for `share` (0x02), the joiner for `commit` (0x01).
    assert_eq!(FrameKind::Share.byte(), 0x02);
    assert_eq!(FrameKind::Commit.byte(), 0x01);
    // A pairing inviter that went on past `share` is not driven by contact frames either: a
    // contact frame is a violation there (not the first one).
    let mut inviter = pairing_inviter_fixture().0;
    let first = inviter.receive(&fx.frame("share")).unwrap_err();
    assert_eq!(first.code(), "pairing_unsupported");
    assert_eq!(
        inviter.receive(&fx.frame("share")).unwrap_err().code(),
        "pairing_failed"
    );
}

#[test]
fn core_contact_machines_fed_pairing_frames_fail() {
    let fx = Fx::new();
    // A real pairing session's first frames: a pairing `commit` for a contact joiner, a pairing
    // `share` for a contact inviter.
    let (pairing_inviter, _, _) = pairing_inviter_fixture();
    let pairing_commit = pairing_inviter.commit_frame().to_vec();
    assert_eq!(pairing_commit[0], pairing::PAIR_VERSION);
    assert_eq!(pairing_commit.len(), 50);
    let mut j = fx.lea_joiner();
    assert_eq!(outcome(j.receive(&pairing_commit)), "pairing_unsupported");
    assert_eq!(j.phase(), ContactPhase::Failed);
    assert!(j.prompt().is_none());
    // Nothing is sent: a failed machine stays failed.
    assert_eq!(outcome(j.receive(&fx.frame("commit"))), "pairing_failed");
    let mut pairing_share = vec![pairing::PAIR_VERSION, 0x02];
    pairing_share.extend_from_slice(&fx.vals.yb_pub);
    let mut i = fx.alex_inviter();
    assert_eq!(outcome(i.receive(&pairing_share)), "pairing_unsupported");
    assert_eq!(i.phase(), ContactPhase::Failed);
    assert!(i.code().is_none());
    // A version byte that is neither: unsupported when first, as well.
    for version in [0x00u8, 0x02, 0xc0, 0xc2, 0xff] {
        let mut frame = fx.frame("commit");
        frame[0] = version;
        assert_eq!(
            outcome(fx.lea_joiner().receive(&frame)),
            "pairing_unsupported",
            "{version:#04x}"
        );
    }
    // A pairing frame after a valid first one is a violation.
    let mut i = fx.alex_after_reveal();
    assert_eq!(outcome(i.receive(&pairing_share)), "pairing_failed");
    let mut j = fx.lea_after_commit();
    let mut pairing_reveal = fx.frame("reveal");
    pairing_reveal[0] = pairing::PAIR_VERSION;
    assert_eq!(outcome(j.receive(&pairing_reveal)), "pairing_failed");
    // Empty and one-byte frames.
    assert_eq!(outcome(fx.alex_inviter().receive(&[])), "pairing_failed");
    assert_eq!(outcome(fx.lea_joiner().receive(&[0xc1])), "pairing_failed");
}

#[test]
fn core_no_frame_type_above_0x06_and_no_frame_out_of_turn() {
    let fx = Fx::new();
    // `provision` (pairing 0x06) and `joiner_ack` (0x07) do not exist: the contact types stop at 0x06.
    assert_eq!(FrameKind::from_byte(0x06), Some(FrameKind::InviterConfirm));
    for t in 0x07..=0xffu8 {
        assert_eq!(FrameKind::from_byte(t), None);
    }
    assert_eq!(FrameKind::from_byte(0x00), None);
    let types = [0x00u8, 0x07, 0x08, 0x10, 0x7f, 0x80, 0xc1, 0xff];
    // Every phase of both machines refuses them, with a payload of any size.
    for t in types {
        for payload in [&[][..], &[0u8; 32][..], &[0u8; 60][..]] {
            let frame = c::xchg_frame(t, payload);
            // Inviter, awaiting share.
            assert_eq!(outcome(fx.alex_inviter().receive(&frame)), "pairing_failed");
            // Inviter, awaiting joiner_hello.
            assert_eq!(
                outcome(fx.alex_after_reveal().receive(&frame)),
                "pairing_failed"
            );
            // Inviter, awaiting the confirmations.
            let mut i = fx.alex_after_reveal();
            i.receive(&fx.frame("joiner_hello")).unwrap();
            assert_eq!(outcome(i.receive(&frame)), "pairing_failed");
            // Joiner, awaiting commit and reveal.
            assert_eq!(outcome(fx.lea_joiner().receive(&frame)), "pairing_failed");
            assert_eq!(
                outcome(fx.lea_after_commit().receive(&frame)),
                "pairing_failed"
            );
            // Joiner, awaiting the confirmations.
            let mut j = fx.lea_after_commit();
            j.receive(&fx.frame("reveal")).unwrap();
            assert_eq!(outcome(j.receive(&frame)), "pairing_failed");
        }
    }
    // Frames of the right protocol, out of turn: any other type, in every phase.
    let all = [
        "commit",
        "share",
        "reveal",
        "joiner_hello",
        "joiner_confirm",
        "inviter_confirm",
    ];
    for name in all {
        let frame = fx.frame(name);
        if name != "share" {
            assert_eq!(
                outcome(fx.alex_inviter().receive(&frame)),
                "pairing_failed",
                "{name}"
            );
        }
        if name != "joiner_hello" {
            assert_eq!(
                outcome(fx.alex_after_reveal().receive(&frame)),
                "pairing_failed",
                "{name}"
            );
        }
        if name != "commit" {
            assert_eq!(
                outcome(fx.lea_joiner().receive(&frame)),
                "pairing_failed",
                "{name}"
            );
        }
        if name != "reveal" {
            assert_eq!(
                outcome(fx.lea_after_commit().receive(&frame)),
                "pairing_failed",
                "{name}"
            );
        }
    }
    // The size of the two clear frames is exact.
    let mut long_commit = fx.frame("commit");
    long_commit.push(0);
    assert_eq!(
        outcome(fx.lea_joiner().receive(&long_commit)),
        "pairing_failed"
    );
    let short_commit = fx.frame("commit")[..49].to_vec();
    assert_eq!(
        outcome(fx.lea_joiner().receive(&short_commit)),
        "pairing_failed"
    );
    let mut long_share = fx.frame("share");
    long_share.push(0);
    assert_eq!(
        outcome(fx.alex_inviter().receive(&long_share)),
        "pairing_failed"
    );
    assert_eq!(
        outcome(fx.alex_inviter().receive(&fx.frame("share")[..33])),
        "pairing_failed"
    );
}

// ---------------------------------------------------------------------------
// Tampering and wrong codes
// ---------------------------------------------------------------------------

#[test]
fn core_tampered_commit_share_and_reveal_fail_without_oracle() {
    let fx = Fx::new();
    // A flipped bit of the commitment: Léa answers (she cannot tell), the reveal then fails.
    for i in [2usize, 9, 17, 18, 30, 49] {
        let mut commit = fx.frame("commit");
        commit[i] ^= 0x01;
        let mut j = fx.lea_joiner();
        assert_eq!(
            j.receive(&commit).unwrap().event,
            ContactEvent::Shared,
            "byte {i}"
        );
        assert_eq!(
            outcome(j.receive(&fx.frame("reveal"))),
            "pairing_failed",
            "byte {i}"
        );
        assert_eq!(j.phase(), ContactPhase::Failed);
    }
    // A flipped bit of `Ya` or of the box in the reveal: the engagement or the key confirmation.
    let reveal = fx.frame("reveal");
    for i in [2usize, 20, 33, 34, 40, 100, reveal.len() - 1] {
        let mut bad = reveal.clone();
        bad[i] ^= 0x01;
        assert_eq!(
            outcome(fx.lea_after_commit().receive(&bad)),
            "pairing_failed",
            "byte {i}"
        );
    }
    // A cut or extended reveal.
    for bad in [&reveal[..reveal.len() - 1], &reveal[..40], &reveal[..34]] {
        assert_eq!(
            outcome(fx.lea_after_commit().receive(bad)),
            "pairing_failed"
        );
    }
    let mut longer = reveal.clone();
    longer.push(0);
    assert_eq!(
        outcome(fx.lea_after_commit().receive(&longer)),
        "pairing_failed"
    );
    // A `Ya` that is not the committed one but has a valid commitment of its own does not exist
    // without the code; a point that does not decode, or the identity, aborts.
    for bad_share in [[0u8; 32], [0xffu8; 32]] {
        let mut frame = vec![0xc1, 0x02];
        frame.extend_from_slice(&bad_share);
        let mut i = fx.alex_inviter();
        assert_eq!(outcome(i.receive(&frame)), "pairing_failed");
        assert_eq!(i.phase(), ContactPhase::Failed);
        assert!(i.code().is_none(), "the code is erased on failure");
    }
    // A flipped bit of `Yb`: Alex answers if the point decodes, but Léa cannot open the reveal.
    let mut share = fx.frame("share");
    share[2] ^= 0x01;
    let mut i = fx.alex_inviter();
    match i.receive(&share) {
        Ok(step) => {
            // Léa, who sent the original share, cannot read the reveal made for another `Yb`.
            let reveal = step.send.unwrap();
            assert_ne!(reveal, fx.frame("reveal"));
            assert_eq!(
                outcome(fx.lea_after_commit().receive(&reveal)),
                "pairing_failed"
            );
        }
        Err(e) => assert_eq!(e.code(), "pairing_failed"),
    }
    // A hello (Léa's) that does not open: tampered, or sealed with the wrong counter or type.
    let jh = fx.frame("joiner_hello");
    for i in [2usize, 3, 50, jh.len() - 1] {
        let mut bad = jh.clone();
        bad[i] ^= 0x01;
        assert_eq!(
            outcome(fx.alex_after_reveal().receive(&bad)),
            "pairing_failed"
        );
    }
    let body = hx(&fx.v["bodies"]["joiner_hello"]);
    let wrong_counter = c::xchg_frame(
        0x04,
        &p::xc_seal(
            &fx.vals.keys.k_j,
            &p::nonce(1),
            &c::xchg_aad(0x04, &fx.e.sid),
            &body,
        ),
    );
    assert_eq!(
        outcome(fx.alex_after_reveal().receive(&wrong_counter)),
        "pairing_failed"
    );
    let wrong_type = c::xchg_frame(
        0x04,
        &p::xc_seal(
            &fx.vals.keys.k_j,
            &p::nonce(0),
            &c::xchg_aad(0x05, &fx.e.sid),
            &body,
        ),
    );
    assert_eq!(
        outcome(fx.alex_after_reveal().receive(&wrong_type)),
        "pairing_failed"
    );
    let wrong_key = c::xchg_frame(
        0x04,
        &p::xc_seal(
            &fx.vals.keys.k_i,
            &p::nonce(0),
            &c::xchg_aad(0x04, &fx.e.sid),
            &body,
        ),
    );
    assert_eq!(
        outcome(fx.alex_after_reveal().receive(&wrong_key)),
        "pairing_failed"
    );
    // The same hello for another session (another `sid` in the AAD).
    let other_sid = c::xchg_frame(
        0x04,
        &p::xc_seal(
            &fx.vals.keys.k_j,
            &p::nonce(0),
            &c::xchg_aad(0x04, &[9u8; 16]),
            &body,
        ),
    );
    assert_eq!(
        outcome(fx.alex_after_reveal().receive(&other_sid)),
        "pairing_failed"
    );
}

#[test]
fn core_wrong_code_and_wrong_relay_are_one_failure_on_both_sides() {
    let fx = Fx::new();
    // One word off by one rank (the vector's case), run through the two machines.
    let wrong = |a: u16, b: u16| {
        PairingCode::parse(&format!(
            "{CHANNEL}-{}-{}",
            pairing::word(a).unwrap(),
            pairing::word(b).unwrap()
        ))
        .unwrap()
    };
    let presentation = || fx.lea_presentation(VerificationMode::Remote, false);
    let mut i = fx.alex_inviter();
    let mut j = fx.joiner_with_code(wrong(466, 1633), presentation(), &fx.lea[0]);
    let share = j.receive(i.commit_frame()).unwrap().send.unwrap();
    let reveal = i.receive(&share).unwrap().send.unwrap();
    // Léa's side: the box of the reveal does not open.
    assert_eq!(outcome(j.receive(&reveal)), "pairing_failed");
    assert_eq!(j.phase(), ContactPhase::Failed);
    assert!(j.prompt().is_none());
    // Alex's side: a hello sealed under the keys of the wrong session does not open either.
    let mut e2 = fx.e.clone();
    e2.ranks = [466, 1633];
    // (The attacker's keys come from its own words; `yb` is its own.)
    let attacker = c::exchange_values(&e2);
    let body = hx(&fx.v["bodies"]["joiner_hello"]);
    let forged = c::xchg_frame(0x04, &c::xchg_seal(&attacker.keys, 0x04, &fx.e.sid, &body));
    let mut i = fx.alex_after_reveal();
    assert_eq!(outcome(i.receive(&forged)), "pairing_failed");
    assert_eq!(i.phase(), ContactPhase::Failed);
    assert!(i.prompt().is_none() && i.code().is_none());
    // Both words wrong, the channel number kept: the same.
    let mut j = fx.joiner_with_code(wrong(0, 2047), presentation(), &fx.lea[0]);
    j.receive(&fx.frame("commit")).unwrap();
    assert_eq!(outcome(j.receive(&fx.frame("reveal"))), "pairing_failed");

    // Another relay authority on one side: another `CI`, so it is a wrong code as well.
    let mut other_relay = xkat::joiner_new(
        ContactJoinerParams {
            relay_authority: "other.example.org".to_string(),
            code: fx.code(),
            presentation: presentation(),
        },
        &keys_of(&fx.lea[0]),
        fx.joiner_script(),
    )
    .unwrap();
    let share = other_relay
        .receive(&fx.frame("commit"))
        .unwrap()
        .send
        .unwrap();
    assert_ne!(share, fx.frame("share"));
    assert_eq!(
        outcome(other_relay.receive(&fx.frame("reveal"))),
        "pairing_failed"
    );
}

#[test]
fn core_cancel_and_a_refused_comparison_leave_nothing() {
    let fx = Fx::new();
    // Two honest sessions of the same code with other randomness have other six digits: a person
    // who sees two different codes cancels, and nothing was sent in the meantime.
    let mut i1 = fx.alex_inviter();
    let mut j1 = fx.lea_joiner();
    handshake(&mut i1, &mut j1);
    let mut j2 = xkat::joiner_new(
        ContactJoinerParams {
            relay_authority: AUTHORITY.to_string(),
            code: fx.code(),
            presentation: fx.lea_presentation(VerificationMode::Remote, false),
        },
        &keys_of(&fx.lea[0]),
        vec![vec![0x11; 32]],
    )
    .unwrap();
    let mut i2 = fx.alex_inviter();
    let share = j2.receive(i2.commit_frame()).unwrap().send.unwrap();
    let reveal = i2.receive(&share).unwrap().send.unwrap();
    j2.receive(&reveal).unwrap();
    assert_ne!(
        j1.prompt().unwrap().sas.digits(),
        j2.prompt().unwrap().sas.digits(),
        "another `yb`, another verification code"
    );
    // The user presses "they are different": the session is wiped, nothing more is read or sent.
    let mut i = i1;
    i.cancel();
    assert_eq!(i.phase(), ContactPhase::Cancelled);
    assert!(i.code().is_none() && i.prompt().is_none());
    assert_eq!(
        i.receive(&fx.frame("joiner_confirm")).unwrap_err().code(),
        "pairing_cancelled"
    );
    assert_eq!(i.phase(), ContactPhase::Cancelled);
    assert!(i.confirm(true).is_err() && i.finish().is_err());
    let mut j = j1;
    j.cancel();
    assert_eq!(j.phase(), ContactPhase::Cancelled);
    assert!(j.prompt().is_none());
    assert_eq!(
        j.receive(&fx.frame("inviter_confirm")).unwrap_err().code(),
        "pairing_cancelled"
    );
    assert!(j.confirm(true).is_err() && j.finish().is_err());
    // Cancelling after the other side confirmed: still no outcome.
    let mut inviter = fx.alex_inviter();
    let mut joiner = fx.lea_joiner();
    handshake(&mut inviter, &mut joiner);
    let ic = inviter.confirm(false).unwrap().send.unwrap();
    joiner.receive(&ic).unwrap();
    joiner.cancel();
    assert!(joiner.finish().is_err());
    assert_eq!(joiner.phase(), ContactPhase::Cancelled);
}

// ---------------------------------------------------------------------------
// The hello: what is presented, what is read
// ---------------------------------------------------------------------------

#[test]
fn core_hello_written_by_the_core_is_what_the_reference_reads() {
    let fx = Fx::new();
    // Alex's hello, in the `reveal` of the vector, is the vector's body; Léa's is read by the
    // reference with its own context.
    let mut j = fx.lea_after_commit();
    j.receive(&fx.frame("reveal")).unwrap();
    let i_hello = c::xchg_open(&fx.vals.keys, 0x03, &fx.e.sid, &fx.frame("reveal")[34..]).unwrap();
    assert_eq!(hex::encode(&i_hello), s(&fx.v["bodies"]["inviter_hello"]));
    let l_hello = c::xchg_open(
        &fx.vals.keys,
        0x04,
        &fx.e.sid,
        &fx.frame("joiner_hello")[2..],
    )
    .unwrap();
    assert_eq!(hex::encode(&l_hello), s(&fx.v["bodies"]["joiner_hello"]));
    let alex_space = uuid::Uuid::parse_str(ALEX).unwrap().into_bytes();
    let read = c::read_hello(&l_hello, &alex_space, &fx.proof_ctx(1)).unwrap();
    assert_eq!(
        (read.name.as_str(), read.mode, read.reverify),
        ("Léa D.", 1, false)
    );

    // A re-verification adds tag 0x05 = 0x01 and nothing else changes (in person here).
    let mut inviter = fx.inviter_with(
        fx.alex_presentation(VerificationMode::InPerson, true),
        &fx.alex[0],
    );
    let share = fx
        .lea_joiner()
        .receive(inviter.commit_frame())
        .unwrap()
        .send
        .unwrap();
    let reveal = inviter.receive(&share).unwrap().send.unwrap();
    let body = c::xchg_open(&fx.vals.keys, 0x03, &fx.e.sid, &reveal[34..]).unwrap();
    let lea_space = uuid::Uuid::parse_str(LEA).unwrap().into_bytes();
    let read = c::read_hello(&body, &lea_space, &fx.proof_ctx(0)).unwrap();
    assert!(read.reverify);
    assert_eq!(body.len(), hx(&fx.v["bodies"]["inviter_hello"]).len() + 4);
    // The same hello without the flag is the vector's.
    assert_ne!(hex::encode(&body), s(&fx.v["bodies"]["inviter_hello"]));
}

#[test]
fn core_reverify_flag_and_the_full_safety_code_of_a_remote_reverification() {
    let fx = Fx::new();
    let run = |alex_mode, alex_re, lea_mode, lea_re| {
        let mut i = fx.inviter_with(fx.alex_presentation(alex_mode, alex_re), &fx.alex[0]);
        let mut j =
            fx.joiner_with_code(fx.code(), fx.lea_presentation(lea_mode, lea_re), &fx.lea[0]);
        handshake(&mut i, &mut j);
        (i, j)
    };
    use VerificationLevel::{InPerson, Remote};
    // The flag of either side marks the exchange as a re-verification, on both screens.
    for (ar, lr) in [(true, false), (false, true), (true, true)] {
        let (i, j) = run(InPerson, ar, InPerson, lr);
        for prompt in [i.prompt().unwrap(), j.prompt().unwrap()] {
            assert!(prompt.reverify);
            // In person, six digits and the scanned code are enough.
            assert!(!prompt.full_code_required);
            assert_eq!(prompt.level, VerificationLevel::InPerson);
        }
    }
    let (i, j) = run(InPerson, false, InPerson, false);
    assert!(!i.prompt().unwrap().reverify && !j.prompt().unwrap().reverify);

    // Remote re-verification: the full safety code must be compared aloud.
    for (ar, lr) in [(true, false), (false, true), (true, true)] {
        let (mut i, mut j) = run(InPerson, ar, Remote, lr);
        assert!(i.prompt().unwrap().full_code_required);
        assert!(j.prompt().unwrap().full_code_required);
        // Six digits alone: refused, nothing sent, the session is still usable.
        for e in [i.confirm(false).unwrap_err(), j.confirm(false).unwrap_err()] {
            assert_eq!(e.code(), "full_code_required");
            assert_eq!(e, CoreError::Contact(ContactError::FullCodeRequired));
        }
        assert_eq!(i.phase(), ContactPhase::AwaitConfirmations);
        assert_eq!(j.phase(), ContactPhase::AwaitConfirmations);
        let ic = i.confirm(true).unwrap();
        let jc = j.confirm(true).unwrap();
        assert_eq!(ic.send.as_deref().unwrap(), fx.frame("inviter_confirm"));
        assert_eq!(jc.send.as_deref().unwrap(), fx.frame("joiner_confirm"));
        i.receive(&jc.send.unwrap()).unwrap();
        j.receive(&ic.send.unwrap()).unwrap();
        let (oi, oj) = (i.finish().unwrap(), j.finish().unwrap());
        assert!(oi.reverify && oj.reverify);
        assert_eq!(oi.level, VerificationLevel::Remote);
    }
    // A remote first exchange (no reverify) needs only the six digits, as in the vector.
    let (mut i, mut j) = run(Remote, false, Remote, false);
    assert!(!i.prompt().unwrap().full_code_required);
    assert!(i.confirm(false).is_ok() && j.confirm(false).is_ok());
    // A reference-written hello with tag 0x05 = 0x00 is not a re-verification.
    let body = c::hello_body(
        ALEX,
        &hx(&fx.v["device_sets"]["alex"]),
        "Alex",
        0,
        Some(0),
        Some(&c::session_proof(
            &fx.alex[0],
            &uuid::Uuid::parse_str(ALEX).unwrap().into_bytes(),
            &fx.proof_ctx(0),
        )),
    );
    let mut j = fx.lea_after_commit();
    assert_eq!(outcome(j.receive(&fx.reveal_with(&body))), "ok");
    assert!(!j.prompt().unwrap().reverify);
    // ... and with a length other than one byte, it is malformed.
    let proof = c::session_proof(
        &fx.alex[0],
        &uuid::Uuid::parse_str(ALEX).unwrap().into_bytes(),
        &fx.proof_ctx(0),
    );
    let asid = p::uuid16(ALEX);
    let set = hx(&fx.v["device_sets"]["alex"]);
    let bad = p::tlv(&[
        (1, &asid),
        (2, &set),
        (3, b"Alex"),
        (4, &[0]),
        (5, &[1, 1]),
        (6, &proof),
    ]);
    assert_eq!(
        outcome(fx.lea_after_commit().receive(&fx.reveal_with(&bad))),
        "pairing_failed"
    );
}

#[test]
fn core_level_is_the_weaker_of_the_two_declared_modes() {
    use VerificationLevel::{InPerson, Remote};
    assert_eq!(
        weaker_level(InPerson, InPerson),
        VerificationLevel::InPerson
    );
    assert_eq!(weaker_level(InPerson, Remote), VerificationLevel::Remote);
    assert_eq!(weaker_level(Remote, InPerson), VerificationLevel::Remote);
    assert_eq!(weaker_level(Remote, Remote), VerificationLevel::Remote);
    let fx = Fx::new();
    for (a, l, want) in [
        (InPerson, InPerson, VerificationLevel::InPerson),
        (InPerson, Remote, VerificationLevel::Remote),
        (Remote, InPerson, VerificationLevel::Remote),
        (Remote, Remote, VerificationLevel::Remote),
    ] {
        let mut i = fx.inviter_with(fx.alex_presentation(a, false), &fx.alex[0]);
        let mut j = fx.joiner_with_code(fx.code(), fx.lea_presentation(l, false), &fx.lea[0]);
        handshake(&mut i, &mut j);
        assert_eq!(i.prompt().unwrap().level, want, "{a:?} {l:?}");
        assert_eq!(j.prompt().unwrap().level, want, "{a:?} {l:?}");
        // The level changes nothing in the cryptography: the frames are the same whatever it is.
        assert_eq!(i.prompt().unwrap().sas.digits(), "969943");
        let ic = i.confirm(false).unwrap().send.unwrap();
        let jc = j.confirm(false).unwrap().send.unwrap();
        assert_eq!(ic, fx.frame("inviter_confirm"));
        assert_eq!(jc, fx.frame("joiner_confirm"));
        i.receive(&jc).unwrap();
        j.receive(&ic).unwrap();
        assert_eq!(i.finish().unwrap().level, want);
        assert_eq!(j.finish().unwrap().level, want);
    }
}

#[test]
fn core_hello_of_the_same_space_is_a_self_link_on_either_side() {
    let fx = Fx::new();
    // The joiner is another device of Alex's space, presenting its own statement: it reads
    // Alex's hello and refuses it (the vector's `hello_from_own_space`, end to end).
    let mut j = joiner_for_own_space(&fx, ALEX);
    j.receive(&fx.frame("commit")).unwrap();
    let e = j.receive(&fx.frame("reveal")).unwrap_err();
    assert_eq!(e.code(), "self_link");
    assert_eq!(e, CoreError::Contact(ContactError::SelfLink));
    assert_eq!(j.phase(), ContactPhase::Failed);
    assert!(j.prompt().is_none());
    // And the inviter, reading the hello of a device of its own space (made by the reference,
    // with that device's proof, in the role of the joiner).
    let a2 = &fx.alex[1];
    let set = c::device_set(
        a2,
        ALEX,
        2,
        T0,
        &[c::entry(&fx.alex[0], 1), c::entry(a2, 1)],
    );
    let space = p::uuid16(ALEX);
    let proof = c::session_proof(a2, &space, &fx.proof_ctx(1));
    let body = c::hello_body(ALEX, &set, "Alex bis", 0, None, Some(&proof));
    let mut i = fx.alex_after_reveal();
    let e = i.receive(&fx.joiner_hello_with(&body)).unwrap_err();
    assert_eq!(e, CoreError::Contact(ContactError::SelfLink));
    assert_eq!(i.phase(), ContactPhase::Failed);
    assert!(i.code().is_none() && i.prompt().is_none());
}

#[test]
fn core_a_peer_with_more_devices_than_a_link_holds_is_refused_before_the_comparison() {
    let fx = Fx::new();
    let a1 = &fx.alex[0];
    let space = p::uuid16(ALEX);
    let hello_with_devices = |extra: usize| {
        let mut entries = vec![c::entry(a1, 1)];
        for k in 0..extra {
            let d = Device::new("X", 0x10 + k as u8, 0x90 + k as u8);
            entries.push(c::entry(&d, 1));
        }
        let set = c::device_set(a1, ALEX, 1, T0, &entries);
        let proof = c::session_proof(a1, &space, &fx.proof_ctx(0));
        c::hello_body(ALEX, &set, "Alex", 0, None, Some(&proof))
    };
    // 32 devices: the most a link record holds (§5.1).
    let mut j = fx.lea_after_commit();
    assert_eq!(
        outcome(j.receive(&fx.reveal_with(&hello_with_devices(31)))),
        "ok"
    );
    assert_eq!(j.prompt().unwrap().peer_device_count, 32);
    // 33: refused with its own code, as soon as the hello is read.
    let mut j = fx.lea_after_commit();
    let e = j
        .receive(&fx.reveal_with(&hello_with_devices(32)))
        .unwrap_err();
    assert_eq!(e, CoreError::Contact(ContactError::DeviceSetTooLarge));
    assert_eq!(j.phase(), ContactPhase::Failed);
    // 64 devices still fit a frame and are refused the same way (the statement itself is valid).
    let mut j = fx.lea_after_commit();
    assert_eq!(
        outcome(j.receive(&fx.reveal_with(&hello_with_devices(63)))),
        "device_set_too_large"
    );
}

#[test]
fn core_presented_name_rules() {
    let long = "é".repeat(64);
    let too_long = "é".repeat(65);
    for ok in ["Alex", "Léa D.", "a", long.as_str(), " Alex ", "山田 太郎"] {
        assert!(is_valid_presented_name(ok), "{ok:?}");
    }
    for bad in [
        "",
        &"é".repeat(65),
        "Alex\n",
        "A\u{0}B",
        "tab\there",
        "x\u{7f}",
    ] {
        assert!(!is_valid_presented_name(bad), "{bad:?}");
    }
    // What a machine reads follows the same rule.
    let fx = Fx::new();
    let space = p::uuid16(ALEX);
    let set = hx(&fx.v["device_sets"]["alex"]);
    let proof = c::session_proof(&fx.alex[0], &space, &fx.proof_ctx(0));
    for (name, want) in [
        ("Alex", "ok"),
        (" Alex ", "ok"),
        ("", "pairing_failed"),
        ("Al\u{7}ex", "pairing_failed"),
        (long.as_str(), "ok"),
        (too_long.as_str(), "pairing_failed"),
    ] {
        let body = p::tlv(&[
            (1, &space),
            (2, &set),
            (3, name.as_bytes()),
            (4, &[0]),
            (6, &proof),
        ]);
        assert_eq!(
            outcome(fx.lea_after_commit().receive(&fx.reveal_with(&body))),
            want,
            "{name:?}"
        );
    }
    // Not UTF-8.
    let body = p::tlv(&[
        (1, &space),
        (2, &set),
        (3, &[0xff, 0xfe]),
        (4, &[0]),
        (6, &proof),
    ]);
    assert_eq!(
        outcome(fx.lea_after_commit().receive(&fx.reveal_with(&body))),
        "pairing_failed"
    );
    // A machine never presents a bad name.
    let mut bad = fx.lea_presentation(VerificationMode::Remote, false);
    bad.presented_name = String::new();
    let params = ContactJoinerParams {
        relay_authority: AUTHORITY.to_string(),
        code: fx.code(),
        presentation: bad,
    };
    assert_eq!(
        ContactJoiner::new(params, &keys_of(&fx.lea[0]))
            .unwrap_err()
            .code(),
        "invalid_input"
    );
}

// ---------------------------------------------------------------------------
// Who may take part
// ---------------------------------------------------------------------------

#[test]
fn core_a_presentation_is_a_statement_signed_by_the_presenting_keys() {
    let fx = Fx::new();
    let alex_params = |presentation: ContactPresentation| ContactInviterParams {
        relay_authority: AUTHORITY.to_string(),
        channel_id: CHANNEL.to_string(),
        presentation,
    };
    let lea_params = |presentation: ContactPresentation| ContactJoinerParams {
        relay_authority: AUTHORITY.to_string(),
        code: fx.code(),
        presentation,
    };
    // The nominal ones are accepted (random draws).
    assert!(ContactInviter::start(
        alex_params(fx.alex_presentation(VerificationMode::InPerson, false)),
        &keys_of(&fx.alex[0])
    )
    .is_ok());
    assert!(ContactJoiner::new(
        lea_params(fx.lea_presentation(VerificationMode::InPerson, false)),
        &keys_of(&fx.lea[0])
    )
    .is_ok());
    // Self-consistency only: the presentation is a statement signed by the keys that present it
    // (the anchor), listing them. That the keys belong to a live member of a stored space is for
    // the runtime to establish before it starts a machine (TrustStore, live session): another
    // device's statement or keys are refused here, but nothing here proves a space exists.
    let invalid = |r: Result<ContactJoiner, CoreError>| r.unwrap_err().code().to_string();
    assert_eq!(
        invalid(ContactJoiner::new(
            lea_params(fx.lea_presentation(VerificationMode::InPerson, false)),
            &keys_of(&fx.lea[1])
        )),
        "invalid_input",
        "statement signed by L1, presented by L2"
    );
    assert_eq!(
        invalid(ContactJoiner::new(
            lea_params(fx.lea_presentation(VerificationMode::InPerson, false)),
            &keys_of(&fx.alex[0])
        )),
        "invalid_input",
        "keys of a device of another person"
    );
    // A tampered statement does not verify.
    let mut wire = hx(&fx.v["device_sets"]["lea"]);
    let last = wire.len() - 1;
    wire[last] ^= 1;
    let tampered = DeviceSet::from_bytes(&wire).unwrap();
    assert_eq!(
        invalid(ContactJoiner::new(
            lea_params(Fx::present(
                tampered,
                "Léa",
                VerificationMode::InPerson,
                false
            )),
            &keys_of(&fx.lea[0])
        )),
        "invalid_signature"
    );
    // A statement that lists the signer with another X25519 key than the device's.
    let other_x = c::device_set(
        &fx.lea[0],
        LEA,
        1,
        T0,
        &[c::SetEntry {
            ed: fx.lea[0].ed_pk,
            x: fx.lea[1].x_pk,
            flags: 1,
        }],
    );
    assert_eq!(
        invalid(ContactJoiner::new(
            lea_params(Fx::present(
                DeviceSet::from_bytes(&other_x).unwrap(),
                "Léa",
                VerificationMode::InPerson,
                false
            )),
            &keys_of(&fx.lea[0])
        )),
        "invalid_input"
    );
    // A statement of more than 32 devices cannot be linked (§5.1): refused at the start, on both sides.
    let big_set = |devices: usize| {
        let mut entries = vec![c::entry(&fx.lea[0], 1)];
        for k in 0..devices - 1 {
            entries.push(c::entry(
                &Device::new("X", 0x10 + k as u8, 0x90 + k as u8),
                1,
            ));
        }
        DeviceSet::from_bytes(&c::device_set(&fx.lea[0], LEA, 1, T0, &entries)).unwrap()
    };
    let presenting = |set| Fx::present(set, "Léa", VerificationMode::InPerson, false);
    assert!(ContactJoiner::new(lea_params(presenting(big_set(32))), &keys_of(&fx.lea[0])).is_ok());
    assert_eq!(
        ContactJoiner::new(lea_params(presenting(big_set(33))), &keys_of(&fx.lea[0])).unwrap_err(),
        CoreError::Contact(ContactError::DeviceSetTooLarge)
    );
    assert_eq!(
        ContactInviter::start(alex_params(presenting(big_set(33))), &keys_of(&fx.lea[0]))
            .unwrap_err()
            .code(),
        "device_set_too_large"
    );
    // The same checks for the inviter, and its relay and channel.
    assert_eq!(
        ContactInviter::start(
            alex_params(fx.alex_presentation(VerificationMode::InPerson, false)),
            &keys_of(&fx.alex[1])
        )
        .unwrap_err()
        .code(),
        "invalid_input"
    );
    for (authority, channel) in [
        ("Relay.Example.Org", "4821"),
        ("", "4821"),
        (AUTHORITY, "0"),
        (AUTHORITY, "12345"),
        (AUTHORITY, ""),
    ] {
        let params = ContactInviterParams {
            relay_authority: authority.to_string(),
            channel_id: channel.to_string(),
            presentation: fx.alex_presentation(VerificationMode::InPerson, false),
        };
        assert_eq!(
            ContactInviter::start(params, &keys_of(&fx.alex[0]))
                .unwrap_err()
                .code(),
            "invalid_input",
            "{authority:?} {channel:?}"
        );
    }
    let params = ContactJoinerParams {
        relay_authority: "Bad Relay".to_string(),
        code: fx.code(),
        presentation: fx.lea_presentation(VerificationMode::InPerson, false),
    };
    assert_eq!(
        ContactJoiner::new(params, &keys_of(&fx.lea[0]))
            .unwrap_err()
            .code(),
        "invalid_input"
    );
}

#[test]
fn core_the_set_of_the_hello_must_be_the_anchors() {
    let fx = Fx::new();
    // From the exchange the statement is signed by the anchor, which proves it holds the key now:
    // a statement signed by A2 with a proof of A1, or the proof of A2 over A1's statement, fail.
    let a1 = &fx.alex[0];
    let a2 = &fx.alex[1];
    let space = p::uuid16(ALEX);
    let set_by_a2 = c::device_set(a2, ALEX, 1, T0, &[c::entry(a1, 1), c::entry(a2, 1)]);
    let proof_a1 = c::session_proof(a1, &space, &fx.proof_ctx(0));
    let proof_a2 = c::session_proof(a2, &space, &fx.proof_ctx(0));
    let a1_set = hx(&fx.v["device_sets"]["alex"]);
    for (set, proof) in [(&set_by_a2, &proof_a1), (&a1_set, &proof_a2)] {
        let body = c::hello_body(ALEX, set, "Alex", 0, None, Some(proof));
        assert_eq!(
            outcome(fx.lea_after_commit().receive(&fx.reveal_with(&body))),
            "pairing_failed"
        );
    }
    // Signed and proved by A2, consistently: A2 is the anchor of that presentation, accepted
    // (any member device can be the anchor, §3.1).
    let body = c::hello_body(ALEX, &set_by_a2, "Alex", 0, None, Some(&proof_a2));
    let mut j = fx.lea_after_commit();
    assert_eq!(outcome(j.receive(&fx.reveal_with(&body))), "ok");
    assert_eq!(j.prompt().unwrap().peer_anchor, a2.ed_pk);
    // A statement with a bad signature, or a space id that does not match, fail.
    let mut bad = a1_set.clone();
    let n = bad.len();
    bad[n - 1] ^= 1;
    let body = c::hello_body(ALEX, &bad, "Alex", 0, None, Some(&proof_a1));
    assert_eq!(
        outcome(fx.lea_after_commit().receive(&fx.reveal_with(&body))),
        "pairing_failed"
    );
}

// ---------------------------------------------------------------------------
// Codes and links
// ---------------------------------------------------------------------------

#[test]
fn core_contact_links_are_their_own_and_stay_on_the_relay_the_device_has() {
    let code = PairingCode::parse("4821-crayon-renard").unwrap();
    // The two purposes, byte for byte; the defaults (pairing) did not move.
    assert_eq!(
        code.link(AUTHORITY),
        "https://relay.example.org/l/pair#4821-crayon-renard"
    );
    assert_eq!(code.deep_link(), "tomi-share://pair#4821-crayon-renard");
    assert_eq!(
        code.link_for(LinkPurpose::Pair, AUTHORITY),
        code.link(AUTHORITY)
    );
    assert_eq!(code.deep_link_for(LinkPurpose::Pair), code.deep_link());
    assert_eq!(
        code.link_for(LinkPurpose::Contact, AUTHORITY),
        "https://relay.example.org/l/contact#4821-crayon-renard"
    );
    assert_eq!(
        code.deep_link_for(LinkPurpose::Contact),
        "tomi-share://contact#4821-crayon-renard"
    );
    // Contact links read back.
    for ok in [
        "https://relay.example.org/l/contact#4821-crayon-renard",
        "HTTPS://RELAY.EXAMPLE.ORG/l/contact#4821-Crayon-Renard",
        "tomi-share://contact#4821-crayon-renard",
        "tomi-share://contact/#4821-crayon-renard",
        "https://relay.example.org/l/contact?x=1#4821-crayon-renard",
    ] {
        assert_eq!(
            PairingCode::from_link_for(LinkPurpose::Contact, ok, AUTHORITY).unwrap(),
            code,
            "{ok}"
        );
        assert_eq!(
            PairingCode::read_for(LinkPurpose::Contact, ok, AUTHORITY).unwrap(),
            code
        );
    }
    assert_eq!(
        PairingCode::read_for(LinkPurpose::Contact, "4821 crayon renard", AUTHORITY).unwrap(),
        code
    );
    // A link naming another relay is refused (the exchange is on the relay the device has), and a
    // link of the other purpose is never read as this one.
    for bad in [
        "https://other.example.org/l/contact#4821-crayon-renard",
        "https://relay.example.org.evil.example/l/contact#4821-crayon-renard",
        "https://relay.example.org:8443/l/contact#4821-crayon-renard",
        "https://user@relay.example.org/l/contact#4821-crayon-renard",
        "http://relay.example.org/l/contact#4821-crayon-renard",
        "https://relay.example.org/l/pair#4821-crayon-renard",
        "tomi-share://pair#4821-crayon-renard",
        "https://relay.example.org/l/contact/#4821-crayon-renard",
        "https://relay.example.org/l/contact",
        "https://relay.example.org/l/contact#4821-crayon",
        "tomi-share://contact/x#4821-crayon-renard",
    ] {
        for r in [
            PairingCode::from_link_for(LinkPurpose::Contact, bad, AUTHORITY),
            PairingCode::read_for(LinkPurpose::Contact, bad, AUTHORITY),
        ] {
            assert_eq!(r.unwrap_err().code(), "invalid_input", "{bad}");
        }
    }
    // And the other way round: a pairing machine does not read a contact link.
    for contact in [
        "https://relay.example.org/l/contact#4821-crayon-renard",
        "tomi-share://contact#4821-crayon-renard",
    ] {
        assert_eq!(
            PairingCode::from_link(contact, AUTHORITY)
                .unwrap_err()
                .code(),
            "invalid_input"
        );
        assert_eq!(
            PairingCode::read(contact, AUTHORITY).unwrap_err().code(),
            "invalid_input"
        );
    }
    // The pairing forms still read as before.
    assert_eq!(
        PairingCode::from_link(
            "https://relay.example.org/l/pair#4821-crayon-renard",
            AUTHORITY
        )
        .unwrap(),
        code
    );
    // The relay of the link and the relay of the exchange are one: a code read for "relay A" and
    // an exchange started on "relay B" never agree (see `core_wrong_code_and_wrong_relay...`).
}

// ---------------------------------------------------------------------------
// Secrets
// ---------------------------------------------------------------------------

#[test]
fn core_debug_output_never_shows_a_secret() {
    let fx = Fx::new();
    let mut i = fx.alex_inviter();
    let mut j = fx.lea_joiner();
    let dbg_i = format!("{i:?}");
    assert!(!dbg_i.contains("crayon") && !dbg_i.contains("renard") && !dbg_i.contains("465"));
    handshake(&mut i, &mut j);
    for dbg in [
        format!("{i:?}"),
        format!("{j:?}"),
        format!("{:?}", i.prompt().unwrap()),
        format!("{:?}", j.prompt().unwrap()),
    ] {
        assert!(!dbg.contains("969943"), "{dbg}");
        assert!(!dbg.contains("crayon") && !dbg.contains("renard"), "{dbg}");
        assert!(
            dbg.contains("redacted") || dbg.starts_with("Contact"),
            "{dbg}"
        );
    }
    // The code is erased from the machine once it is over, and the joiner's password too.
    let ic = i.confirm(false).unwrap().send.unwrap();
    let jc = j.confirm(false).unwrap().send.unwrap();
    i.receive(&jc).unwrap();
    j.receive(&ic).unwrap();
    i.finish().unwrap();
    assert!(i.code().is_none());
}

// ---------------------------------------------------------------------------
// Re-verification judged from the local links
// ---------------------------------------------------------------------------

fn space_bytes(text: &str) -> [u8; 16] {
    *uuid::Uuid::parse_str(text).unwrap().as_bytes()
}

#[test]
fn core_a_known_link_makes_the_exchange_a_reverification_whatever_was_declared() {
    use VerificationLevel::{InPerson, Remote};
    let fx = Fx::new();
    let alex_link = |anchor: [u8; 32], suspended| ExistingLink {
        peer_space_id: space_bytes(ALEX),
        peer_anchor: anchor,
        suspended,
    };
    let lea_link = |anchor: [u8; 32], suspended| ExistingLink {
        peer_space_id: space_bytes(LEA),
        peer_anchor: anchor,
        suspended,
    };
    let other_link = ExistingLink {
        peer_space_id: space_bytes("11111111-2222-4333-8444-555555555555"),
        peer_anchor: [7; 32],
        suspended: true,
    };
    // Neither side declares a re-verification; Léa (joiner) and Alex (inviter) hold `lea_links`
    // and `alex_links`.
    let run =
        |mode: VerificationLevel, alex_links: Vec<ExistingLink>, lea_links: Vec<ExistingLink>| {
            let mut ap = fx.alex_presentation(mode, false);
            ap.existing_links = alex_links;
            let mut lp = fx.lea_presentation(mode, false);
            lp.existing_links = lea_links;
            let mut i = fx.inviter_with(ap, &fx.alex[0]);
            let mut j = fx.joiner_with_code(fx.code(), lp, &fx.lea[0]);
            handshake(&mut i, &mut j);
            (i, j)
        };
    let flags = |i: &ContactInviter, j: &ContactJoiner| {
        let (pi, pj) = (i.prompt().unwrap(), j.prompt().unwrap());
        (
            (pi.reverify, pi.full_code_required),
            (pj.reverify, pj.full_code_required),
        )
    };

    // Léa has a suspended link to Alex: remote, the full code is needed on both screens (the joiner
    // wrote tag 0x05); in person, six digits are enough but the exchange is still marked.
    let (mut i, mut j) = run(Remote, vec![], vec![alex_link(fx.alex[0].ed_pk, true)]);
    assert_eq!(flags(&i, &j), ((true, true), (true, true)));
    assert_eq!(j.confirm(false).unwrap_err().code(), "full_code_required");
    assert_eq!(i.confirm(false).unwrap_err().code(), "full_code_required");
    assert!(j.confirm(true).is_ok() && i.confirm(true).is_ok());
    let (i, j) = run(InPerson, vec![], vec![alex_link(fx.alex[0].ed_pk, true)]);
    assert_eq!(flags(&i, &j), ((true, false), (true, false)));
    assert_eq!(i.prompt().unwrap().level, InPerson);

    // A different anchor pinned for Alex's space (an active link): the same.
    let (i, mut j) = run(Remote, vec![], vec![alex_link(fx.alex[1].ed_pk, false)]);
    assert_eq!(flags(&i, &j), ((true, true), (true, true)));
    assert_eq!(j.confirm(false).unwrap_err().code(), "full_code_required");
    assert!(j.confirm(true).is_ok());
    let (i2, j2) = run(InPerson, vec![], vec![alex_link(fx.alex[1].ed_pk, false)]);
    assert_eq!(flags(&i2, &j2), ((true, false), (true, false)));
    drop(i);

    // The inviter knows the link: its own screen is a re-verification and needs the full code; the
    // joiner has nothing to know it by (the inviter's hello is written before it knows who the
    // joiner is, so no flag travels), and its screen is plain.
    let (mut i, mut j) = run(Remote, vec![lea_link(fx.lea[0].ed_pk, true)], vec![]);
    assert_eq!(flags(&i, &j), ((true, true), (false, false)));
    assert_eq!(i.confirm(false).unwrap_err().code(), "full_code_required");
    assert!(i.confirm(true).is_ok() && j.confirm(false).is_ok());
    let (i, j) = run(Remote, vec![lea_link(fx.lea[1].ed_pk, false)], vec![]);
    assert_eq!(flags(&i, &j), ((true, true), (false, false)));

    // A known link that is active with the same anchor is a plain exchange, as is a link to
    // somebody else (even a suspended one).
    for (alex_links, lea_links) in [
        (
            vec![lea_link(fx.lea[0].ed_pk, false)],
            vec![alex_link(fx.alex[0].ed_pk, false)],
        ),
        (vec![other_link.clone()], vec![other_link.clone()]),
    ] {
        let (mut i, mut j) = run(Remote, alex_links, lea_links);
        assert_eq!(flags(&i, &j), ((false, false), (false, false)));
        assert!(i.confirm(false).is_ok() && j.confirm(false).is_ok());
    }

    // The outcome carries the same flag as the prompt.
    let (mut i, mut j) = run(Remote, vec![], vec![alex_link(fx.alex[0].ed_pk, true)]);
    let ic = i.confirm(true).unwrap().send.unwrap();
    let jc = j.confirm(true).unwrap().send.unwrap();
    i.receive(&jc).unwrap();
    j.receive(&ic).unwrap();
    assert!(i.finish().unwrap().reverify && j.finish().unwrap().reverify);
}

// ---------------------------------------------------------------------------
// The keys are used once
// ---------------------------------------------------------------------------

#[test]
fn core_the_anchor_keys_are_spent_by_the_hello_and_gone_on_cancel() {
    let fx = Fx::new();
    // After the machine's hello was written nothing can sign again, and a second session of the
    // same parameters is a new machine: the hello of the vector is written once per machine.
    let mut i = fx.alex_inviter();
    let share = fx
        .lea_joiner()
        .receive(i.commit_frame())
        .unwrap()
        .send
        .unwrap();
    assert!(i.receive(&share).is_ok());
    assert_eq!(
        outcome(i.receive(&share)),
        "pairing_failed",
        "a second share is a violation, not a second hello"
    );
    // A machine cancelled before its hello never signs: it is Cancelled and refuses everything.
    let mut j = fx.lea_after_commit();
    j.cancel();
    assert_eq!(outcome(j.receive(&fx.frame("reveal"))), "pairing_cancelled");
    let mut i = fx.alex_inviter();
    i.cancel();
    assert_eq!(outcome(i.receive(&fx.frame("share"))), "pairing_cancelled");
}

// ---------------------------------------------------------------------------
// Display of the presented name
// ---------------------------------------------------------------------------

#[test]
fn core_presented_name_for_display_drops_bidi_and_format_characters() {
    // The wire rule accepts a format character (it is not a control character): what is shown is
    // sanitised, what was read is kept as it came.
    let tricky = "Al\u{202e}ex\u{200b}";
    assert!(is_valid_presented_name(tricky));
    assert_eq!(presented_name_for_display(tricky), "Alex");
    // File-name rules: dots at either end are trimmed ("Léa D." is shown "Léa D").
    assert_eq!(presented_name_for_display("Léa D."), "Léa D");
    assert_eq!(presented_name_for_display("Léa D"), "Léa D");
    assert_eq!(presented_name_for_display("a/b\\c:d"), "abcd");
    assert_eq!(presented_name_for_display("  Alex \t Bis  "), "Alex Bis");
    assert_eq!(presented_name_for_display("\u{202e}\u{2066}"), "file");

    let fx = Fx::new();
    let space = p::uuid16(ALEX);
    let set = hx(&fx.v["device_sets"]["alex"]);
    let proof = c::session_proof(&fx.alex[0], &space, &fx.proof_ctx(0));
    let body = p::tlv(&[
        (1, &space),
        (2, &set),
        (3, tricky.as_bytes()),
        (4, &[0]),
        (6, &proof),
    ]);
    let mut j = fx.lea_after_commit();
    assert_eq!(outcome(j.receive(&fx.reveal_with(&body))), "ok");
    let prompt = j.prompt().unwrap();
    assert_eq!(prompt.presented_name, tricky);
    assert_eq!(prompt.display_name(), "Alex");
}
