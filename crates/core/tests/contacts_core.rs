//! The core's own contacts code (`tomi_core::contacts`) against the vectors of
//! `spec/vectors/contacts-v1/` and against the negative cases of `spec/contacts-v1.md`
//! (milestone 3, step 1: device sets, link records, safety code, names).
//!
//! `tests/contacts_vectors.rs` checks the vectors against the independent reference; here the same
//! bytes are produced and read by `tomi-core` itself. The reference module is included only for
//! its fixtures (fixed devices, spaces and times): none of its code is called to compute a result.
//!
//! CI entry point: `cargo test -p tomi-core --test contacts_core`.

#[path = "common/contacts_reference.rs"]
mod contacts_reference;
#[path = "common/pairing_reference.rs"]
mod pairing_reference;

use std::cmp::Ordering;
use std::fs;
use std::path::PathBuf;

use serde_json::Value;

use contacts_reference as c;
use pairing_reference::Device;
use tomi_core::contacts::{
    accept, device_set_tbs, heal, link_winner, mime_for, pin, safety_code, sanitize_name,
    AcceptedSet, DeviceSet, DeviceSetEntry, IgnoredReason, LinkDevice, LinkRecord, LinkState,
    LinkStatement, LinkTrust, OfferOutcome, OfferState, OutcomeKind, OutcomeRecord, OutgoingOffer,
    OutgoingOfferRecord, SetOutcome, SuspendedReason, VerificationLevel, DEVICE_SET_MAX_ENTRIES,
    FLAG_CONTACT_CAPABLE, MAX_OFFER_BYTES, MAX_OFFER_FILES, PRESENTED_NAME_MAX_BYTES,
    SAFETY_CODE_DIGITS, STATEMENT_WIRE_MAX,
};
use tomi_core::{ContactError, CoreError, DeviceKeys, TrustStore};

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../spec/vectors/contacts-v1")
}

fn load(name: &str) -> Value {
    serde_json::from_str(&fs::read_to_string(dir().join(name)).unwrap()).unwrap()
}

fn hx(v: &Value) -> Vec<u8> {
    hex::decode(v.as_str().unwrap()).unwrap()
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn keys(d: &Device) -> DeviceKeys {
    DeviceKeys::from_secrets(&d.ed_seed, &d.x_secret).unwrap()
}

fn uuid(text: &str) -> [u8; 16] {
    *uuid::Uuid::parse_str(text).unwrap().as_bytes()
}

fn space(v: &Value) -> [u8; 16] {
    uuid(s(v))
}

fn entry(d: &Device) -> DeviceSetEntry {
    DeviceSetEntry {
        ed25519: d.ed_pk,
        x25519: d.x_pk,
        flags: FLAG_CONTACT_CAPABLE,
    }
}

const ALEX: &str = c::ALEX_SPACE;
const LEA: &str = c::LEA_SPACE;
const T0: u64 = c::T0;
const OFFER_ID: &str = "e0000000-0000-4000-8000-0000000000a1";

/// A statement of Alex's space signed by `signer` listing `members`.
fn set_of(signer: &Device, n: u64, members: &[&Device]) -> DeviceSet {
    let entries: Vec<DeviceSetEntry> = members.iter().map(|d| entry(d)).collect();
    DeviceSet::sign(&keys(signer), &uuid(ALEX), n, T0 + n * 1000, &entries).unwrap()
}

/// What the vectors call the result of `accept` (`error:<code>` for a refusal).
fn tag(r: &Result<SetOutcome, CoreError>) -> String {
    match r {
        Ok(o) => o.tag(),
        Err(e) => format!("error:{}", e.code()),
    }
}

/// The accepted set of a vector (`prev`, `branch_a`, `branch_b`): every entry confirmed, as after
/// the exchange.
fn accepted_of(p: &Value) -> AcceptedSet {
    let wire = hx(&p["wire"]);
    let set = AcceptedSet::from_wire(&wire, &[]).unwrap();
    assert_eq!(set.n, p["n"].as_u64().unwrap());
    let all: Vec<[u8; 32]> = set.entries.iter().map(|e| e.ed25519).collect();
    AcceptedSet::from_wire(&wire, &all).unwrap()
}

fn accepted(o: SetOutcome) -> AcceptedSet {
    match o {
        SetOutcome::Accepted(a) => a,
        other => panic!("expected an accepted set, got {}", other.tag()),
    }
}

// ---------------------------------------------------------------------------
// device-set.json
// ---------------------------------------------------------------------------

#[test]
fn core_device_set_cases_replay_from_the_file() {
    let v = load("device-set.json");
    let cases = v["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 22);
    for case in cases {
        let id = s(&case["id"]);
        let anchor: [u8; 32] = hx(&case["anchor"]).try_into().unwrap();
        let prev = match &case["prev"] {
            Value::Null => None,
            p => Some(accepted_of(p)),
        };
        let got = accept(
            &space(&case["space_id"]),
            &anchor,
            prev.as_ref(),
            &hx(&case["statement"]),
        );
        assert_eq!(tag(&got), s(&case["expect"]), "{id}");
        if let Some(want) = case.get("accepted_entries") {
            let set = accepted(got.unwrap());
            let listed: Vec<String> = set.entries.iter().map(|e| hex::encode(e.ed25519)).collect();
            let want: Vec<&str> = want.as_array().unwrap().iter().map(s).collect();
            assert_eq!(listed, want, "{id}");
        }
    }
}

#[test]
fn core_fork_healing_replays_from_the_file() {
    let v = load("device-set.json");
    let cases = v["fork_heal"].as_array().unwrap();
    assert_eq!(cases.len(), 3);
    for case in cases {
        let got = heal(
            &space(&case["space_id"]),
            &accepted_of(&case["branch_a"]),
            &accepted_of(&case["branch_b"]),
            &hx(&case["statement"]),
        );
        // The vectors write a refusal of the heal as an error; the core returns it as an outcome.
        let name = match &got {
            Ok(SetOutcome::Accepted(_)) => "accepted".to_string(),
            Ok(SetOutcome::Stale) => "error:stale".to_string(),
            Ok(SetOutcome::Ignored(IgnoredReason::NoContinuity)) => {
                "error:no_continuity".to_string()
            }
            other => panic!("unexpected heal result {other:?}"),
        };
        assert_eq!(name, s(&case["expect"]), "{}", s(&case["id"]));
    }
}

#[test]
fn core_signs_the_statements_of_the_vectors_byte_for_byte() {
    let v = load("device-set.json");
    let [a1, a2, a3] = c::alex();
    let sp = uuid(ALEX);
    let sign = |signer: &Device, n: u64, at: u64, members: &[&Device]| {
        let entries: Vec<DeviceSetEntry> = members.iter().map(|d| entry(d)).collect();
        DeviceSet::sign(&keys(signer), &sp, n, at, &entries).unwrap()
    };
    let set1 = sign(&a1, 1, T0, &[&a1, &a2]);
    let set2 = sign(&a2, 2, T0 + 1000, &[&a3, &a1, &a2]);
    let set3 = sign(&a1, 3, T0 + 4000, &[&a1, &a3]);
    for (name, set) in [("set1", &set1), ("set2", &set2), ("set3", &set3)] {
        assert_eq!(
            hex::encode(set.to_bytes()),
            s(&v["statements"][name]),
            "{name}"
        );
        // What was signed reads back and verifies.
        let back = DeviceSet::from_bytes(set.to_bytes()).unwrap();
        back.verify_signature().unwrap();
        assert_eq!(&back, set);
    }
    assert_eq!(
        set1.to_bytes().len(),
        v["lengths"]["set1"].as_u64().unwrap() as usize
    );
}

#[test]
fn core_refuses_to_sign_an_invalid_device_set() {
    let [a1, a2, a3] = c::alex();
    let sp = uuid(ALEX);
    let k = keys(&a1);
    let ok = [entry(&a1), entry(&a2)];
    assert!(DeviceSet::sign(&k, &sp, 1, T0, &ok).is_ok());
    // n of 0, n above 2^53 - 1, issued_at above 2^53 - 1.
    assert!(DeviceSet::sign(&k, &sp, 0, T0, &ok).is_err());
    assert!(DeviceSet::sign(&k, &sp, 1 << 53, T0, &ok).is_err());
    assert!(DeviceSet::sign(&k, &sp, 1, 1 << 53, &ok).is_err());
    // Empty list, signer not listed, duplicate, wrong X25519 key for the signer.
    assert!(DeviceSet::sign(&k, &sp, 1, T0, &[]).is_err());
    assert!(DeviceSet::sign(&k, &sp, 1, T0, &[entry(&a2), entry(&a3)]).is_err());
    assert!(DeviceSet::sign(&k, &sp, 1, T0, &[entry(&a1), entry(&a1)]).is_err());
    let wrong_x = DeviceSetEntry {
        x25519: a2.x_pk,
        ..entry(&a1)
    };
    assert!(DeviceSet::sign(&k, &sp, 1, T0, &[wrong_x]).is_err());
    // More than 64 entries.
    let mut many = vec![entry(&a1)];
    for i in 0..DEVICE_SET_MAX_ENTRIES {
        many.push(DeviceSetEntry {
            ed25519: [i as u8 + 1; 32],
            x25519: [0; 32],
            flags: 0,
        });
    }
    assert!(DeviceSet::sign(&k, &sp, 1, T0, &many).is_err());
    // Flag bits other than bit 0 are written as 0.
    let loud = DeviceSetEntry {
        flags: 0xff,
        ..entry(&a1)
    };
    let set = DeviceSet::sign(&k, &sp, 1, T0, &[loud]).unwrap();
    assert_eq!(set.entries[0].flags, FLAG_CONTACT_CAPABLE);
}

// ---------------------------------------------------------------------------
// §3.3 / §3.4: behaviour
// ---------------------------------------------------------------------------

#[test]
fn core_new_device_is_unconfirmed_and_gets_no_offer() {
    let [a1, a2, a3] = c::alex();
    let sp = uuid(ALEX);
    let first =
        accepted(accept(&sp, &a1.ed_pk, None, set_of(&a1, 1, &[&a1, &a2]).to_bytes()).unwrap());
    // The exchange confirms every entry of the first statement.
    assert!(first.entries.iter().all(|e| e.confirmed));
    assert_eq!(first.recipients().count(), 2);

    let second = accepted(
        accept(
            &sp,
            &a1.ed_pk,
            Some(&first),
            set_of(&a2, 2, &[&a1, &a2, &a3]).to_bytes(),
        )
        .unwrap(),
    );
    assert_eq!(second.n, 2);
    // A1 and A2 keep their flag, A3 is new and unconfirmed: no offer is sealed to it.
    assert!(second.entry(&a1.ed_pk).unwrap().confirmed);
    assert!(second.entry(&a2.ed_pk).unwrap().confirmed);
    let new = second.entry(&a3.ed_pk).unwrap();
    assert!(!new.confirmed && new.contact_capable());
    let to: Vec<[u8; 32]> = second.recipients().map(|e| e.ed25519).collect();
    assert!(!to.contains(&a3.ed_pk) && to.len() == 2);
    assert_eq!(second.unconfirmed().count(), 1);

    // The user confirms it.
    let mut second = second;
    assert!(second.confirm(&a3.ed_pk));
    assert!(!second.confirm(&[9; 32]));
    assert_eq!(second.recipients().count(), 3);
}

#[test]
fn core_a_device_that_changes_its_x25519_key_is_unconfirmed_again() {
    let [a1, a2, _] = c::alex();
    let sp = uuid(ALEX);
    let first =
        accepted(accept(&sp, &a1.ed_pk, None, set_of(&a1, 1, &[&a1, &a2]).to_bytes()).unwrap());
    // A1 signs n = 2 in which A2 keeps its Ed25519 key but presents another X25519 key.
    let swapped = DeviceSetEntry {
        x25519: [0x77; 32],
        ..entry(&a2)
    };
    let wire = DeviceSet::sign(&keys(&a1), &sp, 2, T0 + 2000, &[entry(&a1), swapped])
        .unwrap()
        .to_bytes()
        .to_vec();
    let second = accepted(accept(&sp, &a1.ed_pk, Some(&first), &wire).unwrap());
    assert!(second.entry(&a1.ed_pk).unwrap().confirmed);
    assert!(
        !second.entry(&a2.ed_pk).unwrap().confirmed,
        "a confirmation is about the keys the user saw"
    );
}

#[test]
fn core_revocation_removes_the_device_at_once() {
    let [a1, a2, a3] = c::alex();
    let sp = uuid(ALEX);
    let first = accepted(
        accept(
            &sp,
            &a1.ed_pk,
            None,
            set_of(&a1, 1, &[&a1, &a2, &a3]).to_bytes(),
        )
        .unwrap(),
    );
    let second = accepted(
        accept(
            &sp,
            &a1.ed_pk,
            Some(&first),
            set_of(&a1, 2, &[&a1, &a3]).to_bytes(),
        )
        .unwrap(),
    );
    assert!(!second.lists(&a2.ed_pk));
    // The removed device can no longer sign: its newer statement has no continuity, and its older
    // one is a replay.
    let by_removed = set_of(&a2, 3, &[&a1, &a2, &a3]);
    let got = accept(&sp, &a1.ed_pk, Some(&second), by_removed.to_bytes()).unwrap();
    assert_eq!(got, SetOutcome::Ignored(IgnoredReason::NoContinuity));
    let replay = set_of(&a2, 1, &[&a1, &a2, &a3]);
    let got = accept(&sp, &a1.ed_pk, Some(&second), replay.to_bytes()).unwrap();
    assert_eq!(
        got,
        SetOutcome::Stale,
        "a replay is not a loss of continuity"
    );
}

#[test]
fn core_replay_is_stale_and_the_same_statement_is_a_noop() {
    let [a1, a2, _] = c::alex();
    let sp = uuid(ALEX);
    let one = set_of(&a1, 1, &[&a1, &a2]);
    let two = set_of(&a2, 2, &[&a1, &a2]);
    let first = accepted(accept(&sp, &a1.ed_pk, None, one.to_bytes()).unwrap());
    assert_eq!(
        accept(&sp, &a1.ed_pk, Some(&first), one.to_bytes()).unwrap(),
        SetOutcome::Noop
    );
    let second = accepted(accept(&sp, &a1.ed_pk, Some(&first), two.to_bytes()).unwrap());
    assert_eq!(
        accept(&sp, &a1.ed_pk, Some(&second), one.to_bytes()).unwrap(),
        SetOutcome::Stale
    );
    assert_eq!(
        accept(&sp, &a1.ed_pk, Some(&second), two.to_bytes()).unwrap(),
        SetOutcome::Noop
    );
}

#[test]
fn core_no_continuity_is_ignored_and_never_suspends() {
    let [a1, a2, _] = c::alex();
    let x = Device::new("X", 0x70, 0xb0);
    let sp = uuid(ALEX);
    let first =
        accepted(accept(&sp, &a1.ed_pk, None, set_of(&a1, 1, &[&a1, &a2]).to_bytes()).unwrap());
    // Anybody can sign a statement for a space id: n above, same n, any content.
    for n in [1, 2, 9] {
        let outsider = DeviceSet::sign(&keys(&x), &sp, n, T0, &[entry(&x)]).unwrap();
        let got = accept(&sp, &a1.ed_pk, Some(&first), outsider.to_bytes()).unwrap();
        assert_eq!(
            got,
            if n < first.n {
                SetOutcome::Stale
            } else {
                SetOutcome::Ignored(IgnoredReason::NoContinuity)
            },
            "n = {n}"
        );
        assert!(!matches!(got, SetOutcome::Suspended { .. }));
    }
    // From the exchange only the anchor may sign.
    let by_a2 = set_of(&a2, 1, &[&a1, &a2]);
    assert_eq!(
        accept(&sp, &a1.ed_pk, None, by_a2.to_bytes()).unwrap_err(),
        CoreError::UntrustedSigner
    );
    // Another space, a corrupted signature, a corrupted body.
    let lea = DeviceSet::sign(
        &keys(&c::lea()[0]),
        &uuid(LEA),
        1,
        T0,
        &[entry(&c::lea()[0])],
    )
    .unwrap();
    assert_eq!(
        accept(&sp, &a1.ed_pk, None, lea.to_bytes()).unwrap_err(),
        CoreError::SpaceMismatch
    );
    let mut bad = set_of(&a1, 2, &[&a1, &a2]).to_bytes().to_vec();
    let last = bad.len() - 1;
    bad[last] ^= 1;
    assert_eq!(
        accept(&sp, &a1.ed_pk, Some(&first), &bad).unwrap_err(),
        CoreError::InvalidSignature
    );
    assert_eq!(
        accept(&sp, &a1.ed_pk, Some(&first), &bad[..bad.len() - 1])
            .unwrap_err()
            .code(),
        "malformed_statement"
    );
}

#[test]
fn core_a_fork_suspends_and_a_higher_statement_of_both_branches_heals_it() {
    let [a1, a2, a3] = c::alex();
    let sp = uuid(ALEX);
    let first =
        accepted(accept(&sp, &a1.ed_pk, None, set_of(&a1, 1, &[&a1, &a2]).to_bytes()).unwrap());
    let branch_a = accepted(
        accept(
            &sp,
            &a1.ed_pk,
            Some(&first),
            set_of(&a2, 2, &[&a1, &a2, &a3]).to_bytes(),
        )
        .unwrap(),
    );
    // Same n, different bytes, signed by an accepted device: a fork.
    let other = DeviceSet::sign(&keys(&a1), &sp, 2, T0 + 2000, &[entry(&a1), entry(&a2)]).unwrap();
    let got = accept(&sp, &a1.ed_pk, Some(&branch_a), other.to_bytes()).unwrap();
    let SetOutcome::Suspended {
        reason,
        other: branch_b,
    } = got
    else {
        panic!("a fork must suspend the link");
    };
    assert_eq!(reason, SuspendedReason::Fork);
    assert_eq!(branch_b.n, 2);
    assert_eq!(branch_b.to_bytes(), other.to_bytes());
    assert_eq!(
        accept(&sp, &a1.ed_pk, Some(&branch_a), other.to_bytes())
            .unwrap()
            .tag(),
        "suspended:fork"
    );

    // A3 is only in the first branch: it cannot heal. A1 is in both: it can.
    let by_a3 = set_of(&a3, 3, &[&a1, &a3]);
    assert_eq!(
        heal(&sp, &branch_a, &branch_b, by_a3.to_bytes()).unwrap(),
        SetOutcome::Ignored(IgnoredReason::NoContinuity)
    );
    // Not above both branches: stale, even from the right signer.
    let flat = set_of(&a1, 2, &[&a1, &a2]);
    assert_eq!(
        heal(&sp, &branch_a, &branch_b, flat.to_bytes()).unwrap(),
        SetOutcome::Stale
    );
    let healed = accepted(
        heal(
            &sp,
            &branch_a,
            &branch_b,
            set_of(&a1, 3, &[&a1, &a2, &a3]).to_bytes(),
        )
        .unwrap(),
    );
    assert_eq!(healed.n, 3);
    // A1 and A2 were confirmed; A3 was listed by the first branch but never confirmed by the user
    // (it appeared after the exchange): it is still unconfirmed.
    assert!(healed.entry(&a1.ed_pk).unwrap().confirmed);
    assert!(healed.entry(&a2.ed_pk).unwrap().confirmed);
    assert!(!healed.entry(&a3.ed_pk).unwrap().confirmed);
}

// ---------------------------------------------------------------------------
// statements.json (§5)
// ---------------------------------------------------------------------------

fn link_record() -> LinkRecord {
    let [a1, ..] = c::alex();
    let [l1, l2, _] = c::lea();
    LinkRecord {
        own_space: uuid(ALEX),
        peer_space: uuid(LEA),
        at_ms: T0 + 9000,
        generation: 1,
        state: LinkState::Active,
        level: Some(VerificationLevel::Remote),
        favourite: true,
        peer_anchor: l1.ed_pk,
        own_anchor: a1.ed_pk,
        accepted_n: 1,
        devices: vec![
            LinkDevice {
                ed25519: l1.ed_pk,
                confirmed: true,
            },
            LinkDevice {
                ed25519: l2.ed_pk,
                confirmed: false,
            },
        ],
        petname: "Léa".into(),
        presented_name: "Léa D.".into(),
    }
}

fn outgoing_record() -> OutgoingOfferRecord {
    OutgoingOfferRecord {
        own_space: uuid(ALEX),
        peer_space: uuid(LEA),
        offer_id: uuid(OFFER_ID),
        at_ms: T0 + 9500,
        created_at_ms: T0 + 5000,
        state: OfferState::Pending,
        n_files: 2,
        total_bytes: 65_646,
        first_name: "report.pdf".into(),
    }
}

fn outcome_record() -> OutcomeRecord {
    OutcomeRecord {
        own_space: uuid(ALEX),
        peer_space: uuid(LEA),
        offer_id: uuid(OFFER_ID),
        at_ms: T0 + 9600,
        outcome: OutcomeKind::Accepted,
    }
}

#[test]
fn core_rebuilds_statements_json_byte_for_byte_and_reads_it_back() {
    let v = load("statements.json");
    let signer = keys(&c::alex()[1]);
    let max = v["max_wire_len"].as_u64().unwrap() as usize;
    assert_eq!(max, STATEMENT_WIRE_MAX);

    let link = LinkStatement::sign(&signer, link_record()).unwrap();
    assert_eq!(
        hex::encode(link.to_bytes()),
        s(&v["link_statement"]["wire"])
    );
    assert_eq!(
        link.to_bytes().len() as u64,
        v["link_statement"]["len"].as_u64().unwrap()
    );
    let back = LinkStatement::from_bytes(&hx(&v["link_statement"]["wire"])).unwrap();
    back.verify_signature().unwrap();
    assert_eq!(back, link);
    assert_eq!(back.record, link_record());

    let out = OutgoingOffer::sign(&signer, outgoing_record()).unwrap();
    assert_eq!(hex::encode(out.to_bytes()), s(&v["outgoing_offer"]["wire"]));
    let back = OutgoingOffer::from_bytes(&hx(&v["outgoing_offer"]["wire"])).unwrap();
    back.verify_signature().unwrap();
    assert_eq!(back, out);
    assert_eq!(back.record, outgoing_record());

    let done = OfferOutcome::sign(&signer, outcome_record()).unwrap();
    assert_eq!(hex::encode(done.to_bytes()), s(&v["offer_outcome"]["wire"]));
    let back = OfferOutcome::from_bytes(&hx(&v["offer_outcome"]["wire"])).unwrap();
    back.verify_signature().unwrap();
    assert_eq!(back, done);
    assert_eq!(back.record, outcome_record());

    for wire in [link.to_bytes(), out.to_bytes(), done.to_bytes()] {
        assert!(wire.len() <= max);
    }
}

#[test]
fn core_statements_reject_what_a_reader_must_reject() {
    let signer = keys(&c::alex()[1]);
    let link = LinkStatement::sign(&signer, link_record()).unwrap();
    let wire = link.to_bytes().to_vec();
    // Truncated, trailing byte, wrong label, altered body (signature fails).
    assert!(LinkStatement::from_bytes(&wire[..wire.len() - 1]).is_err());
    let mut longer = wire.clone();
    longer.insert(wire.len() - 64, 0);
    assert!(LinkStatement::from_bytes(&longer).is_err());
    let mut label = wire.clone();
    label[3] ^= 1;
    assert!(LinkStatement::from_bytes(&label).is_err());
    let mut body = wire.clone();
    body[60] ^= 1;
    assert_eq!(
        LinkStatement::from_bytes(&body)
            .unwrap()
            .verify_signature()
            .unwrap_err(),
        CoreError::InvalidSignature
    );
    // One statement is never read as another.
    assert!(OutgoingOffer::from_bytes(&wire).is_err());
    assert!(OfferOutcome::from_bytes(&wire).is_err());
    let outcome = OfferOutcome::sign(&signer, outcome_record()).unwrap();
    assert!(LinkStatement::from_bytes(outcome.to_bytes()).is_err());
    // Unknown state and level, generation 0, a counter above 2^53 - 1.
    for (what, record) in [
        (
            "generation 0",
            LinkRecord {
                generation: 0,
                ..link_record()
            },
        ),
        (
            "at_ms",
            LinkRecord {
                at_ms: 1 << 53,
                ..link_record()
            },
        ),
        (
            "accepted_n",
            LinkRecord {
                accepted_n: 1 << 53,
                ..link_record()
            },
        ),
    ] {
        assert!(LinkStatement::sign(&signer, record).is_err(), "{what}");
    }
    // The state and level bytes sit at a fixed offset after the label (25 + 1), two spaces, at_ms
    // and generation.
    let at_state = tomi_core::labels::CONTACT_SIG_LINK.len() + 1 + 16 + 16 + 8 + 4;
    let mut bad_state = wire.clone();
    bad_state[at_state] = 3;
    assert!(LinkStatement::from_bytes(&bad_state).is_err());
    let mut bad_level = wire.clone();
    bad_level[at_state + 1] = 3;
    assert!(LinkStatement::from_bytes(&bad_level).is_err());
    let mut level_none = wire.clone();
    level_none[at_state + 1] = 0;
    assert_eq!(
        LinkStatement::from_bytes(&level_none).unwrap().record.level,
        None
    );
    let out = OutgoingOffer::sign(&signer, outgoing_record()).unwrap();
    let mut bad = out.to_bytes().to_vec();
    bad[tomi_core::labels::CONTACT_SIG_OUTGOING_OFFER.len() + 1 + 16 * 3 + 16] = 9; // state byte after label, three ids and two times
    assert!(OutgoingOffer::from_bytes(&bad).is_err());
}

#[test]
fn core_an_oversized_statement_is_refused_to_read_and_to_sign() {
    let signer = keys(&c::alex()[1]);
    // The largest record the format allows still fits an item state.
    let max = LinkRecord {
        devices: (0..32u8)
            .map(|i| LinkDevice {
                ed25519: [i; 32],
                confirmed: i % 2 == 0,
            })
            .collect(),
        petname: "p".repeat(255),
        presented_name: "q".repeat(PRESENTED_NAME_MAX_BYTES),
        ..link_record()
    };
    let fits = LinkStatement::sign(&signer, max.clone()).unwrap();
    assert!(fits.to_bytes().len() <= STATEMENT_WIRE_MAX);
    // 33 devices cannot be linked.
    let mut too_many = max.clone();
    too_many.devices.push(LinkDevice {
        ed25519: [99; 32],
        confirmed: true,
    });
    assert_eq!(
        LinkStatement::sign(&signer, too_many).unwrap_err(),
        CoreError::Contact(ContactError::DeviceSetTooLarge)
    );
    // A petname above 255 bytes is refused, never cut.
    let long_petname = LinkRecord {
        petname: "p".repeat(256),
        ..link_record()
    };
    assert!(LinkStatement::sign(&signer, long_petname).is_err());
    // A wire form above 2 047 bytes is not read, whatever it contains.
    let padded = vec![0u8; STATEMENT_WIRE_MAX + 1];
    assert!(LinkStatement::from_bytes(&padded).is_err());
    assert!(OutgoingOffer::from_bytes(&padded).is_err());
    assert!(OfferOutcome::from_bytes(&padded).is_err());
    let mut grown = fits.to_bytes().to_vec();
    grown.extend(vec![0u8; STATEMENT_WIRE_MAX - grown.len() + 1]);
    assert!(LinkStatement::from_bytes(&grown).is_err());
}

#[test]
fn core_a_long_presented_name_is_cut_in_the_record_only_on_a_char_boundary() {
    let signer = keys(&c::alex()[1]);
    // 100 x 'é' is 200 bytes: cut to 128 bytes, i.e. 64 characters, never inside a character.
    let long = "é".repeat(100);
    let statement = LinkStatement::sign(
        &signer,
        LinkRecord {
            presented_name: long.clone(),
            ..link_record()
        },
    )
    .unwrap();
    assert_eq!(statement.record.presented_name, "é".repeat(64));
    assert!(statement.record.presented_name.len() <= PRESENTED_NAME_MAX_BYTES);
    // 127 ASCII bytes then a 3-byte character: the character does not fit and is dropped whole.
    let edge = format!("{}€", "a".repeat(127));
    let statement = LinkStatement::sign(
        &signer,
        LinkRecord {
            presented_name: edge,
            ..link_record()
        },
    )
    .unwrap();
    assert_eq!(statement.record.presented_name, "a".repeat(127));
    // The first name of an offer record is cut the same way.
    let offer = OutgoingOffer::sign(
        &signer,
        OutgoingOfferRecord {
            first_name: long,
            ..outgoing_record()
        },
    )
    .unwrap();
    assert_eq!(offer.record.first_name, "é".repeat(64));
}

#[test]
fn core_the_author_of_a_record_must_be_a_member_of_the_own_space() {
    let [a1, a2, _] = c::alex();
    let [l1, ..] = c::lea();
    let own = keys(&a1);
    let mut trust = TrustStore::new(ALEX, &own.public(), 1).unwrap();
    trust.add_verified_peer(&keys(&a2).public()).unwrap();
    let link_by = |d: &Device| LinkStatement::sign(&keys(d), link_record()).unwrap();
    link_by(&a1).verify(&trust).unwrap();
    link_by(&a2).verify(&trust).unwrap();
    // A device that is not a member of the space, a record of another space.
    assert_eq!(
        link_by(&l1).verify(&trust).unwrap_err(),
        CoreError::UntrustedSigner
    );
    let foreign = TrustStore::new(LEA, &keys(&l1).public(), 1).unwrap();
    assert_eq!(
        link_by(&a1).verify(&foreign).unwrap_err(),
        CoreError::SpaceMismatch
    );
    let out = OutgoingOffer::sign(&keys(&a2), outgoing_record()).unwrap();
    out.verify(&trust).unwrap();
    assert_eq!(out.verify(&foreign).unwrap_err(), CoreError::SpaceMismatch);
    let done = OfferOutcome::sign(&keys(&l1), outcome_record()).unwrap();
    assert_eq!(done.verify(&trust).unwrap_err(), CoreError::UntrustedSigner);
}

// ---------------------------------------------------------------------------
// Convergence of link records (§5)
// ---------------------------------------------------------------------------

fn link(generation: u32, state: LinkState, at_ms: u64) -> LinkStatement {
    LinkStatement::sign(
        &keys(&c::alex()[1]),
        LinkRecord {
            generation,
            state,
            at_ms,
            ..link_record()
        },
    )
    .unwrap()
}

#[test]
fn core_removed_beats_active_whatever_the_clock() {
    // A device with a fast clock writes `active` far in the future: it cannot undo the removal.
    let removed = link(1, LinkState::Removed, T0);
    let fast_active = link(1, LinkState::Active, T0 + 10 * 86_400_000);
    assert_eq!(link_winner(&removed, &fast_active), &removed);
    assert_eq!(link_winner(&fast_active, &removed), &removed);
    let suspended = link(1, LinkState::Suspended, T0 + 5);
    assert_eq!(link_winner(&suspended, &fast_active), &suspended);
    assert_eq!(link_winner(&removed, &suspended), &removed);
    assert_eq!(link_winner(&suspended, &removed), &removed);
}

#[test]
fn core_a_new_exchange_revives_a_removed_link_only_with_a_higher_generation() {
    let removed = link(1, LinkState::Removed, T0 + 1_000_000);
    let again = link(2, LinkState::Active, T0);
    assert_eq!(link_winner(&removed, &again), &again);
    assert_eq!(link_winner(&again, &removed), &again);
    // Higher generation wins even against a removal with a later time.
    assert_eq!(again.cmp_precedence(&removed), Ordering::Greater);
}

#[test]
fn core_equal_states_are_ordered_by_time_then_by_wire_bytes() {
    let early = link(1, LinkState::Active, T0);
    let late = link(1, LinkState::Active, T0 + 1);
    assert_eq!(link_winner(&early, &late), &late);
    assert_eq!(link_winner(&late, &early), &late);
    // Same generation, state and time, different content: the greater wire bytes win, in either order.
    let signer = keys(&c::alex()[1]);
    let x = LinkStatement::sign(
        &signer,
        LinkRecord {
            petname: "Lea".into(),
            ..link_record()
        },
    )
    .unwrap();
    let y = LinkStatement::sign(
        &signer,
        LinkRecord {
            petname: "Leb".into(),
            ..link_record()
        },
    )
    .unwrap();
    let expected = if x.to_bytes() > y.to_bytes() { &x } else { &y };
    assert_eq!(link_winner(&x, &y), expected);
    assert_eq!(link_winner(&y, &x), expected);
    // The same statement twice.
    assert_eq!(link_winner(&x, &x.clone()), &x);
}

#[test]
fn core_other_records_converge_by_time_then_wire_bytes() {
    let signer = keys(&c::alex()[1]);
    let early = OutgoingOffer::sign(&signer, outgoing_record()).unwrap();
    let late = OutgoingOffer::sign(
        &signer,
        OutgoingOfferRecord {
            at_ms: T0 + 9501,
            state: OfferState::Accepted,
            ..outgoing_record()
        },
    )
    .unwrap();
    assert_eq!(early.cmp_precedence(&late), Ordering::Less);
    assert_eq!(late.cmp_precedence(&early), Ordering::Greater);
    assert_eq!(early.cmp_precedence(&early), Ordering::Equal);
    let a = OfferOutcome::sign(&signer, outcome_record()).unwrap();
    let b = OfferOutcome::sign(
        &signer,
        OutcomeRecord {
            outcome: OutcomeKind::Refused,
            ..outcome_record()
        },
    )
    .unwrap();
    assert_eq!(a.cmp_precedence(&b), a.to_bytes().cmp(b.to_bytes()));
}

// ---------------------------------------------------------------------------
// Levels: one mapping, three encodings
// ---------------------------------------------------------------------------

#[test]
fn core_level_encodings_are_mapped_in_one_place() {
    use VerificationLevel::{InPerson, Remote};
    // hello mode 0 / 1, LinkStatement level 1 / 2, provenance "in_person" / "remote".
    assert_eq!((InPerson.hello_mode(), Remote.hello_mode()), (0, 1));
    assert_eq!((InPerson.link_code(), Remote.link_code()), (1, 2));
    assert_eq!(
        (InPerson.provenance(), Remote.provenance()),
        ("in_person", "remote")
    );
    // And back.
    assert_eq!(VerificationLevel::from_hello_mode(0), Some(InPerson));
    assert_eq!(VerificationLevel::from_hello_mode(1), Some(Remote));
    assert_eq!(VerificationLevel::from_hello_mode(2), None);
    assert_eq!(
        VerificationLevel::from_link_code(1).unwrap(),
        Some(InPerson)
    );
    assert_eq!(VerificationLevel::from_link_code(2).unwrap(), Some(Remote));
    assert_eq!(VerificationLevel::from_link_code(0).unwrap(), None);
    assert!(VerificationLevel::from_link_code(3).is_err());
    assert_eq!(
        VerificationLevel::from_provenance("in_person"),
        Some(InPerson)
    );
    assert_eq!(VerificationLevel::from_provenance("remote"), Some(Remote));
    assert_eq!(VerificationLevel::from_provenance("Remote"), None);
    // Every level round-trips through every encoding.
    for l in [InPerson, Remote] {
        assert_eq!(VerificationLevel::from_hello_mode(l.hello_mode()), Some(l));
        assert_eq!(
            VerificationLevel::from_link_code(l.link_code()).unwrap(),
            Some(l)
        );
        assert_eq!(VerificationLevel::from_provenance(l.provenance()), Some(l));
    }
    // The link takes the weaker declaration (§4.6).
    assert_eq!(InPerson.weaker(InPerson), InPerson);
    assert_eq!(InPerson.weaker(Remote), Remote);
    assert_eq!(Remote.weaker(InPerson), Remote);
    assert_eq!(Remote.weaker(Remote), Remote);
}

// ---------------------------------------------------------------------------
// exchange.json: pin and safety code (§4.5)
// ---------------------------------------------------------------------------

#[test]
fn core_safety_code_matches_the_vector_and_is_symmetric() {
    let v = load("exchange.json");
    let [a1, ..] = c::alex();
    let [l1, ..] = c::lea();
    let pin_a = pin(&uuid(ALEX), &a1.ed_pk);
    let pin_l = pin(&uuid(LEA), &l1.ed_pk);
    assert_eq!(hex::encode(pin_a), s(&v["link"]["pin_alex"]));
    assert_eq!(hex::encode(pin_l), s(&v["link"]["pin_lea"]));
    let code = safety_code(&pin_a, &pin_l);
    assert_eq!(code, s(&v["link"]["safety_code"]));
    // The same from both sides.
    assert_eq!(code, safety_code(&pin_l, &pin_a));
    // 20 digits in 5 groups of 4.
    let groups: Vec<&str> = code.split(' ').collect();
    assert_eq!(groups.len(), 5);
    assert!(groups
        .iter()
        .all(|g| g.len() == 4 && g.bytes().all(|b| b.is_ascii_digit())));
    assert_eq!(code.replace(' ', "").len(), SAFETY_CODE_DIGITS);
}

#[test]
fn core_safety_code_changes_with_either_pin() {
    let [a1, a2, _] = c::alex();
    let [l1, l2, _] = c::lea();
    let base = safety_code(&pin(&uuid(ALEX), &a1.ed_pk), &pin(&uuid(LEA), &l1.ed_pk));
    // Another anchor on either side, another space.
    let other_anchor = safety_code(&pin(&uuid(ALEX), &a2.ed_pk), &pin(&uuid(LEA), &l1.ed_pk));
    let other_peer = safety_code(&pin(&uuid(ALEX), &a1.ed_pk), &pin(&uuid(LEA), &l2.ed_pk));
    let other_space = safety_code(&pin(&uuid(LEA), &a1.ed_pk), &pin(&uuid(LEA), &l1.ed_pk));
    for other in [&other_anchor, &other_peer, &other_space] {
        assert_ne!(&base, other);
        assert_eq!(other.replace(' ', "").len(), SAFETY_CODE_DIGITS);
    }
    assert_ne!(other_anchor, other_peer);
    // Adding or removing other devices does not change it: it depends on the two pins only.
    let same = safety_code(&pin(&uuid(LEA), &l1.ed_pk), &pin(&uuid(ALEX), &a1.ed_pk));
    assert_eq!(base, same);
    // Leading zeros are kept: the width is always 20 digits.
    for i in 0..64u8 {
        let code = safety_code(&pin(&[i; 16], &[i; 32]), &pin(&[i ^ 0x55; 16], &[i; 32]));
        assert_eq!(code.replace(' ', "").len(), SAFETY_CODE_DIGITS);
        assert_eq!(code.matches(' ').count(), 4);
    }
}

// ---------------------------------------------------------------------------
// names.json (§7.1, §7.4)
// ---------------------------------------------------------------------------

#[test]
fn core_names_and_mime_replay_from_the_file() {
    let v = load("names.json");
    let names = v["names"].as_array().unwrap();
    assert!(names.len() >= 17);
    for case in names {
        let input = String::from_utf8(hx(&case["input_hex"])).unwrap();
        let got = sanitize_name(&input);
        assert_eq!(got, s(&case["expect"]), "{}", s(&case["id"]));
        assert_eq!(hex::encode(got.as_bytes()), s(&case["expect_hex"]));
        assert!(got.len() <= 255);
        // Sanitising twice changes nothing.
        assert_eq!(sanitize_name(&got), got, "{}", s(&case["id"]));
    }
    for m in v["mime"].as_array().unwrap() {
        assert_eq!(mime_for(s(&m["name"])), s(&m["mime"]), "{}", s(&m["name"]));
    }
}

#[test]
fn core_mime_table_is_the_fixed_one_and_never_types_active_content() {
    let table = [
        ("a.pdf", "application/pdf"),
        ("a.PNG", "image/png"),
        ("a.jpg", "image/jpeg"),
        ("a.JPEG", "image/jpeg"),
        ("a.gif", "image/gif"),
        ("a.webp", "image/webp"),
        ("a.txt", "text/plain"),
        ("a.md", "text/markdown"),
        ("a.csv", "text/csv"),
        ("a.json", "application/json"),
        ("a.zip", "application/zip"),
        ("a.mp3", "audio/mpeg"),
        ("a.mp4", "video/mp4"),
    ];
    for (name, mime) in table {
        assert_eq!(mime_for(name), mime, "{name}");
    }
    for name in [
        "a.html",
        "a.htm",
        "a.svg",
        "a.js",
        "a.xhtml",
        "a.xml",
        "a.exe",
        "a.bat",
        "a.ps1",
        "a.hta",
        "a.pdf.html",
        "noext",
        "a.",
        "",
    ] {
        assert_eq!(mime_for(name), "application/octet-stream", "{name}");
    }
}

#[test]
fn core_sanitised_names_never_carry_what_the_spec_drops() {
    for raw in [
        "../../x/y\\z:w.txt",
        "a\u{202e}b\u{200b}c\u{feff}d\u{00ad}e\u{2066}f\u{fff9}g.txt",
        "  \t spaced \n\r out  ",
        "\u{7}\u{8}",
    ] {
        let clean = sanitize_name(raw);
        assert!(!clean.is_empty() && clean.len() <= 255);
        assert!(!clean.contains(['/', '\\', ':']), "{clean:?}");
        assert!(!clean.chars().any(char::is_control), "{clean:?}");
        assert!(!clean
            .contains(['\u{202e}', '\u{200b}', '\u{feff}', '\u{00ad}', '\u{2066}', '\u{fff9}']));
        assert!(!clean.starts_with([' ', '.']) && !clean.ends_with([' ', '.']));
    }
    // Reserved device names are judged on the part before the first dot.
    for (raw, want) in [
        ("CON", "_CON"),
        ("nul.txt", "_nul.txt"),
        ("Aux.tar.gz", "_Aux.tar.gz"),
        ("com5", "_com5"),
        ("LPT9.log", "_LPT9.log"),
        ("con.x/y", "_con.xy"),
    ] {
        assert_eq!(sanitize_name(raw), want, "{raw}");
    }
    for raw in ["com0", "COM10", "console.txt", "lpt"] {
        assert_eq!(sanitize_name(raw), raw, "{raw}");
    }
    // A long name keeps a short extension and cuts the base on a character boundary.
    let long = format!("{}.tar.gz", "日".repeat(200));
    let got = sanitize_name(&long);
    assert!(got.len() <= 255 && got.ends_with(".gz"), "{got}");
    // An extension longer than 16 bytes is not preserved as an extension.
    let weird = format!("{}.{}", "a".repeat(100), "b".repeat(300));
    assert!(sanitize_name(&weird).len() <= 255);
}

// ---------------------------------------------------------------------------
// Error codes
// ---------------------------------------------------------------------------

#[test]
fn core_contact_error_codes_are_stable() {
    use ContactError::*;
    let table = [
        (OfferMalformed, "offer_malformed"),
        (OfferUnsupported, "offer_unsupported"),
        (OfferNotForLink, "offer_not_for_link"),
        (OfferNotForMe, "offer_not_for_me"),
        (OfferDecryptionFailed, "offer_decryption_failed"),
        (OfferSecretRefused, "offer_secret_refused"),
        (OfferBlobMismatch, "offer_blob_mismatch"),
        (OfferStale, "offer_stale"),
        (OfferReplayed, "offer_replayed"),
        (OfferSenderUnknown, "offer_sender_unknown"),
        (OfferSignatureInvalid, "offer_signature_invalid"),
        (OfferTooLarge, "offer_too_large"),
        (TooManyRecipientDevices, "too_many_recipient_devices"),
        (NoConfirmedRecipient, "no_confirmed_recipient"),
        (SecretNotAllowed, "secret_not_allowed"),
        (SelfLink, "self_link"),
        (DeviceSetTooLarge, "device_set_too_large"),
        (ContactSuspended, "contact_suspended"),
        (ContactNotFound, "contact_not_found"),
        (ContactsUnavailable, "contacts_unavailable"),
        (FullCodeRequired, "full_code_required"),
        (ContactBlocked, "contact_blocked"),
        (ExchangeBusy, "exchange_busy"),
        (PresentedNameRequired, "presented_name_required"),
        (NotAccepted, "not_accepted"),
        (RecipientNotCapable, "recipient_not_capable"),
        (OfferLimit, "offer_limit"),
        (InboxFull, "inbox_full"),
        (OfferClaimed, "offer_claimed"),
        (OfferClosed, "offer_closed"),
        (OfferNotFound, "offer_not_found"),
        (OfferNotFinished, "offer_not_finished"),
        (OfferExpired, "offer_expired"),
        (OfferFileInvalid, "offer_file_invalid"),
        (OfferFilesOnly, "offer_files_only"),
        (UploadExpired, "upload_expired"),
        (StagingLost, "staging_lost"),
    ];
    let mut seen = std::collections::BTreeSet::new();
    for (e, code) in table {
        assert_eq!(e.code(), code);
        assert_eq!(CoreError::Contact(e).code(), code);
        assert_eq!(e.to_string(), code);
        assert!(seen.insert(code), "{code} twice");
    }
}

// ---------------------------------------------------------------------------
// Review additions
// ---------------------------------------------------------------------------

/// Offset of the first device entry of a `LinkStatement` wire form.
fn link_devices_offset() -> usize {
    tomi_core::labels::CONTACT_SIG_LINK.len() + 1 + 16 + 16 + 8 + 4 + 3 + 32 * 3 + 8 + 1
}

#[test]
fn core_link_devices_are_unique_and_the_frozen_order_is_accepted() {
    let signer = keys(&c::alex()[1]);
    let [l1, l2, _] = c::lea();
    let dev = |d: &Device, confirmed| LinkDevice {
        ed25519: d.ed_pk,
        confirmed,
    };
    // The frozen vector lists L1 before L2 although L1's key is the greater: the order is free
    // (the vectors win over a "sorted" rule), duplicates are not.
    assert!(l1.ed_pk > l2.ed_pk);
    let ok = LinkStatement::sign(&signer, link_record()).unwrap();
    let flipped = LinkRecord {
        devices: vec![dev(&l2, false), dev(&l1, true)],
        ..link_record()
    };
    LinkStatement::sign(&signer, flipped).unwrap();
    for devices in [
        vec![dev(&l1, true), dev(&l1, true)],
        vec![dev(&l1, true), dev(&l2, true), dev(&l1, false)],
    ] {
        let record = LinkRecord {
            devices,
            ..link_record()
        };
        assert_eq!(
            LinkStatement::sign(&signer, record).unwrap_err().code(),
            "invalid_input"
        );
    }
    // The reader refuses a duplicate too: repeat the first entry over the second in a valid wire
    // form. The signature is not read before that.
    let at = link_devices_offset();
    let wire = ok.to_bytes().to_vec();
    let mut duplicated = wire.clone();
    duplicated.copy_within(at..at + 33, at + 33);
    assert_eq!(
        LinkStatement::from_bytes(&duplicated).unwrap_err().code(),
        "malformed_statement"
    );
    LinkStatement::from_bytes(&wire).unwrap();
}

#[test]
fn core_suspended_link_is_healed_only_by_heal_never_by_accept() {
    let [a1, a2, a3] = c::alex();
    let sp = uuid(ALEX);
    let first =
        accepted(accept(&sp, &a1.ed_pk, None, set_of(&a1, 1, &[&a1, &a2]).to_bytes()).unwrap());
    let active = LinkTrust::Active(first);
    // A3 joins at n = 2 (branch A) ...
    let (active, out) = active
        .apply(&sp, &a1.ed_pk, set_of(&a2, 2, &[&a1, &a2, &a3]).to_bytes())
        .unwrap();
    assert_eq!(out.tag(), "accepted");
    assert!(active.accepted().unwrap().lists(&a3.ed_pk));
    // ... A1 signs another n = 2 without A3: a fork.
    let fork = DeviceSet::sign(&keys(&a1), &sp, 2, T0 + 2000, &[entry(&a1), entry(&a2)]).unwrap();
    let (suspended, out) = active.apply(&sp, &a1.ed_pk, fork.to_bytes()).unwrap();
    assert_eq!(out.tag(), "suspended:fork");
    assert!(suspended.is_suspended() && suspended.accepted().is_none());

    // n = 3 signed by A3, who is only in branch A. Called on branch A as an active set, `accept`
    // would take it; the suspended link must not.
    let by_a3 = set_of(&a3, 3, &[&a1, &a2, &a3]);
    let LinkTrust::Active(branch_a) = &active else {
        unreachable!()
    };
    assert_eq!(
        accept(&sp, &a1.ed_pk, Some(branch_a), by_a3.to_bytes())
            .unwrap()
            .tag(),
        "accepted",
        "the hole this guards against"
    );
    let (still, out) = suspended.apply(&sp, &a1.ed_pk, by_a3.to_bytes()).unwrap();
    assert_eq!(out, SetOutcome::Ignored(IgnoredReason::NoContinuity));
    assert_eq!(still, suspended, "the link stays suspended");
    // Not above both branches: stale, still suspended.
    let (still, out) = suspended
        .apply(&sp, &a1.ed_pk, set_of(&a1, 2, &[&a1, &a2]).to_bytes())
        .unwrap();
    assert_eq!(out, SetOutcome::Stale);
    assert!(still.is_suspended());
    // A1 is in both branches: n = 3 heals.
    let (healed, out) = suspended
        .apply(&sp, &a1.ed_pk, set_of(&a1, 3, &[&a1, &a2]).to_bytes())
        .unwrap();
    assert_eq!(out.tag(), "accepted");
    assert_eq!(healed.accepted().unwrap().n, 3);
    // Once active again, accept applies once more.
    let (_, out) = healed
        .apply(&sp, &a1.ed_pk, set_of(&a1, 4, &[&a1, &a2]).to_bytes())
        .unwrap();
    assert_eq!(out.tag(), "accepted");
}

/// A branch of a fork: `signer` signs `n` listing `entries`, `confirmed` are the user's.
fn branch(
    signer: &Device,
    n: u64,
    entries: &[DeviceSetEntry],
    confirmed: &[&Device],
) -> AcceptedSet {
    let wire = DeviceSet::sign(&keys(signer), &uuid(ALEX), n, T0 + n * 1000, entries).unwrap();
    let ed: Vec<[u8; 32]> = confirmed.iter().map(|d| d.ed_pk).collect();
    AcceptedSet::from_wire(wire.to_bytes(), &ed).unwrap()
}

#[test]
fn core_heal_keeps_a_confirmation_given_in_either_branch() {
    let [a1, a2, a3] = c::alex();
    let sp = uuid(ALEX);
    let (e1, e2, e3) = (entry(&a1), entry(&a2), entry(&a3));
    // Branch A: A3 is listed but not confirmed. Branch B: A3 is listed and confirmed. A2 is
    // confirmed only in A.
    let a = branch(&a1, 2, &[e1.clone(), e2.clone(), e3.clone()], &[&a1, &a2]);
    let b = branch(&a2, 2, &[e1.clone(), e2.clone(), e3.clone()], &[&a1, &a3]);
    let healed = accepted(heal(&sp, &a, &b, set_of(&a1, 3, &[&a1, &a2, &a3]).to_bytes()).unwrap());
    assert!(healed.entry(&a1.ed_pk).unwrap().confirmed);
    assert!(
        healed.entry(&a2.ed_pk).unwrap().confirmed,
        "confirmed in A only"
    );
    assert!(
        healed.entry(&a3.ed_pk).unwrap().confirmed,
        "confirmed in B only"
    );
    // A device neither branch listed is new: unconfirmed.
    let x = Device::new("X", 0x70, 0xb0);
    let bigger = DeviceSet::sign(&keys(&a1), &sp, 3, T0 + 3000, &[e1, e2, e3, entry(&x)]).unwrap();
    let healed = accepted(heal(&sp, &a, &b, bigger.to_bytes()).unwrap());
    assert!(!healed.entry(&x.ed_pk).unwrap().confirmed);
}

#[test]
fn core_heal_does_not_carry_a_confirmation_to_another_x25519_key() {
    let [a1, a2, a3] = c::alex();
    let sp = uuid(ALEX);
    let (e1, e2) = (entry(&a1), entry(&a2));
    let with_key = |x: [u8; 32]| DeviceSetEntry {
        x25519: x,
        ..entry(&a3)
    };
    let (x_a, x_b, x_c) = (a3.x_pk, [0x31; 32], [0x32; 32]);
    // Branch A lists A3 with its key, confirmed; branch B lists A3 with another key, unconfirmed.
    let a = branch(
        &a1,
        2,
        &[e1.clone(), e2.clone(), with_key(x_a)],
        &[&a1, &a2, &a3],
    );
    let b = branch(
        &a2,
        2,
        &[e1.clone(), e2.clone(), with_key(x_b)],
        &[&a1, &a2],
    );
    let heal_with = |x: [u8; 32]| {
        let s = DeviceSet::sign(
            &keys(&a1),
            &sp,
            3,
            T0 + 3000,
            &[e1.clone(), e2.clone(), with_key(x)],
        )
        .unwrap();
        accepted(heal(&sp, &a, &b, s.to_bytes()).unwrap())
    };
    // The healed statement takes the key B listed: A confirmed another key, B did not confirm it.
    assert!(!heal_with(x_b).entry(&a3.ed_pk).unwrap().confirmed);
    // A key neither branch listed: unconfirmed.
    assert!(!heal_with(x_c).entry(&a3.ed_pk).unwrap().confirmed);
    // The key A confirmed stays confirmed.
    assert!(heal_with(x_a).entry(&a3.ed_pk).unwrap().confirmed);
}

#[test]
fn core_outgoing_offer_is_bounded() {
    let signer = keys(&c::alex()[1]);
    let sign = |n_files, total_bytes| {
        OutgoingOffer::sign(
            &signer,
            OutgoingOfferRecord {
                n_files,
                total_bytes,
                ..outgoing_record()
            },
        )
    };
    sign(1, 0).unwrap();
    sign(MAX_OFFER_FILES as u16, MAX_OFFER_BYTES).unwrap();
    assert!(sign(0, 10).is_err());
    assert!(sign(MAX_OFFER_FILES as u16 + 1, 10).is_err());
    assert!(sign(1, MAX_OFFER_BYTES + 1).is_err());
    assert!(sign(1, 1 << 53).is_err());
    assert!(sign(1, u64::MAX).is_err());
    // The reader applies the same bounds: patch n_files and total_bytes of a valid wire form.
    let wire = OutgoingOffer::sign(&signer, outgoing_record())
        .unwrap()
        .to_bytes()
        .to_vec();
    let at = tomi_core::labels::CONTACT_SIG_OUTGOING_OFFER.len() + 1 + 16 * 3 + 8 + 8 + 1;
    let patched = |n_files: u16, total: u64| {
        let mut w = wire.clone();
        w[at..at + 2].copy_from_slice(&n_files.to_be_bytes());
        w[at + 2..at + 10].copy_from_slice(&total.to_be_bytes());
        OutgoingOffer::from_bytes(&w)
    };
    patched(2, 65_646).unwrap();
    assert!(patched(0, 10).is_err());
    assert!(patched(33, 10).is_err());
    assert!(patched(2, MAX_OFFER_BYTES + 1).is_err());
    assert!(patched(2, 1 << 53).is_err());
    assert!(patched(2, u64::MAX).is_err());
}

#[test]
fn core_device_set_reader_refuses_a_count_above_64_and_trailing_bytes() {
    let [a1, ..] = c::alex();
    let sp = uuid(ALEX);
    let signed = |tbs: Vec<u8>| {
        let mut wire = tbs.clone();
        wire.extend(a1.sign(&tbs));
        wire
    };
    let entries = |count: usize| {
        let mut v = vec![entry(&a1)];
        for i in 0..count - 1 {
            v.push(DeviceSetEntry {
                ed25519: [i as u8 + 1; 32],
                x25519: [0; 32],
                flags: 0,
            });
        }
        v.sort_by_key(|e| e.ed25519);
        v
    };
    // 64 entries is the most; 65 is refused with a well-formed, signed statement.
    for (count, ok) in [(64, true), (65, false)] {
        let tbs = device_set_tbs(&sp, 1, T0, &a1.ed_pk, &entries(count)).unwrap();
        let got = DeviceSet::from_bytes(&signed(tbs));
        assert_eq!(got.is_ok(), ok, "count {count}");
        if !ok {
            assert_eq!(got.unwrap_err().code(), "malformed_statement");
        }
    }
    // A byte after the last entry, inside the signed part.
    let mut tbs = device_set_tbs(&sp, 1, T0, &a1.ed_pk, &entries(2)).unwrap();
    tbs.push(0);
    assert_eq!(
        DeviceSet::from_bytes(&signed(tbs)).unwrap_err().code(),
        "malformed_statement"
    );
    // A byte appended after the signature.
    let good = signed(device_set_tbs(&sp, 1, T0, &a1.ed_pk, &entries(2)).unwrap());
    let mut appended = good.clone();
    appended.push(0);
    assert!(DeviceSet::from_bytes(&appended).is_err());
    assert!(DeviceSet::from_bytes(&good).is_ok());
}
