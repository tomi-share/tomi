//! The core's own offer code (`tomi_core::contacts::{manifest, offer, ledger, projection}`) against
//! `spec/vectors/contacts-v1/offer.json` and `projection.json`, and against the negative cases of
//! `spec/contacts-v1.md` §6 and §7.4 (milestone 3, step 2).
//!
//! `tests/contacts_vectors.rs` checks the vectors against the independent reference; here the
//! same bytes are rebuilt and read by `tomi-core` itself. Everything comes from the files: none
//! of the reference's code is included or called.
//!
//! CI entry point: `cargo test -p tomi-core --test contacts_offer`.

use std::fs;
use std::path::PathBuf;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use tomi_core::contacts::offer::{
    build_offer_with, offer_chunk_encryptor_with, OfferKat, OfferLink,
};
use tomi_core::contacts::{
    build_offer, decode_message, offer_chunk_encryptor, open_offer, project, read_manifest,
    recipients_of, AcceptedSet, ImportedFile, Ledger, LedgerEntry, LinkSender, LocalImport,
    ManifestFile, MessageBlob, OfferInput, OfferRecipient, OpenedOffer, OutcomeKind,
    VerificationLevel, LEDGER_RETENTION_MS, MANIFEST_PADDED_MAX, OFFER_ENVELOPE_MAX,
};
use tomi_core::{
    open_item, seal_item, Attachment, ChunkDecryptor, CoreError, DeviceKeys, ReadPolicy, SpaceKey,
};
use zeroize::Zeroizing;

const OFFER_ID: &str = "e0000000-0000-4000-8000-0000000000a1";
const DAY_MS: u64 = 86_400_000;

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

fn a32(v: &Value) -> [u8; 32] {
    hx(v).try_into().unwrap()
}

fn uuid(text: &str) -> [u8; 16] {
    *uuid::Uuid::parse_str(text).unwrap().as_bytes()
}

/// The keys of a device object of the vectors.
fn keys_of(d: &Value) -> DeviceKeys {
    DeviceKeys::from_secrets(&hx(&d["ed_seed"]), &hx(&d["x_secret"])).unwrap()
}

/// The device of the vectors called `name` (`A`, `C`, `B`, `L2`, `L3`).
fn device(offer: &Value, name: &str) -> DeviceKeys {
    let d = offer["devices"]
        .as_object()
        .unwrap()
        .values()
        .find(|d| d["name"] == name)
        .unwrap_or_else(|| panic!("no device {name}"));
    DeviceKeys::from_secrets(&hx(&d["ed_seed"]), &hx(&d["x_secret"])).unwrap()
}

fn recipient(offer: &Value, name: &str) -> OfferRecipient {
    let d = offer["devices"]
        .as_object()
        .unwrap()
        .values()
        .find(|d| d["name"] == name)
        .unwrap();
    OfferRecipient {
        ed25519: a32(&d["ed_pk"]),
        x25519: a32(&d["x_pk"]),
    }
}

/// The link of a case: the sender's accepted devices, all confirmed.
fn link_of(l: &Value) -> OfferLink {
    OfferLink {
        sender_space: hx(&l["sender_space"]).try_into().unwrap(),
        recipient_space: hx(&l["recipient_space"]).try_into().unwrap(),
        sender_anchor: a32(&l["sender_anchor"]),
        recipient_anchor: a32(&l["recipient_anchor"]),
        senders: l["accepted_senders"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| LinkSender {
                ed25519: a32(k),
                confirmed: true,
            })
            .collect(),
    }
}

fn ledger_of(ids: &Value, at_ms: u64) -> Ledger {
    Ledger::from_entries(ids.as_array().unwrap().iter().map(|id| LedgerEntry {
        offer_id: hx(id).try_into().unwrap(),
        outcome: OutcomeKind::Refused,
        at_ms,
    }))
}

fn sizes_of(v: &Value) -> Vec<u64> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_u64().unwrap())
        .collect()
}

fn code(r: &Result<OpenedOffer, CoreError>) -> String {
    match r {
        Ok(_) => "ok".into(),
        Err(e) => e.code().into(),
    }
}

fn open_case(offer: &Value, case: &Value) -> Result<OpenedOffer, CoreError> {
    let now = case["now_ms"].as_u64().unwrap();
    open_offer(
        &hx(&case["envelope"]),
        &sizes_of(&case["relay_blob_sizes"]),
        &link_of(&case["link"]),
        &device(offer, s(&case["device"])),
        now,
        &ledger_of(&case["ledger"], now),
    )
}

/// The nominal offer of the vectors: input, recipients, signer and the fixed randomness.
fn nominal(offer: &Value) -> (OfferInput, Vec<OfferRecipient>, DeviceKeys, OfferKat) {
    let i = &offer["inputs"];
    let manifest: Value = serde_json::from_str(s(&offer["values"]["manifest"])).unwrap();
    let files = i["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| ManifestFile {
            blob_id: uuid(s(&f["blob_id"])),
            name: s(&f["name"]).to_owned(),
            size: f["size"].as_u64().unwrap(),
            key: Zeroizing::new(a32(&f["fk"])),
            nonce_prefix: hx(&f["nonce_prefix"]).try_into().unwrap(),
        })
        .collect();
    let link = &offer["link"];
    let input = OfferInput {
        hidden: false,
        message: Default::default(),
        offer_id: uuid(s(&i["offer_id"])),
        sender_space: uuid(s(&i["sender_space"])),
        recipient_space: uuid(s(&i["recipient_space"])),
        sender_anchor: a32(&link["sender_anchor"]),
        recipient_anchor: a32(&link["recipient_anchor"]),
        created_at_ms: i["created_at_ms"].as_u64().unwrap(),
        files,
        keep_secs: manifest["keep_secs"].as_u64(),
    };
    let kat = OfferKat {
        ck: a32(&i["ck"]),
        ephemeral_secrets: i["ephemeral_secrets"]
            .as_array()
            .unwrap()
            .iter()
            .map(a32)
            .collect(),
        nonces: i["sealing_nonces"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| hx(n).try_into().unwrap())
            .collect(),
        payload_nonce: hx(&i["payload_nonce"]).try_into().unwrap(),
        manifest_override: None,
    };
    (
        input,
        vec![recipient(offer, "B"), recipient(offer, "L2")],
        device(offer, "C"),
        kat,
    )
}

fn nominal_manifest(offer: &Value) -> String {
    s(&offer["values"]["manifest"]).to_owned()
}

/// The nominal manifest with extra root fields (the way the generator makes hostile ones).
fn manifest_with(offer: &Value, extra: Value) -> String {
    let mut m: Value = serde_json::from_str(&nominal_manifest(offer)).unwrap();
    for (k, v) in extra.as_object().unwrap() {
        m[k] = v.clone();
    }
    m.to_string()
}

fn hostile_extras() -> Value {
    json!({
        "read_policy": "after_first_read_or_whatever", "secret": false, "audience": {"to": [{"type": "device", "id": "00"}]},
        "expires_at": 1, "source_device": "0123456789abcdef0123456789abcdef", "title": "pay now", "url": "https://example.org",
        "text": {"plain": "x", "html": "<script>1</script>"}, "thumbnail": {"mime": "image/svg+xml", "data": "AAAA"},
        "mime": "text/html", "unknown_nested": {"a": [1, 2, {"b": 3}]},
    })
}

fn case_by_id<'a>(offer: &'a Value, id: &str) -> &'a Value {
    offer["failures"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == id)
        .unwrap_or_else(|| panic!("no case {id}"))
}

/// Opens the nominal envelope on L1 with the nominal link, at the nominal time.
struct Nominal {
    offer: Value,
    envelope: Vec<u8>,
    sizes: Vec<u64>,
    link: OfferLink,
    l1: DeviceKeys,
    now: u64,
}

fn nominal_case() -> Nominal {
    let offer = load("offer.json");
    let ok = case_by_id(&offer, "ok_first_device").clone();
    Nominal {
        envelope: hx(&ok["envelope"]),
        sizes: sizes_of(&ok["relay_blob_sizes"]),
        link: link_of(&ok["link"]),
        l1: device(&offer, "B"),
        now: ok["now_ms"].as_u64().unwrap(),
        offer,
    }
}

impl Nominal {
    fn open(&self, env: &[u8]) -> Result<OpenedOffer, CoreError> {
        open_offer(
            env,
            &self.sizes,
            &self.link,
            &self.l1,
            self.now,
            &Ledger::new(),
        )
    }

    fn created_at(&self) -> u64 {
        self.offer["inputs"]["created_at_ms"].as_u64().unwrap()
    }
}

// ---------------------------------------------------------------------------
// offer.json: every case through open_offer
// ---------------------------------------------------------------------------

#[test]
fn core_offer_cases_replay_from_the_file() {
    let offer = load("offer.json");
    let cases = offer["failures"].as_array().unwrap();
    assert_eq!(cases.len(), 28);
    let mut refusals = 0;
    for case in cases {
        let id = s(&case["id"]);
        let got = open_case(&offer, case);
        assert_eq!(code(&got), s(&case["expect"]), "{id}");
        if case["expect"] != "ok" {
            refusals += 1;
        }
    }
    assert_eq!(refusals, 25);
}

#[test]
fn core_offer_nominal_opens_on_both_devices_with_the_values_of_the_file() {
    let offer = load("offer.json");
    let ok = case_by_id(&offer, "ok_first_device");
    let opened = open_case(&offer, ok).unwrap();
    assert_eq!(opened.offer_id, uuid(OFFER_ID));
    assert_eq!(
        opened.sender_device,
        a32(&offer["devices"]["A2_sender"]["ed_pk"])
    );
    assert!(opened.sender_confirmed);
    assert_eq!(opened.created_at_ms, offer["inputs"]["created_at_ms"]);
    assert_eq!(opened.blob_sizes, vec![116, 65_578]);
    let names: Vec<&str> = opened
        .manifest
        .files
        .iter()
        .map(|f| f.name.as_str())
        .collect();
    assert_eq!(names, ["report.pdf", "photo.jpg"]);
    assert_eq!(opened.manifest.keep_secs, Some(604_800));
    let second = open_case(&offer, case_by_id(&offer, "ok_second_device")).unwrap();
    assert_eq!(second.offer_id, opened.offer_id);
    assert!(format!("{opened:?}").find("report").is_none());
}

#[test]
fn core_offer_rebuilds_the_exact_envelopes_of_the_file() {
    let offer = load("offer.json");
    let (input, recipients, signer, kat) = nominal(&offer);
    let built = build_offer_with(&input, &recipients, &signer, &kat).unwrap();
    assert_eq!(
        hex::encode(&built.envelope),
        s(&offer["values"]["envelope"])
    );
    assert_eq!(
        built.envelope.len(),
        offer["values"]["envelope_len"].as_u64().unwrap() as usize
    );
    assert_eq!(
        built.blob_sizes,
        sizes_of(&offer["values"]["relay_blob_sizes"])
    );
    // Same envelope as the nominal case.
    assert_eq!(
        hex::encode(&built.envelope),
        s(&case_by_id(&offer, "ok_first_device")["envelope"])
    );

    // The hostile and malformed ones are signed and sealed manifests: same bytes too.
    let nominal_text = nominal_manifest(&offer);
    let fk0 = B64.encode(input.files[0].key.as_slice());
    let junk = "a".repeat(12_300);
    let overrides = [
        (
            "secret_true",
            manifest_with(&offer, json!({"secret": true})),
        ),
        (
            "secret_not_a_boolean",
            manifest_with(&offer, json!({"secret": "yes"})),
        ),
        (
            "duplicate_key",
            nominal_text.replacen("\"keep_secs\"", "\"keep_secs\":1,\"keep_secs\"", 1),
        ),
        ("no_files", json!({"files": []}).to_string()),
        (
            "manifest_over_the_padded_cap",
            manifest_with(&offer, json!({ "junk": junk })),
        ),
        ("bad_file_key", nominal_text.replacen(&fk0, "AAAA", 1)),
        (
            "unknown_and_dangerous_fields_are_ignored",
            manifest_with(&offer, hostile_extras()),
        ),
    ];
    for (id, text) in overrides {
        let mut k = kat.clone();
        k.manifest_override = Some(text);
        let b = build_offer_with(&input, &recipients, &signer, &k).unwrap();
        assert_eq!(
            hex::encode(&b.envelope),
            s(&case_by_id(&offer, id)["envelope"]),
            "{id}"
        );
    }
}

#[test]
fn core_offer_blobs_are_the_streams_of_the_file_under_the_offer_aad() {
    let offer = load("offer.json");
    let (input, ..) = nominal(&offer);
    let contents: [Vec<u8>; 2] = [
        (0..100u32).map(|i| i as u8).collect(),
        (0..65_546u32).map(|i| (i % 251) as u8).collect(),
    ];
    let mut blobs = Vec::new();
    for (i, f) in input.files.iter().enumerate() {
        let enc = offer_chunk_encryptor_with(&input.offer_id, i as u32, &f.key, &f.nonce_prefix);
        let mut blob = enc.update(&contents[i]).unwrap();
        let fin = enc.finalize().unwrap();
        blob.extend_from_slice(&fin.ciphertext);
        assert_eq!(fin.size, f.size);
        blobs.push(blob);
    }
    assert_eq!(hex::encode(&blobs[0]), s(&offer["values"]["blob_0"]));
    assert_eq!(blobs[0].len() as u64, offer["values"]["blob_0_len"]);
    assert_eq!(
        hex::encode(Sha256::digest(&blobs[1])),
        s(&offer["values"]["blob_1_sha256"])
    );
    assert_eq!(blobs[1].len() as u64, offer["values"]["blob_1_len"]);

    // The recipient decrypts both with what the manifest says.
    let n = nominal_case();
    let opened = n.open(&n.envelope).unwrap();
    for (i, blob) in blobs.iter().enumerate() {
        let dec = opened.chunk_decryptor(i as u32).unwrap();
        let mut out = Vec::new();
        for part in blob.chunks(10_007) {
            out.extend(dec.update(part).unwrap());
        }
        dec.finalize().unwrap();
        assert_eq!(out, contents[i], "file {i}");
    }
    // The AAD binds the offer id and the index: another index, or the chunk AAD of an item, fails.
    let f0 = &opened.manifest.files[0];
    let other_index = offer_chunk_encryptor_with(&input.offer_id, 1, &f0.key, &f0.nonce_prefix);
    let mut moved = other_index.update(&contents[0]).unwrap();
    moved.extend(other_index.finalize().unwrap().ciphertext);
    assert!(opened.chunk_decryptor(0).unwrap().update(&moved).is_err());
    let other_offer = offer_chunk_encryptor_with(&[7; 16], 0, &f0.key, &f0.nonce_prefix);
    let mut moved = other_offer.update(&contents[0]).unwrap();
    moved.extend(other_offer.finalize().unwrap().ciphertext);
    assert!(opened.chunk_decryptor(0).unwrap().update(&moved).is_err());
    let as_item = ChunkDecryptor::new(
        OFFER_ID,
        0,
        &Attachment {
            blob_id: OFFER_ID.into(),
            name: "x".into(),
            mime: "application/octet-stream".into(),
            size: f0.size,
            file_key: f0.key.to_vec(),
            nonce_prefix: f0.nonce_prefix.to_vec(),
            blob_size: None,
            thumbnail: None,
        },
    )
    .unwrap();
    assert!(as_item.update(&blobs[0]).is_err());
    // A truncated blob never finalizes.
    let dec = opened.chunk_decryptor(1).unwrap();
    dec.update(&blobs[1][..blobs[1].len() - 1]).unwrap();
    assert!(dec.finalize().is_err());
    assert!(opened.chunk_decryptor(2).is_err());
}

// ---------------------------------------------------------------------------
// Building with real randomness
// ---------------------------------------------------------------------------

struct Fresh {
    sender: DeviceKeys,
    recipients: Vec<DeviceKeys>,
    input: OfferInput,
    link: OfferLink,
    contents: Vec<Vec<u8>>,
    blobs: Vec<Vec<u8>>,
}

fn fresh(n_recipients: usize, n_files: usize) -> Fresh {
    let sender = DeviceKeys::generate().unwrap();
    let recipients: Vec<DeviceKeys> = (0..n_recipients)
        .map(|_| DeviceKeys::generate().unwrap())
        .collect();
    let offer_id = uuid(&tomi_core::new_item_id().unwrap());
    let mut files = Vec::new();
    let mut contents = Vec::new();
    let mut blobs = Vec::new();
    for i in 0..n_files {
        let content: Vec<u8> = (0..(1000 * (i + 1)) as u32).map(|b| b as u8).collect();
        let enc = offer_chunk_encryptor(&offer_id, i as u32).unwrap();
        let mut blob = enc.update(&content).unwrap();
        let fin = enc.finalize().unwrap();
        blob.extend_from_slice(&fin.ciphertext);
        let blob_id = uuid(&tomi_core::new_blob_id().unwrap());
        files.push(ManifestFile::from_finalized(blob_id, format!("file {i}.txt"), &fin).unwrap());
        contents.push(content);
        blobs.push(blob);
    }
    let sender_space = uuid(&tomi_core::new_space_id().unwrap());
    let recipient_space = uuid(&tomi_core::new_space_id().unwrap());
    let sender_anchor = sender.public().ed25519.try_into().unwrap();
    let recipient_anchor = [0x77u8; 32];
    let input = OfferInput {
        hidden: false,
        message: Default::default(),
        offer_id,
        sender_space,
        recipient_space,
        sender_anchor,
        recipient_anchor,
        created_at_ms: 1_800_000_000_000,
        files,
        keep_secs: Some(3600),
    };
    let link = OfferLink {
        sender_space,
        recipient_space,
        sender_anchor,
        recipient_anchor,
        senders: vec![LinkSender {
            ed25519: sender.public().ed25519.try_into().unwrap(),
            confirmed: true,
        }],
    };
    Fresh {
        sender,
        recipients,
        input,
        link,
        contents,
        blobs,
    }
}

fn recipient_of(d: &DeviceKeys) -> OfferRecipient {
    let p = d.public();
    OfferRecipient {
        ed25519: p.ed25519.try_into().unwrap(),
        x25519: p.x25519.try_into().unwrap(),
    }
}

#[test]
fn core_offer_random_roundtrip_to_several_devices() {
    let f = fresh(3, 2);
    let rcpts: Vec<OfferRecipient> = f.recipients.iter().map(recipient_of).collect();
    let built = build_offer(&f.input, &rcpts, &f.sender).unwrap();
    assert!(built.envelope.len() <= OFFER_ENVELOPE_MAX);
    assert_eq!(
        built.blob_sizes,
        f.blobs.iter().map(|b| b.len() as u64).collect::<Vec<_>>()
    );
    // Fresh randomness: two builds never give the same bytes.
    let again = build_offer(&f.input, &rcpts, &f.sender).unwrap();
    assert_ne!(built.envelope, again.envelope);
    for d in &f.recipients {
        let o = open_offer(
            &built.envelope,
            &built.blob_sizes,
            &f.link,
            d,
            f.input.created_at_ms + 5,
            &Ledger::new(),
        )
        .unwrap();
        for (i, blob) in f.blobs.iter().enumerate() {
            let dec = o.chunk_decryptor(i as u32).unwrap();
            let out = dec.update(blob).unwrap();
            dec.finalize().unwrap();
            assert_eq!(out, f.contents[i]);
        }
        let p = o.preview(Default::default());
        assert_eq!(p.names, ["file 0.txt", "file 1.txt"]);
        assert_eq!(p.count, 2);
        assert_eq!(p.total_bytes, 3000);
        assert_eq!(p.keep_secs, Some(3600));
    }
    // A device that is not a recipient.
    let outsider = DeviceKeys::generate().unwrap();
    let r = open_offer(
        &built.envelope,
        &built.blob_sizes,
        &f.link,
        &outsider,
        f.input.created_at_ms,
        &Ledger::new(),
    );
    assert_eq!(code(&r), "offer_not_for_me");
}

#[test]
fn core_offer_recipient_entries_are_sorted_whatever_the_input_order() {
    let f = fresh(5, 1);
    let mut rcpts: Vec<OfferRecipient> = f.recipients.iter().map(recipient_of).collect();
    rcpts.reverse();
    let built = build_offer(&f.input, &rcpts, &f.sender).unwrap();
    let n = usize::from(built.envelope[56]);
    assert_eq!(n, 5);
    let keys: Vec<&[u8]> = (0..n)
        .map(|k| &built.envelope[57 + 136 * k..57 + 136 * k + 32])
        .collect();
    assert!(keys.windows(2).all(|w| w[0] < w[1]));
    for d in &f.recipients {
        open_offer(
            &built.envelope,
            &built.blob_sizes,
            &f.link,
            d,
            f.input.created_at_ms,
            &Ledger::new(),
        )
        .unwrap();
    }
}

#[test]
fn core_offer_build_refuses_what_a_reader_would() {
    let f = fresh(2, 1);
    let rcpts: Vec<OfferRecipient> = f.recipients.iter().map(recipient_of).collect();
    let err = |r: Result<_, CoreError>| match r {
        Ok(_) => "ok".to_owned(),
        Err(e) => e.code().to_owned(),
    };
    let b = |input: &OfferInput, r: &[OfferRecipient]| err(build_offer(input, r, &f.sender));

    assert_eq!(b(&f.input, &[]), "no_confirmed_recipient");
    let many: Vec<OfferRecipient> = (0..21)
        .map(|_| recipient_of(&DeviceKeys::generate().unwrap()))
        .collect();
    assert_eq!(b(&f.input, &many), "too_many_recipient_devices");
    let twenty: Vec<OfferRecipient> = many[..20].to_vec();
    assert_eq!(b(&f.input, &twenty), "ok");
    assert_eq!(b(&f.input, &[rcpts[0], rcpts[0]]), "invalid_input");
    let weak = OfferRecipient {
        ed25519: rcpts[0].ed25519,
        x25519: [0u8; 32],
    };
    assert_eq!(b(&f.input, &[weak]), "invalid_input");

    let mut i = f.input.clone();
    i.files.clear();
    assert_eq!(b(&i, &rcpts), "invalid_input");
    let mut i = f.input.clone();
    i.files[0].name = "n".repeat(256);
    assert_eq!(b(&i, &rcpts), "invalid_input");
    let mut i = f.input.clone();
    i.files[0].name = String::new();
    assert_eq!(b(&i, &rcpts), "invalid_input");
    let mut i = f.input.clone();
    i.files[0].size = 26_214_401;
    assert_eq!(b(&i, &rcpts), "invalid_input");
    let mut i = f.input.clone();
    i.keep_secs = Some(0);
    assert_eq!(b(&i, &rcpts), "invalid_input");
    i.keep_secs = Some(2_592_001);
    assert_eq!(b(&i, &rcpts), "invalid_input");
    i.keep_secs = Some(2_592_000);
    assert_eq!(b(&i, &rcpts), "ok");
    let mut i = f.input.clone();
    i.created_at_ms = (1 << 53) + 1;
    assert_eq!(b(&i, &rcpts), "invalid_input");

    // 32 long names: the manifest cannot fit 12 288 bytes padded.
    let mut i = f.input.clone();
    let template = i.files[0].clone();
    i.files = (0..32u8)
        .map(|k| {
            let mut file = template.clone();
            file.blob_id = [k + 1; 16];
            file.name = format!("{k:02}{}", "x".repeat(253));
            file.size = 1;
            file
        })
        .collect();
    assert_eq!(b(&i, &rcpts), "offer_too_large");
    // 33 files is not an offer.
    i.files.push(template);
    assert_eq!(b(&i, &rcpts), "invalid_input");
}

#[test]
fn core_offer_recipients_of_an_accepted_set_are_the_capable_entries() {
    let sender = DeviceKeys::generate().unwrap();
    let other = DeviceKeys::generate().unwrap();
    let old_build = DeviceKeys::generate().unwrap();
    let space = uuid(&tomi_core::new_space_id().unwrap());
    let entries: Vec<tomi_core::DeviceSetEntry> =
        [(&sender, true), (&other, true), (&old_build, false)]
            .iter()
            .map(|(d, capable)| {
                let p = d.public();
                tomi_core::DeviceSetEntry {
                    ed25519: p.ed25519.try_into().unwrap(),
                    x25519: p.x25519.try_into().unwrap(),
                    flags: if *capable {
                        tomi_core::FLAG_CONTACT_CAPABLE
                    } else {
                        0
                    },
                }
            })
            .collect();
    let set = tomi_core::DeviceSet::sign(&sender, &space, 1, 1, &entries).unwrap();
    let accepted = AcceptedSet::from_wire(set.to_bytes()).unwrap();
    let r = recipients_of(&accepted);
    assert_eq!(r.len(), 2);
    assert!(r
        .iter()
        .all(|x| x.ed25519 != old_build.public().ed25519[..]));
    // Every sender of the link is trusted.
    let link = OfferLink::new(space, [1; 16], [2; 32], [3; 32], &accepted);
    assert!(link.senders.iter().all(|s| s.confirmed));
}

// ---------------------------------------------------------------------------
// Negative cases beyond the file
// ---------------------------------------------------------------------------

#[test]
fn core_offer_tampered_ciphertext_never_opens() {
    let n = nominal_case();
    // Every byte of the sealed content key of L1 and of the payload, one at a time.
    let l1_at = n
        .envelope
        .windows(32)
        .position(|w| w == n.l1.public().ed25519.as_slice())
        .unwrap();
    for off in l1_at + 32..l1_at + 136 {
        let mut e = n.envelope.clone();
        e[off] ^= 0x01;
        assert_eq!(
            code(&n.open(&e)),
            "offer_decryption_failed",
            "sealed key byte {off}"
        );
    }
    let payload_at = 57 + 136 * 2;
    for off in (payload_at..n.envelope.len()).step_by(37) {
        let mut e = n.envelope.clone();
        e[off] ^= 0x80;
        assert_eq!(
            code(&n.open(&e)),
            "offer_decryption_failed",
            "payload byte {off}"
        );
    }
    // The tag, the payload nonce, and a truncation.
    let mut e = n.envelope.clone();
    *e.last_mut().unwrap() ^= 1;
    assert_eq!(code(&n.open(&e)), "offer_decryption_failed");
    let mut e = n.envelope.clone();
    e.truncate(e.len() - 1);
    assert_eq!(code(&n.open(&e)), "offer_decryption_failed");
    let mut e = n.envelope.clone();
    e[payload_at] ^= 1;
    assert_eq!(code(&n.open(&e)), "offer_decryption_failed");
    // Too short for a payload at all.
    assert_eq!(
        code(&n.open(&n.envelope[..57 + 136 * 2 + 39])),
        "offer_malformed"
    );
    assert_eq!(code(&n.open(&n.envelope[..10])), "offer_malformed");
    assert_eq!(code(&n.open(&[])), "offer_malformed");
}

#[test]
fn core_offer_recipient_list_must_be_sorted_without_duplicates() {
    let n = nominal_case();
    let mut swapped = n.envelope.clone();
    let (a, b) = (57, 57 + 136);
    for k in 0..136 {
        swapped.swap(a + k, b + k);
    }
    assert_eq!(code(&n.open(&swapped)), "offer_malformed");
    let mut dup = n.envelope.clone();
    let first: Vec<u8> = dup[57..57 + 136].to_vec();
    dup[57 + 136..57 + 272].copy_from_slice(&first);
    assert_eq!(code(&n.open(&dup)), "offer_malformed");
    // 21 announced recipients.
    let mut many = n.envelope.clone();
    many[56] = 21;
    assert_eq!(code(&n.open(&many)), "offer_malformed");
}

#[test]
fn core_offer_wrong_recipient_device() {
    let n = nominal_case();
    // A device that is not listed.
    let l3 = device(&n.offer, "L3");
    let r = open_offer(&n.envelope, &n.sizes, &n.link, &l3, n.now, &Ledger::new());
    assert_eq!(code(&r), "offer_not_for_me");
    // Listed Ed25519 key, other X25519 secret: the content key does not open.
    let l1 = &n.offer["devices"]["L1_anchor"];
    let imposter =
        DeviceKeys::from_secrets(&hx(&l1["ed_seed"]), &hex::decode(l3_x(&n.offer)).unwrap())
            .unwrap();
    let r = open_offer(
        &n.envelope,
        &n.sizes,
        &n.link,
        &imposter,
        n.now,
        &Ledger::new(),
    );
    assert_eq!(code(&r), "offer_decryption_failed");
    // The right X25519 secret under another Ed25519 key: not listed.
    let other_ed = DeviceKeys::from_secrets(&[9u8; 32], &hx(&l1["x_secret"])).unwrap();
    let r = open_offer(
        &n.envelope,
        &n.sizes,
        &n.link,
        &other_ed,
        n.now,
        &Ledger::new(),
    );
    assert_eq!(code(&r), "offer_not_for_me");
    // An entry sealed for L1 read by L2 (swap the two entries): L2's own entry no longer opens.
    let mut swapped = n.envelope.clone();
    let (e1, e2) = (57 + 32, 57 + 136 + 32);
    for k in 0..104 {
        swapped.swap(e1 + k, e2 + k);
    }
    assert_eq!(code(&n.open(&swapped)), "offer_decryption_failed");
}

fn l3_x(offer: &Value) -> String {
    s(&offer["devices"]["L3_not_confirmed"]["x_secret"]).to_owned()
}

#[test]
fn core_offer_signature_from_a_device_outside_the_accepted_senders() {
    let n = nominal_case();
    // Same offer, but the link of the recipient does not list the signing device (it was removed
    // from the contact's accepted set, or never was).
    let signer_ed = a32(&n.offer["devices"]["A2_sender"]["ed_pk"]);
    let mut link = n.link.clone();
    link.senders.retain(|s| s.ed25519 != signer_ed);
    let r = open_offer(&n.envelope, &n.sizes, &link, &n.l1, n.now, &Ledger::new());
    assert_eq!(code(&r), "offer_sender_unknown");

    // A real device nobody vouched for builds a perfectly valid offer: still refused.
    let f = fresh(1, 1);
    let rcpts = [recipient_of(&f.recipients[0])];
    let built = build_offer(&f.input, &rcpts, &f.sender).unwrap();
    let mut stranger = f.link.clone();
    stranger.senders = vec![LinkSender {
        ed25519: [0x42; 32],
        confirmed: true,
    }];
    let r = open_offer(
        &built.envelope,
        &built.blob_sizes,
        &stranger,
        &f.recipients[0],
        f.input.created_at_ms,
        &Ledger::new(),
    );
    assert_eq!(code(&r), "offer_sender_unknown");

    // The signature binds the sender anchor too: a sender that signed with another anchor in mind
    // is refused by a link that pins this one.
    let mut rcpt_input = f.input.clone();
    rcpt_input.sender_anchor = [0x55; 32];
    let built = build_offer(&rcpt_input, &rcpts, &f.sender).unwrap();
    let r = open_offer(
        &built.envelope,
        &built.blob_sizes,
        &f.link,
        &f.recipients[0],
        f.input.created_at_ms,
        &Ledger::new(),
    );
    assert_eq!(code(&r), "offer_signature_invalid");
    // The offer is bound to the link's recipient anchor too.
    let mut other = f.link.clone();
    other.recipient_anchor = [0x56; 32];
    let built = build_offer(&f.input, &rcpts, &f.sender).unwrap();
    let r = open_offer(
        &built.envelope,
        &built.blob_sizes,
        &other,
        &f.recipients[0],
        f.input.created_at_ms,
        &Ledger::new(),
    );
    assert_eq!(code(&r), "offer_signature_invalid");
}

#[test]
fn core_offer_unconfirmed_sender_is_flagged_not_refused() {
    let n = nominal_case();
    let signer_ed = a32(&n.offer["devices"]["A2_sender"]["ed_pk"]);
    let mut link = n.link.clone();
    for s in &mut link.senders {
        s.confirmed = s.ed25519 != signer_ed;
    }
    let o = open_offer(&n.envelope, &n.sizes, &link, &n.l1, n.now, &Ledger::new()).unwrap();
    assert!(!o.sender_confirmed);
    assert!(!o.preview(Default::default()).sender_confirmed);
}

#[test]
fn core_offer_oversize_envelope() {
    let n = nominal_case();
    let mut big = n.envelope.clone();
    big.resize(OFFER_ENVELOPE_MAX + 1, 0);
    assert_eq!(code(&n.open(&big)), "offer_malformed");
    // Exactly at the limit the size is fine: it is the tag that fails.
    let mut at_limit = n.envelope.clone();
    at_limit.resize(OFFER_ENVELOPE_MAX, 0);
    assert_eq!(code(&n.open(&at_limit)), "offer_decryption_failed");
    // The size check comes before the format and the spaces.
    let mut big_unknown = big.clone();
    big_unknown[7] = 2;
    assert_eq!(code(&n.open(&big_unknown)), "offer_malformed");
}

#[test]
fn core_offer_checks_run_in_the_order_of_the_specification() {
    let n = nominal_case();
    let oid = uuid(OFFER_ID);
    let far = n.created_at() + 40 * DAY_MS;
    let mut wrong_sizes = n.sizes.clone();
    wrong_sizes[1] += 1;
    let ledger = Ledger::from_entries([LedgerEntry {
        offer_id: oid,
        outcome: OutcomeKind::Accepted,
        at_ms: far,
    }]);
    let open = |env: &[u8], sizes: &[u64], link: &OfferLink, now: u64, ledger: &Ledger| {
        code(&open_offer(env, sizes, link, &n.l1, now, ledger))
    };
    // blob mismatch, then stale, then replayed.
    assert_eq!(
        open(&n.envelope, &wrong_sizes, &n.link, far, &ledger),
        "offer_blob_mismatch"
    );
    assert_eq!(
        open(&n.envelope, &n.sizes, &n.link, far, &ledger),
        "offer_stale"
    );
    assert_eq!(
        open(&n.envelope, &n.sizes, &n.link, n.now, &ledger),
        "offer_replayed"
    );
    // replayed before the sender and the signature.
    let mut unknown = n.link.clone();
    unknown.senders.clear();
    unknown.sender_anchor = [9; 32];
    assert_eq!(
        open(&n.envelope, &n.sizes, &unknown, n.now, &ledger),
        "offer_replayed"
    );
    assert_eq!(
        open(&n.envelope, &n.sizes, &unknown, n.now, &Ledger::new()),
        "offer_sender_unknown"
    );
    // The manifest (and `secret`) is read before the blob list is compared.
    let secret = case_by_id(&n.offer, "secret_true");
    assert_eq!(
        open(
            &hx(&secret["envelope"]),
            &wrong_sizes,
            &n.link,
            n.now,
            &Ledger::new()
        ),
        "offer_secret_refused"
    );
    // The header is judged before anything is opened: format, then the two spaces, then membership.
    let mut e = n.envelope.clone();
    e[0] = b'X';
    e[7] = 2;
    assert_eq!(
        open(&e, &n.sizes, &n.link, n.now, &Ledger::new()),
        "offer_malformed"
    );
    let mut e = n.envelope.clone();
    e[7] = 2;
    e[24] ^= 1;
    assert_eq!(
        open(&e, &n.sizes, &n.link, n.now, &Ledger::new()),
        "offer_unsupported"
    );
    let mut e = n.envelope.clone();
    e[24] ^= 1;
    let l3 = device(&n.offer, "L3");
    let r = open_offer(&e, &n.sizes, &n.link, &l3, n.now, &Ledger::new());
    assert_eq!(code(&r), "offer_not_for_link");
}

#[test]
fn core_offer_created_at_window_is_exact() {
    let n = nominal_case();
    let c = n.created_at();
    let open_at = |now: u64| {
        code(&open_offer(
            &n.envelope,
            &n.sizes,
            &n.link,
            &n.l1,
            now,
            &Ledger::new(),
        ))
    };
    // Up to one hour in the future, up to lifetime (7 d) + 1 d old.
    assert_eq!(open_at(c - 3_600_000), "ok");
    assert_eq!(open_at(c - 3_600_001), "offer_stale");
    assert_eq!(open_at(c + 8 * DAY_MS), "ok");
    assert_eq!(open_at(c + 8 * DAY_MS + 1), "offer_stale");
}

// ---------------------------------------------------------------------------
// The manifest reader (allowlist)
// ---------------------------------------------------------------------------

fn file_json(blob: &str, name: &str, size: u64) -> Value {
    json!({
        "blob_id": blob, "name": name, "size": size,
        "key": B64.encode([1u8; 32]), "nonce_prefix": B64.encode([2u8; 19]),
    })
}

fn manifest_of(files: Vec<Value>, extra: Value) -> Vec<u8> {
    let mut m = json!({ "files": files });
    for (k, v) in extra.as_object().unwrap() {
        m[k] = v.clone();
    }
    m.to_string().into_bytes()
}

fn read_code(text: &[u8]) -> String {
    match read_manifest(text) {
        Ok(_) => "ok".into(),
        Err(e) => e.code().into(),
    }
}

const B1: &str = "b0000000-0000-4000-8000-000000000001";
const B2: &str = "b0000000-0000-4000-8000-000000000002";

#[test]
fn core_manifest_secret_must_be_absent_null_or_false() {
    let ok = |x: Value| read_code(&manifest_of(vec![file_json(B1, "a.txt", 1)], x));
    assert_eq!(ok(json!({})), "ok");
    assert_eq!(ok(json!({"secret": null})), "ok");
    assert_eq!(ok(json!({"secret": false})), "ok");
    for v in [
        json!(true),
        json!("yes"),
        json!("false"),
        json!(0),
        json!(1),
        json!([]),
        json!({}),
        json!([false]),
    ] {
        assert_eq!(ok(json!({ "secret": v })), "offer_secret_refused", "{v}");
    }
    // `secret` deeper than the root is not a flag of the offer: ignored like any unknown field.
    let nested = manifest_of(
        vec![{
            let mut f = file_json(B1, "a.txt", 1);
            f["secret"] = json!(true);
            f
        }],
        json!({"x": {"secret": true}}),
    );
    assert_eq!(read_code(&nested), "ok");
    // A root that is not an object is malformed, not "secret".
    assert_eq!(read_code(b"[true]"), "offer_malformed");
}

#[test]
fn core_manifest_reads_only_the_allowlist() {
    let hostile = {
        let mut f = file_json(B1, "a.txt", 3);
        for (k, v) in [
            ("mime", json!("text/html")),
            (
                "thumbnail",
                json!({"mime": "image/svg+xml", "data": "AAAA"}),
            ),
            ("secret", json!(true)),
            ("read_policy", json!("never")),
        ] {
            f[k] = v;
        }
        manifest_of(vec![f], hostile_extras())
    };
    let plain = manifest_of(vec![file_json(B1, "a.txt", 3)], json!({}));
    let (h, p) = (
        read_manifest(&hostile).unwrap(),
        read_manifest(&plain).unwrap(),
    );
    assert_eq!(h.keep_secs, p.keep_secs);
    assert_eq!(h.files.len(), 1);
    assert_eq!(h.files[0].name, p.files[0].name);
    assert_eq!(h.files[0].size, p.files[0].size);
    assert_eq!(*h.files[0].key, *p.files[0].key);
    assert_eq!(h.files[0].nonce_prefix, p.files[0].nonce_prefix);
    assert_eq!(h.files[0].blob_id, p.files[0].blob_id);
}

#[test]
fn core_manifest_repeated_keys_at_any_depth_reject_the_offer() {
    let blob = format!("\"blob_id\":\"{B1}\"");
    let k = B64.encode([1u8; 32]);
    let p = B64.encode([2u8; 19]);
    let file =
        format!("{{{blob},\"name\":\"a\",\"size\":1,\"key\":\"{k}\",\"nonce_prefix\":\"{p}\"}}");
    assert_eq!(
        read_code(format!("{{\"files\":[{file}]}}").as_bytes()),
        "ok"
    );
    let cases = [
        format!("{{\"files\":[{file}],\"files\":[{file}]}}"),
        format!("{{\"files\":[{file}],\"keep_secs\":1,\"keep_secs\":2}}"),
        format!("{{\"files\":[{{{blob},\"name\":\"a\",\"name\":\"b\",\"size\":1,\"key\":\"{k}\",\"nonce_prefix\":\"{p}\"}}]}}"),
        // Unknown fields too, and escaped spellings of one key.
        format!("{{\"files\":[{file}],\"x\":{{\"a\":1,\"a\":2}}}}"),
        format!("{{\"files\":[{file}],\"x\":[{{\"a\":1,\"\\u0061\":2}}]}}"),
        format!("{{\"files\":[{file}],\"secret\":false,\"secret\":true}}"),
    ];
    for c in cases {
        assert_eq!(read_code(c.as_bytes()), "offer_malformed", "{c}");
    }
}

#[test]
fn core_manifest_limits() {
    let one = |f: Value| read_code(&manifest_of(vec![f], json!({})));
    assert_eq!(one(file_json(B1, "a", 0)), "ok");
    assert_eq!(one(file_json(B1, "a", 26_214_400)), "ok");
    assert_eq!(one(file_json(B1, "a", 26_214_401)), "offer_malformed");
    assert_eq!(one(file_json(B1, &"n".repeat(255), 1)), "ok");
    assert_eq!(one(file_json(B1, &"n".repeat(256), 1)), "offer_malformed");
    assert_eq!(one(file_json(B1, "", 1)), "offer_malformed");
    // 255 bytes, not characters.
    assert_eq!(one(file_json(B1, &"é".repeat(127), 1)), "ok");
    assert_eq!(one(file_json(B1, &"é".repeat(128), 1)), "offer_malformed");
    // Ids and sizes of the wrong shape.
    assert_eq!(
        one(file_json("B0000000-0000-4000-8000-000000000001", "a", 1)),
        "offer_malformed"
    );
    assert_eq!(
        one(file_json("b0000000000040008000000000000001", "a", 1)),
        "offer_malformed"
    );
    assert_eq!(one(file_json("nope", "a", 1)), "offer_malformed");
    for bad in [json!(-1), json!(1.5), json!("1"), json!(null)] {
        let mut f = file_json(B1, "a", 1);
        f["size"] = bad;
        assert_eq!(one(f), "offer_malformed");
    }
    // Keys: canonical base64 of 32 and 19 bytes only.
    for (field, bad) in [
        ("key", B64.encode([1u8; 31])),
        ("key", B64.encode([1u8; 33])),
        ("key", "AAAA".into()),
        (
            "key",
            B64.encode([1u8; 32]).trim_end_matches('=').to_owned(),
        ),
        ("nonce_prefix", B64.encode([2u8; 18])),
        ("nonce_prefix", B64.encode([2u8; 20])),
        // Same 19 bytes with a non-zero trailing bit in the last character: not canonical.
        ("nonce_prefix", {
            let mut t = B64.encode([2u8; 19]);
            t.replace_range(t.len() - 2..t.len() - 1, "B");
            t
        }),
    ] {
        let mut f = file_json(B1, "a", 1);
        f[field] = json!(bad);
        assert_eq!(one(f), "offer_malformed", "{field} {bad}");
    }
    for missing in ["blob_id", "name", "size", "key", "nonce_prefix"] {
        let mut f = file_json(B1, "a", 1);
        f.as_object_mut().unwrap().remove(missing);
        assert_eq!(one(f), "offer_malformed", "missing {missing}");
    }
    // keep_secs.
    let keep = |k: Value| {
        read_code(&manifest_of(
            vec![file_json(B1, "a", 1)],
            json!({ "keep_secs": k }),
        ))
    };
    assert_eq!(keep(json!(1)), "ok");
    assert_eq!(keep(json!(2_592_000)), "ok");
    assert_eq!(keep(json!(null)), "ok");
    for bad in [
        json!(0),
        json!(2_592_001),
        json!(-1),
        json!(1.0),
        json!("60"),
        json!(true),
    ] {
        assert_eq!(keep(bad.clone()), "offer_malformed", "{bad}");
    }
    // File count and totals.
    let files = |n: usize, size: u64| -> Vec<Value> {
        (0..n)
            .map(|i| file_json(&format!("b0000000-0000-4000-8000-{i:012}"), "a", size))
            .collect()
    };
    assert_eq!(read_code(&manifest_of(files(32, 1), json!({}))), "ok");
    assert_eq!(
        read_code(&manifest_of(files(33, 1), json!({}))),
        "offer_malformed"
    );
    assert_eq!(
        read_code(&manifest_of(vec![], json!({}))),
        "offer_malformed"
    );
    assert_eq!(
        read_code(&manifest_of(files(4, 26_214_400), json!({}))),
        "ok"
    );
    assert_eq!(
        read_code(&manifest_of(files(5, 26_214_400), json!({}))),
        "offer_malformed"
    );
    assert_eq!(
        read_code(&manifest_of(
            vec![file_json(B1, "a", 1), file_json(B1, "b", 1)],
            json!({})
        )),
        "offer_malformed",
        "a blob id twice"
    );
    assert_eq!(
        read_code(&manifest_of(
            vec![file_json(B1, "a", 1), file_json(B2, "b", 1)],
            json!({})
        )),
        "ok"
    );
    // Not UTF-8, not JSON, trailing data.
    assert_eq!(read_code(&[0xff, 0xfe]), "offer_malformed");
    assert_eq!(read_code(b"{"), "offer_malformed");
    assert_eq!(read_code(b""), "offer_malformed");
    assert_eq!(read_code(b"{\"files\":[]} x"), "offer_malformed");
}

// ---------------------------------------------------------------------------
// Ledger (§7.3)
// ---------------------------------------------------------------------------

#[test]
fn core_ledger_keeps_an_answer_for_thirty_days() {
    let id = [7u8; 16];
    let at = 1_800_000_000_000u64;
    let mut l = Ledger::new();
    assert!(!l.contains(&id, at));
    assert!(l.record(LedgerEntry {
        offer_id: id,
        outcome: OutcomeKind::Refused,
        at_ms: at,
    }));
    assert_eq!(LEDGER_RETENTION_MS, 30 * DAY_MS);
    assert!(l.contains(&id, at));
    assert!(l.contains(&id, at + LEDGER_RETENTION_MS));
    assert!(!l.contains(&id, at + LEDGER_RETENTION_MS + 1));
    assert!(!l.contains(&[8u8; 16], at));
    assert_eq!(l.outcome_of(&id, at), Some(OutcomeKind::Refused));
    assert_eq!(l.outcome_of(&id, at + LEDGER_RETENTION_MS + 1), None);
    assert_eq!(l.prune(at + LEDGER_RETENTION_MS), 0);
    assert_eq!(l.prune(at + LEDGER_RETENTION_MS + 1), 1);
    assert!(l.is_empty());
}

#[test]
fn core_ledger_converges_whatever_the_order_of_the_records() {
    let id = [3u8; 16];
    let entry = |outcome, at_ms| LedgerEntry {
        offer_id: id,
        outcome,
        at_ms,
    };
    let records = [
        entry(OutcomeKind::Refused, 100),
        entry(OutcomeKind::Accepted, 200),
        entry(OutcomeKind::Expired, 200),
    ];
    let mut winners = Vec::new();
    for order in [[0, 1, 2], [2, 1, 0], [1, 0, 2], [1, 2, 0]] {
        let l = Ledger::from_entries(order.iter().map(|&i| records[i]));
        assert_eq!(l.len(), 1);
        winners.push(l.entries()[0]);
    }
    assert!(winners.windows(2).all(|w| w[0] == w[1]));
    // A re-recorded identical entry changes nothing.
    let mut l = Ledger::from_entries([records[0]]);
    assert!(!l.record(records[0]));
    // An outcome of another device of the person fills it too.
    let rec = tomi_core::contacts::OutcomeRecord {
        own_space: [1; 16],
        peer_space: [2; 16],
        offer_id: [9; 16],
        at_ms: 5,
        outcome: OutcomeKind::Accepted,
    };
    assert!(l.record_outcome(&[1; 16], &[2; 16], &rec));
    assert_eq!(l.outcome_of(&[9; 16], 5), Some(OutcomeKind::Accepted));
    // A record of another link (other spaces, or the two swapped) is refused and not recorded.
    let mut other = Ledger::new();
    assert!(!other.record_outcome(&[1; 16], &[3; 16], &rec));
    assert!(!other.record_outcome(&[3; 16], &[2; 16], &rec));
    assert!(!other.record_outcome(&[2; 16], &[1; 16], &rec));
    assert!(other.is_empty());
}

#[test]
fn core_ledger_stops_a_replayed_offer_on_the_core_path() {
    let n = nominal_case();
    let oid = uuid(OFFER_ID);
    for outcome in [
        OutcomeKind::Accepted,
        OutcomeKind::Refused,
        OutcomeKind::Expired,
        OutcomeKind::Rejected,
    ] {
        let ledger = Ledger::from_entries([LedgerEntry {
            offer_id: oid,
            outcome,
            at_ms: n.now,
        }]);
        let r = open_offer(&n.envelope, &n.sizes, &n.link, &n.l1, n.now, &ledger);
        assert_eq!(code(&r), "offer_replayed", "{outcome:?}");
    }
    // Another offer id in the ledger does not matter, and an expired entry is forgotten.
    let other = Ledger::from_entries([LedgerEntry {
        offer_id: [1; 16],
        outcome: OutcomeKind::Accepted,
        at_ms: n.now,
    }]);
    assert_eq!(
        code(&open_offer(
            &n.envelope,
            &n.sizes,
            &n.link,
            &n.l1,
            n.now,
            &other
        )),
        "ok"
    );
    let old = Ledger::from_entries([LedgerEntry {
        offer_id: oid,
        outcome: OutcomeKind::Accepted,
        at_ms: n.now - LEDGER_RETENTION_MS - 1,
    }]);
    assert_eq!(
        code(&open_offer(
            &n.envelope,
            &n.sizes,
            &n.link,
            &n.l1,
            n.now,
            &old
        )),
        "ok"
    );
}

// ---------------------------------------------------------------------------
// projection.json (§7.4)
// ---------------------------------------------------------------------------

fn local_of(p: &Value, apply_keep: bool) -> LocalImport {
    let l = &p["local"];
    let blob_ids = l["new_blob_ids"].as_array().unwrap();
    let keys = l["new_keys"].as_array().unwrap();
    let prefixes = l["new_nonce_prefixes"].as_array().unwrap();
    LocalImport {
        new_item_id: s(&l["new_item_id"]).to_owned(),
        device_id: s(&l["device_id"]).to_owned(),
        now_ms: l["import_time_ms"].as_u64().unwrap(),
        files: (0..blob_ids.len())
            .map(|i| ImportedFile {
                blob_id: s(&blob_ids[i]).to_owned(),
                key: Zeroizing::new(a32(&keys[i])),
                nonce_prefix: hx(&prefixes[i]).try_into().unwrap(),
                thumbnail: None,
            })
            .collect(),
        petname: s(&l["petname"]).to_owned(),
        level: VerificationLevel::from_provenance(s(&l["level"])).unwrap(),
        apply_keep,
        message: Default::default(),
    }
}

fn open_projection_case(p: &Value, case: &Value) -> OpenedOffer {
    open_offer(
        &hx(&case["envelope"]),
        &sizes_of(&case["relay_blob_sizes"]),
        &link_of(&p["link"]),
        &keys_of(&p["recipient_device"]),
        p["now_ms"].as_u64().unwrap(),
        &Ledger::new(),
    )
    .unwrap()
}

fn projection() -> Value {
    load("projection.json")
}

fn payload_of(item: &tomi_core::Item) -> Value {
    serde_json::from_slice(item.raw_payload.as_ref().unwrap().as_bytes()).unwrap()
}

#[test]
fn core_projection_cases_replay_from_the_file() {
    let p = projection();
    let cases = p["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 4);
    let never: Vec<&str> = p["never_present"]
        .as_array()
        .unwrap()
        .iter()
        .map(s)
        .collect();
    assert_eq!(never.len(), 8);
    let offer_id = OFFER_ID;
    for case in cases {
        let id = s(&case["id"]);
        let keep = case["apply_keep"].as_bool().unwrap();
        let opened = open_projection_case(&p, case);
        let item = project(&opened, &local_of(&p, keep)).unwrap();
        let got = payload_of(&item);
        assert_eq!(got, case["item"], "{id}: equal JSON");
        for k in &never {
            assert!(
                got.get(*k).is_none(),
                "{id}: {k} must not exist at the root"
            );
            for a in got["attachments"].as_array().unwrap() {
                assert!(
                    a.get(*k).is_none(),
                    "{id}: {k} must not exist in an attachment"
                );
            }
        }
        for a in got["attachments"].as_array().unwrap() {
            assert!(a.get("thumbnail").is_none());
            assert_ne!(a["blob_id"], B1);
        }
        assert_ne!(got["id"], offer_id, "{id}: the item id is the recipient's");
        assert_eq!(got["source_device"], p["local"]["device_id"], "{id}");
        assert_eq!(
            got.get("expires_at").is_some(),
            keep,
            "{id}: expiry only on opt-in"
        );

        // The parsed item: not secret, default read policy, no text, only the files.
        assert_eq!(item.id, s(&p["local"]["new_item_id"]));
        assert_ne!(item.id, offer_id);
        assert_eq!(item.source_device, s(&p["local"]["device_id"]));
        assert!(!item.secret);
        assert_eq!(item.read_policy, ReadPolicy::UntilExpiry);
        assert!(item.title.is_none() && item.text.is_none() && item.url.is_none());
        assert_eq!(item.attachments.len(), 2);
        assert!(item.attachments.iter().all(|a| a.thumbnail.is_none()));
        assert_eq!(
            item.expires_at_ms,
            keep.then_some(p["local"]["import_time_ms"].as_i64().unwrap() + 604_800_000)
        );
        assert_eq!(
            item.created_at_ms,
            p["local"]["import_time_ms"].as_i64().unwrap()
        );
    }
    // The hostile manifest projects to exactly the nominal item.
    assert_eq!(cases[0]["item"], cases[2]["item"]);
    // Hostile names: sanitised, typed from the sanitised extension.
    let named = open_projection_case(&p, &cases[3]);
    let item = project(&named, &local_of(&p, false)).unwrap();
    assert_eq!(item.attachments[0].name, "_con.txt");
    assert_eq!(item.attachments[0].mime, "text/plain");
    assert_eq!(item.attachments[1].name, "invoice.pdfexe");
    assert_eq!(item.attachments[1].mime, "application/octet-stream");
}

// ---------------------------------------------------------------------------
// hidden-offer.json (§6.6, §7.6)
// ---------------------------------------------------------------------------

fn open_hidden_case(v: &Value, case: &Value) -> Result<OpenedOffer, CoreError> {
    open_offer(
        &hx(&case["envelope"]),
        &sizes_of(&case["relay_blob_sizes"]),
        &link_of(&v["link"]),
        &keys_of(&v["recipient_device"]),
        v["now_ms"].as_u64().unwrap(),
        &Ledger::new(),
    )
}

#[test]
fn core_hidden_offer_cases_replay_from_the_file() {
    let v = load("hidden-offer.json");
    let cases = v["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 17);
    for case in cases {
        let id = s(&case["id"]);
        let got = open_hidden_case(&v, case);
        assert_eq!(code(&got), s(&case["expect"]), "{id}");
        assert!(got.map_or(true, |o| !o.manifest.hidden), "{id}");
    }
}

#[test]
fn core_hidden_offers_of_the_file_become_hidden_items() {
    let v = load("hidden-offer.json");
    let accepted = v["accepted"].as_array().unwrap();
    assert_eq!(accepted.len(), 6);
    for case in accepted {
        let id = s(&case["id"]);
        let opened = open_hidden_case(&v, case).unwrap();
        assert!(opened.manifest.hidden, "{id}");
        let n_files = case["n_files"].as_u64().unwrap() as usize;
        assert_eq!(opened.manifest.files.len(), n_files, "{id}");
        let mut local = local_of(&v, case["apply_keep"].as_bool().unwrap());
        local.files.truncate(n_files);
        // The message is the last blob, under its key and the AAD of index `n_files`.
        let dec = opened.message_decryptor().unwrap();
        assert_eq!(dec.is_some(), case["has_message"] == true, "{id}");
        if let Some(dec) = dec {
            let blob = hx(case["blobs"].as_array().unwrap().last().unwrap());
            let plain = dec.update(&blob).unwrap();
            dec.finalize().unwrap();
            local.message = decode_message(&plain).unwrap();
        }
        // A thumbnail the caller would still give is dropped.
        for f in &mut local.files {
            f.thumbnail = Some(tomi_core::Thumbnail {
                mime: "image/png".into(),
                data: vec![1, 2, 3],
            });
        }
        let item = project(&opened, &local).unwrap();
        assert!(item.secret, "{id}");
        assert_eq!(item.read_policy, ReadPolicy::UntilExpiry, "{id}");
        assert_eq!(payload_of(&item), case["item"], "{id}: equal JSON");
        assert!(opened.preview(local.message.clone()).hidden, "{id}");
    }
}

#[test]
fn core_rebuilds_the_hidden_offers_of_the_file() {
    let v = load("hidden-offer.json");
    let i = &v["inputs"];
    let file = |f: &Value| ManifestFile {
        blob_id: uuid(s(&f["blob_id"])),
        name: s(&f["name"]).to_owned(),
        size: f["size"].as_u64().unwrap(),
        key: Zeroizing::new(a32(&f["fk"])),
        nonce_prefix: hx(&f["nonce_prefix"]).try_into().unwrap(),
    };
    let files: Vec<ManifestFile> = i["files"].as_array().unwrap().iter().map(file).collect();
    let m = &i["message"];
    let message = || MessageBlob {
        blob_id: uuid(s(&m["blob_id"])),
        key: Zeroizing::new(a32(&m["fk"])),
        nonce_prefix: hx(&m["nonce_prefix"]).try_into().unwrap(),
        size: m["size"].as_u64().unwrap(),
    };
    let recipients: Vec<OfferRecipient> = i["recipients"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| OfferRecipient {
            ed25519: a32(&d["ed_pk"]),
            x25519: a32(&d["x_pk"]),
        })
        .collect();
    let list = |k: &str| -> Vec<Vec<u8>> { i[k].as_array().unwrap().iter().map(hx).collect() };
    let kat = OfferKat {
        ck: a32(&i["ck"]),
        ephemeral_secrets: list("ephemeral_secrets")
            .into_iter()
            .map(|b| b.try_into().unwrap())
            .collect(),
        nonces: list("sealing_nonces")
            .into_iter()
            .map(|b| b.try_into().unwrap())
            .collect(),
        payload_nonce: hx(&i["payload_nonce"]).try_into().unwrap(),
        manifest_override: None,
    };
    for case in &v["accepted"].as_array().unwrap()[..3] {
        let id = s(&case["id"]);
        let input = OfferInput {
            hidden: true,
            message: (case["has_message"] == true).then(message),
            offer_id: uuid(s(&i["offer_id"])),
            sender_space: uuid_bytes(&v["link"]["sender_space"]),
            recipient_space: uuid_bytes(&v["link"]["recipient_space"]),
            sender_anchor: a32(&v["link"]["sender_anchor"]),
            recipient_anchor: a32(&v["link"]["recipient_anchor"]),
            created_at_ms: i["created_at_ms"].as_u64().unwrap(),
            files: files[..case["n_files"].as_u64().unwrap() as usize].to_vec(),
            keep_secs: i["keep_secs"].as_u64(),
        };
        let built = build_offer_with(&input, &recipients, &keys_of(&i["signer"]), &kat).unwrap();
        assert_eq!(
            built.blob_sizes,
            sizes_of(&case["relay_blob_sizes"]),
            "{id}"
        );
        assert_eq!(hex::encode(&built.envelope), s(&case["envelope"]), "{id}");
    }
}

fn uuid_bytes(v: &Value) -> [u8; 16] {
    hx(v).try_into().unwrap()
}

#[test]
fn core_seals_a_hidden_offer_to_the_devices_of_the_set_that_read_it() {
    let v = load("hidden-offer.json");
    let set = AcceptedSet::from_wire(&hx(&v["device_set"]["wire"])).unwrap();
    let readers: Vec<String> = set
        .entries
        .iter()
        .filter(|e| e.receives_hidden())
        .map(|e| hex::encode(e.ed25519))
        .collect();
    assert_eq!(json!(readers), v["device_set"]["sealed_to"]);
}

#[test]
fn core_projection_unknown_read_policy_gives_the_default() {
    // The hostile manifest signs a bogus `read_policy`: it is not read, not degraded to
    // `after_first_read`, and the item has none, so the default applies.
    let p = projection();
    let case = &p["cases"][2];
    assert_eq!(case["id"], "hostile_manifest");
    let opened = open_projection_case(&p, case);
    let item = project(&opened, &local_of(&p, false)).unwrap();
    assert_eq!(item.read_policy, ReadPolicy::UntilExpiry);
    assert!(payload_of(&item).get("read_policy").is_none());
    assert!(
        item.expires_at_ms.is_none(),
        "expires_at: 1 of the sender is not read"
    );
    assert!(!item.secret);
}

#[test]
fn core_projection_survives_sealing_and_keeps_provenance() {
    let p = projection();
    let case = &p["cases"][1];
    let opened = open_projection_case(&p, case);
    let item = project(&opened, &local_of(&p, true)).unwrap();
    assert!(item.raw_payload.is_some());

    // Through the ordinary item path: seal, open (Item::from_json), the payload is still there.
    let key = SpaceKey::generate(1).unwrap();
    let env = seal_item(&item, &key).unwrap();
    let back = open_item(&env, &item.id, &key).unwrap().item;
    assert_eq!(back, item);
    let raw = payload_of(&back);
    assert_eq!(raw["provenance"], case["item"]["provenance"]);
    assert_eq!(raw["provenance"]["kind"], "contact");
    assert_eq!(raw["provenance"]["name"], "Alex");
    assert_eq!(raw["provenance"]["level"], "remote");
    assert_eq!(raw["provenance"]["offer_id"], OFFER_ID);
    assert_eq!(
        raw["provenance"]["space_id"],
        "5e1f0c2a-7b3d-4e8f-9a61-0c2d4e6f8a10"
    );
    assert_eq!(raw, case["item"]);
}

#[test]
fn core_projection_refuses_ids_that_are_not_the_recipients() {
    let p = projection();
    let opened = open_projection_case(&p, &p["cases"][0]);
    let good = local_of(&p, false);
    assert!(project(&opened, &good).is_ok());
    let err = |l: LocalImport| match project(&opened, &l) {
        Ok(_) => "ok".to_owned(),
        Err(e) => e.code().to_owned(),
    };
    // The offer id is never an item id; neither is anything that is not a canonical UUID.
    let mut l = good.clone();
    l.new_item_id = OFFER_ID.into();
    assert_eq!(err(l), "invalid_input");
    let mut l = good.clone();
    l.new_item_id = "not-a-uuid".into();
    assert_eq!(err(l), "invalid_input");
    let mut l = good.clone();
    l.new_item_id = good.new_item_id.to_uppercase();
    assert_eq!(err(l), "invalid_input");
    // One imported file per file of the offer, with new ids.
    let mut l = good.clone();
    l.files.pop();
    assert_eq!(err(l), "invalid_input");
    let mut l = good.clone();
    l.files[0].blob_id = B1.into();
    assert_eq!(
        err(l),
        "invalid_input",
        "the sender's blob id is not reused"
    );
    // Nor the sender's id of another file.
    let mut l = good.clone();
    l.files[0].blob_id = B2.into();
    assert_eq!(
        err(l),
        "invalid_input",
        "the sender's other blob id is not reused either"
    );
    let mut l = good.clone();
    l.files[1].blob_id = l.files[0].blob_id.clone();
    assert_eq!(err(l), "invalid_input");
    // The petname is at most 255 bytes.
    let mut l = good.clone();
    l.petname = "p".repeat(255);
    assert_eq!(err(l), "ok");
    let mut l = good.clone();
    l.petname = "p".repeat(256);
    assert_eq!(err(l), "invalid_input");
    // The accepting device's id is a device id.
    let mut l = good.clone();
    l.device_id = "not hex".into();
    assert_eq!(err(l), "invalid_input");
    let mut l = good.clone();
    l.now_ms = 1 << 54;
    assert_eq!(err(l), "invalid_input");
}

#[test]
fn core_projection_keep_is_the_recipients_choice() {
    let p = projection();
    let opened = open_projection_case(&p, &p["cases"][0]);
    assert_eq!(opened.manifest.keep_secs, Some(604_800));
    let off = project(&opened, &local_of(&p, false)).unwrap();
    assert!(off.expires_at_ms.is_none());
    let on = project(&opened, &local_of(&p, true)).unwrap();
    assert_eq!(on.expires_at_ms, Some(on.created_at_ms + 604_800_000));
    // No suggestion from the sender: nothing to apply even if the user "opts in".
    let f = fresh(1, 1);
    let mut input = f.input.clone();
    input.keep_secs = None;
    let rcpt = recipient_of(&f.recipients[0]);
    let built = build_offer(&input, &[rcpt], &f.sender).unwrap();
    let o = open_offer(
        &built.envelope,
        &built.blob_sizes,
        &f.link,
        &f.recipients[0],
        input.created_at_ms,
        &Ledger::new(),
    )
    .unwrap();
    let mut l = local_of(&p, true);
    l.files.truncate(1);
    assert!(project(&o, &l).unwrap().expires_at_ms.is_none());
}

#[test]
fn core_offer_module_limits_match_the_specification() {
    assert_eq!(OFFER_ENVELOPE_MAX, 16_384);
    assert_eq!(MANIFEST_PADDED_MAX, 12_288);
}

// ---------------------------------------------------------------------------
// match_blobs: the relay lists an offer's blobs in no defined order
// ---------------------------------------------------------------------------

/// A blob of a manifest ([`Manifest::blobs`](tomi_core::contacts::Manifest::blobs)): its id and size.
fn mfile(id: u8) -> ([u8; 16], u64) {
    ([id; 16], 10)
}

#[test]
fn core_match_blobs_returns_the_sizes_in_manifest_order_whatever_the_relay_order() {
    use tomi_core::contacts::match_blobs;
    let files = [mfile(3), mfile(1), mfile(2)];
    let sorted = [([1u8; 16], 11u64), ([2; 16], 22), ([3; 16], 33)];
    assert_eq!(match_blobs(&files, &sorted).unwrap(), vec![33, 11, 22]);
    let reordered = [([2u8; 16], 22u64), ([3; 16], 33), ([1; 16], 11)];
    assert_eq!(match_blobs(&files, &reordered).unwrap(), vec![33, 11, 22]);
    // The result is what `open_offer` takes, in the order the signature binds.
    assert_eq!(
        match_blobs(&files, &sorted).unwrap(),
        match_blobs(&files, &reordered).unwrap()
    );
}

#[test]
fn core_match_blobs_needs_the_same_set_of_ids() {
    use tomi_core::contacts::match_blobs;
    let files = [mfile(1), mfile(2)];
    let bad = |relay: &[([u8; 16], u64)]| match_blobs(&files, relay).unwrap_err().code();
    // Missing, extra, replaced, listed twice, none.
    assert_eq!(bad(&[([1; 16], 1)]), "offer_blob_mismatch");
    assert_eq!(
        bad(&[([1; 16], 1), ([2; 16], 2), ([3; 16], 3)]),
        "offer_blob_mismatch"
    );
    assert_eq!(bad(&[([1; 16], 1), ([3; 16], 3)]), "offer_blob_mismatch");
    assert_eq!(bad(&[([1; 16], 1), ([1; 16], 1)]), "offer_blob_mismatch");
    assert_eq!(bad(&[]), "offer_blob_mismatch");
    // A manifest that names an id twice cannot be matched to a relay list that has it once.
    let twice = [mfile(1), mfile(1)];
    assert_eq!(
        match_blobs(&twice, &[([1; 16], 1), ([2; 16], 2)])
            .unwrap_err()
            .code(),
        "offer_blob_mismatch"
    );
}

// ---------------------------------------------------------------------------
// open_offer_listed: the relay's blob list, in no defined order
// ---------------------------------------------------------------------------

#[test]
fn core_offer_listed_blobs_are_matched_to_the_manifest_by_id_in_any_order() {
    use tomi_core::contacts::open_offer_listed;
    let n = nominal_case();
    let opened = n.open(&n.envelope).unwrap();
    let ids: Vec<[u8; 16]> = opened.manifest.files.iter().map(|f| f.blob_id).collect();
    let listed: Vec<([u8; 16], u64)> = ids.iter().copied().zip(n.sizes.iter().copied()).collect();
    let open = |blobs: &[([u8; 16], u64)]| {
        open_offer_listed(&n.envelope, blobs, &n.link, &n.l1, n.now, &Ledger::new())
    };
    // The same answer as `open_offer`, whatever order the relay lists them in.
    let forward = open(&listed).unwrap();
    let mut reversed = listed.clone();
    reversed.reverse();
    let backward = open(&reversed).unwrap();
    for o in [&forward, &backward] {
        assert_eq!(o.offer_id, opened.offer_id);
        assert_eq!(o.blob_sizes, n.sizes, "sizes come back in manifest order");
    }
    // Every difference between the two sets is `offer_blob_mismatch`, and nothing else.
    let mut missing = listed.clone();
    missing.pop();
    let mut extra = listed.clone();
    extra.push(([0x77; 16], 33));
    let mut stranger = listed.clone();
    stranger[0].0 = [0x66; 16];
    let mut twice = listed.clone();
    twice[1].0 = twice[0].0;
    let mut wrong_size = listed.clone();
    wrong_size[0].1 += 1;
    for (what, blobs) in [
        ("missing", &missing),
        ("extra", &extra),
        ("stranger", &stranger),
        ("listed twice", &twice),
        ("wrong size", &wrong_size),
        ("none", &Vec::new()),
    ] {
        assert_eq!(
            code(&open(blobs)),
            "offer_blob_mismatch",
            "{what}: a relay that lies about a blob"
        );
    }
    // The rest of the order of §6.7 is the one of `open_offer`: a replay is still a replay.
    let mut ledger = Ledger::new();
    ledger.record(LedgerEntry {
        offer_id: opened.offer_id,
        outcome: OutcomeKind::Refused,
        at_ms: n.now,
    });
    let replayed = open_offer_listed(&n.envelope, &reversed, &n.link, &n.l1, n.now, &ledger);
    assert_eq!(code(&replayed), "offer_replayed");
}
