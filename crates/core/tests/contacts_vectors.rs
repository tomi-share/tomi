//! Conformance to the vectors of `spec/vectors/contacts-v1/` (`spec/contacts-v1.md` §11).
//!
//! Milestone 1 (spec): the vectors are checked against the independent reference
//! (`tests/common/contacts_reference.rs`, primitives and the text of the specification only):
//! 1. the published files are exactly what the reference builds, and `SHA256SUMS` pins them;
//! 2. every case of every file is **replayed from the bytes of the file** (not from the builder)
//!    and must give the result written in the file.
//!
//! Milestone 3 adds the checks of the core's own offer, device-set and exchange code against the same
//! files.
//!
//! CI entry point: `cargo test -p tomi-core --test contacts_vectors`.

#[path = "common/contacts_cases.rs"]
mod contacts_cases;
#[path = "common/contacts_reference.rs"]
mod contacts_reference;
#[path = "common/pairing_reference.rs"]
mod pairing_reference;

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use serde_json::Value;
use sha2::{Digest, Sha256};

use contacts_reference as c;
use pairing_reference::{arr, Device};

const KNOWN_FILES: &[&str] = &[
    "device-set.json",
    "exchange.json",
    "hidden-offer.json",
    "names.json",
    "offer.json",
    "projection.json",
    "statements.json",
];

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

fn device(name: &str) -> Device {
    c::alex()
        .into_iter()
        .chain(c::lea())
        .find(|d| d.name == name)
        .unwrap_or_else(|| panic!("unknown device {name}"))
}

#[test]
fn manifest_is_complete_and_unchanged() {
    let mut on_disk = BTreeSet::new();
    for e in fs::read_dir(dir()).unwrap() {
        let n = e.unwrap().file_name().to_string_lossy().into_owned();
        if n.ends_with(".json") {
            on_disk.insert(n);
        }
    }
    let known: BTreeSet<String> = KNOWN_FILES.iter().map(|n| n.to_string()).collect();
    assert_eq!(
        on_disk, known,
        "every vector file must be listed and checked"
    );
    let sums = fs::read_to_string(dir().join("SHA256SUMS")).unwrap();
    let mut listed = BTreeSet::new();
    for line in sums.lines().filter(|l| !l.trim().is_empty()) {
        let (sum, name) = line.split_once("  ").unwrap();
        let actual = hex::encode(Sha256::digest(fs::read(dir().join(name)).unwrap()));
        assert_eq!(sum, actual, "{name} changed: published vectors are frozen");
        listed.insert(name.to_string());
    }
    assert_eq!(listed, known);
}

#[test]
fn files_are_what_the_reference_builds() {
    assert_eq!(load("device-set.json"), contacts_cases::device_set_json());
    assert_eq!(load("exchange.json"), contacts_cases::exchange_json());
    assert_eq!(load("offer.json"), contacts_cases::offer_json());
    assert_eq!(load("projection.json"), contacts_cases::projection_json());
    assert_eq!(
        load("hidden-offer.json"),
        contacts_cases::hidden_offer_json()
    );
    assert_eq!(load("names.json"), contacts_cases::names_json());
    assert_eq!(load("statements.json"), contacts_cases::statements_json());
}

#[test]
fn device_set_cases_replay_from_the_file() {
    let v = load("device-set.json");
    for case in v["cases"].as_array().unwrap() {
        let space: [u8; 16] = arr(&uuid::Uuid::parse_str(s(&case["space_id"]))
            .unwrap()
            .into_bytes());
        let anchor: [u8; 32] = arr(&hx(&case["anchor"]));
        let prev = match &case["prev"] {
            Value::Null => None,
            p => {
                let wire = hx(&p["wire"]);
                let parsed = c::parse_device_set(&wire).unwrap();
                Some(c::Accepted {
                    n: parsed.n,
                    entries: parsed.entries,
                    wire,
                })
            }
        };
        let got = match c::accept(&space, &anchor, prev.as_ref(), &hx(&case["statement"])) {
            Ok((c::Outcome::Accepted, _)) => "accepted".to_string(),
            Ok((c::Outcome::Noop, _)) => "noop".into(),
            Ok((c::Outcome::Stale, _)) => "stale".into(),
            Ok((c::Outcome::Suspended(w), _)) => format!("suspended:{w}"),
            Ok((c::Outcome::Ignored(w), _)) => format!("ignored:{w}"),
            Err(e) => format!("error:{e}"),
        };
        assert_eq!(got, s(&case["expect"]), "{}", s(&case["id"]));
    }
}

fn ctx_of(v: &Value) -> c::ProofCtx {
    c::ProofCtx {
        sid: arr(&hx(&v["sid"])),
        ya: arr(&hx(&v["ya"])),
        yb: arr(&hx(&v["yb"])),
        sender_role: v["sender_role"].as_u64().unwrap() as u8,
    }
}

#[test]
fn fork_healing_replays_from_the_file() {
    let v = load("device-set.json");
    let acc = |p: &Value| {
        let wire = hx(&p["wire"]);
        let parsed = c::parse_device_set(&wire).unwrap();
        c::Accepted {
            n: parsed.n,
            entries: parsed.entries,
            wire,
        }
    };
    for case in v["fork_heal"].as_array().unwrap() {
        let space: [u8; 16] = arr(uuid::Uuid::parse_str(s(&case["space_id"]))
            .unwrap()
            .as_bytes());
        let got = match c::heal(
            &space,
            &acc(&case["branch_a"]),
            &acc(&case["branch_b"]),
            &hx(&case["statement"]),
        ) {
            Ok(_) => "accepted".to_string(),
            Err(e) => format!("error:{e}"),
        };
        assert_eq!(got, s(&case["expect"]), "{}", s(&case["id"]));
    }
}

#[test]
fn exchange_session_and_failures_replay_from_the_file() {
    let v = load("exchange.json");
    let e = c::exchange_inputs();
    let vals = c::exchange_values(&e);
    assert_eq!(hex::encode(vals.isk), s(&v["values"]["ISK"]));
    assert_eq!(format!("{:06}", vals.sas), s(&v["values"]["SAS"]));
    // A pairing session on the same inputs derives something else.
    assert_ne!(hex::encode(c::pairing_isk(&e)), s(&v["values"]["ISK"]));
    // The frames open with the keys, in both directions.
    let reveal = hx(&v["frames"]["reveal"]);
    let hello = c::xchg_open(&vals.keys, 0x03, &e.sid, &reveal[34..]).unwrap();
    assert_eq!(hex::encode(&hello), s(&v["bodies"]["inviter_hello"]));
    let own = *uuid::Uuid::parse_str(contacts_reference::LEA_SPACE)
        .unwrap()
        .as_bytes();
    let ctx_a = c::ProofCtx {
        sid: e.sid,
        ya: vals.ya_pub,
        yb: vals.yb_pub,
        sender_role: 0,
    };
    assert!(c::read_hello(&hello, &own, &ctx_a).is_ok());
    let jh = hx(&v["frames"]["joiner_hello"]);
    assert!(c::xchg_open(&vals.keys, 0x04, &e.sid, &jh[2..]).is_some());
    for f in ["joiner_confirm", "inviter_confirm"] {
        let fr = hx(&v["frames"][f]);
        let t = fr[1];
        assert_eq!(fr[0], c::CONTACT_VERSION);
        assert_eq!(
            c::xchg_open(&vals.keys, t, &e.sid, &fr[2..]).unwrap(),
            c::confirm_body()
        );
    }
    // The failures that are plain functions of their input.
    for case in v["failures"].as_array().unwrap() {
        let id = s(&case["id"]);
        let i = &case["input"];
        let got = if id.starts_with("hello_") {
            match c::read_hello(
                &hx(&i["body"]),
                &arr(uuid::Uuid::parse_str(s(&i["own_space"]))
                    .unwrap()
                    .as_bytes()),
                &ctx_of(&i["ctx"]),
            ) {
                Ok(_) => "ok".to_string(),
                Err(e) => e.to_string(),
            }
        } else if case["receiver"] == "pairing_inviter" || case["receiver"] == "pairing_joiner" {
            c::pairing_first_frame(&hx(&i["frame"]))
                .map(|_| "ok".to_string())
                .unwrap_or_else(|e| e.to_string())
        } else if i.get("frame").is_some() {
            match c::contact_first_frame(&hx(&i["frame"])) {
                Ok(_) => "ok".to_string(),
                Err("pairing_unsupported") if i["first"] == false => "pairing_failed".to_string(),
                Err(e) => e.to_string(),
            }
        } else {
            // A box opened with keys derived from other inputs.
            let mut e2 = c::exchange_inputs();
            if let Some(r) = i.get("ranks_used") {
                e2.ranks = [r[0].as_u64().unwrap() as u16, r[1].as_u64().unwrap() as u16];
            }
            let keys = if id.starts_with("pairing_keys") {
                pairing_reference::Keys::from_isk(&c::pairing_isk(&e2))
            } else {
                c::exchange_values(&e2).keys
            };
            match c::xchg_open(&keys, 0x03, &e2.sid, &hx(&i["frame_box"])) {
                Some(_) => "ok".to_string(),
                None => "pairing_failed".to_string(),
            }
        };
        assert_eq!(got, s(&case["expect"]), "{id}");
    }
    // The sequence has exactly six frames and none of them can carry a space key: a body is a hello or a confirm.
    let names: Vec<&str> = v["frames"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(names.len(), 6, "{names:?}");
    assert!(names.iter().all(|n| !n.contains("provision")), "{names:?}");
}

#[test]
fn offer_cases_replay_from_the_file() {
    let v = load("offer.json");
    // The nominal offer carries exactly the files of the inputs.
    let env = hx(&v["values"]["envelope"]);
    assert!(env.len() <= c::OFFER_ENVELOPE_MAX);
    for case in v["failures"].as_array().unwrap() {
        let l = &case["link"];
        let link = c::LinkView {
            sender_space: arr(&hx(&l["sender_space"])),
            recipient_space: arr(&hx(&l["recipient_space"])),
            sender_anchor: arr(&hx(&l["sender_anchor"])),
            recipient_anchor: arr(&hx(&l["recipient_anchor"])),
            accepted_senders: l["accepted_senders"]
                .as_array()
                .unwrap()
                .iter()
                .map(|k| arr(&hx(k)))
                .collect(),
        };
        let sizes: Vec<u64> = case["relay_blob_sizes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_u64().unwrap())
            .collect();
        let ledger: Vec<[u8; 16]> = case["ledger"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| arr(&hx(x)))
            .collect();
        let who = device(s(&case["device"]));
        let got = match c::open_offer(
            &hx(&case["envelope"]),
            &sizes,
            &link,
            &who,
            case["now_ms"].as_u64().unwrap(),
            &ledger,
        ) {
            Ok(_) => "ok".to_string(),
            Err(e) => e.to_string(),
        };
        assert_eq!(got, s(&case["expect"]), "{}", s(&case["id"]));
    }
}

#[test]
fn hidden_offer_cases_replay_from_the_file() {
    let v = load("hidden-offer.json");
    let l = &v["link"];
    let link = c::LinkView {
        sender_space: arr(&hx(&l["sender_space"])),
        recipient_space: arr(&hx(&l["recipient_space"])),
        sender_anchor: arr(&hx(&l["sender_anchor"])),
        recipient_anchor: arr(&hx(&l["recipient_anchor"])),
        accepted_senders: l["accepted_senders"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| arr(&hx(k)))
            .collect(),
    };
    let who = device(s(&v["recipient_device"]["name"]));
    let at = v["now_ms"].as_u64().unwrap();
    let (accepted, cases) = (
        v["accepted"].as_array().unwrap(),
        v["cases"].as_array().unwrap(),
    );
    assert_eq!((accepted.len(), cases.len()), (6, 17));
    for case in accepted.iter().chain(cases) {
        let env = hx(&case["envelope"]);
        let sizes: Vec<u64> = case["relay_blob_sizes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_u64().unwrap())
            .collect();
        let new = c::open_offer_hidden(&env, &sizes, &link, &who, at, &[]);
        let old = c::open_offer(&env, &sizes, &link, &who, at, &[]);
        let id = s(&case["id"]);
        assert_eq!(
            new.as_ref().map_or_else(|e| *e, |_| "ok"),
            s(&case["expect"]),
            "{id}"
        );
        assert_eq!(
            old.as_ref().map_or_else(|e| *e, |_| "ok"),
            s(&case["expect_without_the_hidden_names"]),
            "{id}"
        );
        // What an older app still opens is what is not hidden.
        if old.is_ok() {
            assert!(new.map_or(true, |(_, shape)| !shape.hidden), "{id}");
        }
    }
}

#[test]
fn projection_never_carries_what_the_sender_controls() {
    let v = load("projection.json");
    let never: Vec<&str> = v["never_present"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k.as_str().unwrap())
        .collect();
    let local = &v["local"];
    for case in v["cases"].as_array().unwrap() {
        let item = &case["item"];
        for k in &never {
            assert!(item.get(k).is_none(), "{} has {k}", s(&case["id"]));
        }
        assert_eq!(
            item["id"], local["new_item_id"],
            "the recipient chooses the item id"
        );
        assert_ne!(item["id"], v["cases"][0]["item"]["provenance"]["offer_id"]);
        assert_eq!(item["source_device"], local["device_id"]);
        for a in item["attachments"].as_array().unwrap() {
            assert!(a.get("thumbnail").is_none());
            assert!(!["text/html", "image/svg+xml"].contains(&s(&a["mime"])));
        }
    }
}

#[test]
fn names_replay_from_the_file() {
    let v = load("names.json");
    for case in v["names"].as_array().unwrap() {
        let input = String::from_utf8(hx(&case["input_hex"])).unwrap();
        assert_eq!(
            c::sanitize_name(&input),
            s(&case["expect"]),
            "{}",
            s(&case["id"])
        );
    }
    for m in v["mime"].as_array().unwrap() {
        assert_eq!(c::mime_for(s(&m["name"])), s(&m["mime"]));
    }
}

#[test]
fn statements_fit_an_item_state() {
    let v = load("statements.json");
    for k in ["link_statement", "outgoing_offer", "offer_outcome"] {
        let len = hx(&v[k]["wire"]).len();
        assert_eq!(len as u64, v[k]["len"].as_u64().unwrap());
        // `format-v1.md` §8.8.2: at most 8 blocks of 256 bytes, padding strictly above the content.
        assert!(len <= 2047, "{k}: {len}");
    }
}
