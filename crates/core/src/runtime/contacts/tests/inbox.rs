//! Receiving offers (`spec/contacts-v1.md` §6.7, §7; `api-v1.md` §4.15.4) on a [`ContactHub`]: Alex
//! sends, Léa receives, reads her inbox, accepts or refuses. The helpers of `super` (`world`,
//! `link_up`, `Person`) and of `offers` (`file`, `draft`, `restart`...) apply.
//!
//! Hostile senders are Alex's own keys with an envelope built by hand ([`deposit`]): the manifest
//! is raw text, so a field the format does not know, a `secret`, a corrupt blob or a blob order the
//! relay does not keep can all be sent.

use std::collections::BTreeSet;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;

use super::offers::{bytes, draft, file, hub_of, link_with_fresh_state, restart, staged_files};
use super::*;
use crate::contacts::offer::{build_offer_with, OfferKat};
use crate::contacts::LinkTrust;
use crate::contacts::{
    offer_chunk_encryptor, sanitize_name, ManifestFile, MessageBlob, OfferInput, OfferRecipient,
    OutcomeKind, OFFER_ENVELOPE_MAX,
};
use crate::crypto::{format_uuid, new_uuid, parse_uuid, random_array};
use crate::runtime::contact_transport::{InboxOffer, InboxOfferState};
use crate::runtime::contacts::{AcceptStep, InboxReport, OfferDraft, RequestStatus, RequestView};
use crate::runtime::engine::Clock;
use crate::runtime::store::{RequestState, SendStatus, CLAIMED_ELSEWHERE};

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

const DAY: i64 = 86_400_000;

fn alex_space(a: &Person) -> [u8; 16] {
    parse_uuid(&a.space_id, "alex").unwrap()
}

/// Alex sends `files` (name, content) to Léa and returns the offer id.
fn send(a: &Person, b: &Person, files: &[(&str, &[u8])], keep_secs: Option<u64>) -> String {
    let dir = tempfile::tempdir().unwrap();
    let files = files
        .iter()
        .map(|(name, content)| file(dir.path(), name, content))
        .collect();
    a.e(0)
        .send_offer(
            &b.space_id,
            OfferDraft {
                message: Default::default(),
                files,
                keep_secs,
                secret: false,
            },
        )
        .unwrap()
}

pub(super) fn read(b: &Person, dev: usize) -> InboxReport {
    b.e(dev).sync_inbox().unwrap()
}

pub(super) fn view(b: &Person, dev: usize, offer: &str) -> RequestView {
    b.e(dev).request(offer).unwrap()
}

fn ledger_of(b: &Person, dev: usize, a: &Person) -> Vec<(String, OutcomeKind)> {
    b.e(dev)
        .store
        .read(|db| db.contact_ledger_entries(&alex_space(a)))
        .unwrap()
        .into_iter()
        .map(|e| (format_uuid(&e.offer_id), e.outcome))
        .collect()
}

/// The payload of an item as this device sealed it, as JSON.
pub(super) fn payload_of(e: &Arc<Engine>, item_id: &str) -> serde_json::Value {
    let a = e.active().unwrap();
    let row = e.store.read(|db| db.item(item_id)).unwrap().unwrap();
    let item = a
        .lsk
        .open_item(row.sealed.as_ref().unwrap(), item_id)
        .unwrap();
    serde_json::from_slice(item.raw_payload.as_ref().unwrap().as_bytes()).unwrap()
}

/// Files of `files/` that no item of the store owns: what a crash or a failure must never leave.
pub(super) fn orphans(e: &Arc<Engine>) -> Vec<String> {
    let items: BTreeSet<String> = e
        .store
        .read(|db| db.items())
        .unwrap()
        .into_iter()
        .map(|r| r.item_id)
        .collect();
    let mut left = Vec::new();
    for entry in std::fs::read_dir(e.store.file_path("files"))
        .unwrap()
        .flatten()
    {
        if !entry.file_type().unwrap().is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let owner = name.rsplit_once('_').map_or(name.as_str(), |(i, _)| i);
        if !items.contains(owner) {
            left.push(name);
        }
    }
    left
}

pub(super) fn plain_of(e: &Arc<Engine>, item: &str, idx: u32) -> Vec<u8> {
    std::fs::read(e.attachment_path(item, idx).unwrap().unwrap()).unwrap()
}

/// Whether `needle` is in the database or its write-ahead log.
pub(super) fn on_disk(b: &Person, dev: usize, needle: &[u8]) -> bool {
    ["tomi.db", "tomi.db-wal"].iter().any(|f| {
        std::fs::read(b.nodes[dev]._dir.path().join(f))
            .is_ok_and(|bytes| bytes.windows(needle.len()).any(|w| w == needle))
    })
}

/// An offer built by hand from Alex's key, sealed to Léa's first device, deposited at the relay.
/// `extra` is raw JSON appended to the manifest (starting with a comma); `corrupt` flips a byte in the
/// middle of the first blob; `signer` is who signs (Alex's first device by default). `message` is the
/// raw JSON of a message, padded and encrypted into the blob after the files (§6.6);
/// `corrupt_message` flips a byte of that blob.
struct Craft<'a> {
    files: &'a [(&'a str, &'a [u8])],
    extra: &'a str,
    corrupt: bool,
    signer: Option<DeviceKeys>,
    sender_anchor: Option<[u8; 32]>,
    message: Option<&'a str>,
    corrupt_message: bool,
}

impl<'a> Craft<'a> {
    fn new(files: &'a [(&'a str, &'a [u8])]) -> Self {
        Self {
            files,
            extra: "",
            corrupt: false,
            signer: None,
            sender_anchor: None,
            message: None,
            corrupt_message: false,
        }
    }
}

/// Encrypts `plain` as blob `idx` of an offer and uploads it in parts. Returns the ciphertext's
/// finalisation (key, nonce prefix, size).
fn upload_crafted(
    a: &Person,
    b: &Person,
    offer_id: &[u8; 16],
    idx: usize,
    blob_s: &str,
    plain: &[u8],
    corrupt: bool,
) -> crate::stream::FinalizedAttachment {
    let e = a.e(0);
    let enc = offer_chunk_encryptor(offer_id, u32::try_from(idx).unwrap()).unwrap();
    let mut ct = enc.update(plain).unwrap();
    let fin = enc.finalize().unwrap();
    ct.extend_from_slice(&fin.ciphertext);
    if corrupt {
        let at = ct.len() / 2;
        ct[at] ^= 1;
    }
    e.transport
        .contact_create_blob(&b.space_id, blob_s, ct.len() as u64)
        .unwrap();
    let mut offset = 0;
    while offset < ct.len() {
        let end = (offset + 1_000_000).min(ct.len());
        e.transport
            .contact_put_blob_part(&b.space_id, blob_s, offset as u64, &ct[offset..end])
            .unwrap();
        offset = end;
    }
    fin
}

fn deposit(a: &Person, b: &Person, c: Craft<'_>) -> String {
    let e = a.e(0);
    let lea = parse_uuid(&b.space_id, "lea").unwrap();
    let link = e
        .store
        .read(|db| db.contact_link(&e.active().unwrap().lsk, &lea))
        .unwrap()
        .unwrap();
    let offer_id: [u8; 16] = random_array().unwrap();
    let mut manifest_files = Vec::new();
    let mut json_files = Vec::new();
    let mut blob_ids = Vec::new();
    for (i, (name, plain)) in c.files.iter().enumerate() {
        // Random ids, in the manifest's order: the relay lists them sorted, which is not that order.
        let blob_s = new_uuid().unwrap();
        let blob_id = parse_uuid(&blob_s, "blob").unwrap();
        let fin = upload_crafted(a, b, &offer_id, i, &blob_s, plain, c.corrupt && i == 0);
        let mf = ManifestFile::from_finalized(blob_id, *name, &fin).unwrap();
        json_files.push(format!(
            r#"{{"blob_id":"{blob_s}","name":{},"size":{},"key":"{}","nonce_prefix":"{}"}}"#,
            serde_json::to_string(name).unwrap(),
            plain.len(),
            B64.encode(*mf.key),
            B64.encode(mf.nonce_prefix)
        ));
        manifest_files.push(mf);
        blob_ids.push(blob_s);
    }
    let mut message = None;
    let mut message_json = String::new();
    if let Some(m) = c.message {
        let blob_s = new_uuid().unwrap();
        let padded = crate::envelope::pad_payload(m.as_bytes());
        let fin = upload_crafted(
            a,
            b,
            &offer_id,
            c.files.len(),
            &blob_s,
            &padded,
            c.corrupt_message,
        );
        let mb = MessageBlob::from_finalized(parse_uuid(&blob_s, "blob").unwrap(), &fin).unwrap();
        message_json = format!(
            r#","message":{{"blob_id":"{blob_s}","key":"{}","nonce_prefix":"{}","size":{}}}"#,
            B64.encode(*mb.key),
            B64.encode(mb.nonce_prefix),
            mb.size
        );
        message = Some(mb);
        blob_ids.push(blob_s);
    }
    let manifest = format!(
        r#"{{"files":[{}]{}{}}}"#,
        json_files.join(","),
        message_json,
        c.extra
    );
    let message_blob_id = message.as_ref().map(|m| format_uuid(&m.blob_id));
    let signer = c.signer.unwrap_or_else(|| a.nodes[0].keys());
    let built = build_offer_with(
        &OfferInput {
            hidden: false,
            message,
            offer_id,
            sender_space: alex_space(a),
            recipient_space: lea,
            sender_anchor: c.sender_anchor.unwrap_or(link.own_anchor),
            recipient_anchor: link.peer_anchor,
            created_at_ms: u64::try_from(a.clock.now_ms()).unwrap(),
            files: manifest_files,
            keep_secs: None,
        },
        &[OfferRecipient {
            ed25519: b.nodes[0].ed(),
            x25519: b.nodes[0].keys().x_public(),
        }],
        &signer,
        &OfferKat {
            ck: random_array().unwrap(),
            ephemeral_secrets: vec![random_array().unwrap()],
            nonces: vec![random_array().unwrap()],
            payload_nonce: random_array().unwrap(),
            manifest_override: Some(manifest),
        },
    )
    .unwrap();
    let id = format_uuid(&offer_id);
    e.transport
        .contact_post_offer(
            &b.space_id,
            &PostOffer {
                offer_id: id.clone(),
                envelope: built.envelope,
                blob_ids,
                message_blob_id,
            },
        )
        .unwrap();
    id
}

// ---------------------------------------------------------------------------------------------
// Reading the inbox
// ---------------------------------------------------------------------------------------------

#[test]
fn an_offer_becomes_a_request_from_its_envelope_alone_and_no_blob_is_read() {
    let (_clock, a, b) = link_with_fresh_state();
    let report = bytes(70_000, 1);
    let id = send(
        &a,
        &b,
        &[("report.pdf", &report), ("note.txt", b"hello")],
        Some(3600),
    );
    let before = b.relay.count("contact_download");
    let r = read(&b, 0);
    assert_eq!(
        (r.new_requests, r.rejected, r.replayed, r.offline),
        (1, 0, 0, false)
    );
    // Nothing but the envelope: no blob was read, nothing was claimed.
    assert_eq!(b.relay.count("contact_download"), before);
    assert_eq!(b.relay.count("contact_claim"), 0);
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("pending"));

    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Pending);
    let who = v.contact.clone().expect("a verified sender");
    assert_eq!(who.peer_space_id, a.space_id);
    assert_eq!(who.petname, b.e(0).contact(&a.space_id).unwrap().petname);
    assert_eq!(who.level, Some(VerificationLevel::InPerson));
    assert!(!who.from_new_device && !v.handled_elsewhere && v.reason.is_none());
    let p = v.preview.clone().expect("the sealed names open on demand");
    assert_eq!(p.names, vec!["report.pdf", "note.txt"]);
    assert_eq!(p.sizes, vec![70_000, 5]);
    assert_eq!(
        (p.count, p.total_bytes, p.keep_secs),
        (2, 70_005, Some(3600))
    );
    // Names are content: never in a log.
    for dbg in [format!("{v:?}"), format!("{v:#?}"), format!("{p:?}")] {
        assert!(
            !dbg.contains("report.pdf") && !dbg.contains("note.txt"),
            "{dbg}"
        );
    }
    // The list shows it too, and reading again changes nothing.
    assert_eq!(b.e(0).list_requests().unwrap(), vec![v]);
    let again = read(&b, 0);
    assert_eq!((again.new_requests, again.rejected), (0, 0));
    assert_eq!(b.e(0).list_requests().unwrap().len(), 1);
    assert_eq!(b.relay.count("contact_download"), before);
}

#[test]
fn a_sync_reads_the_inbox_last_and_counts_the_new_requests() {
    let (_clock, a, b) = link_with_fresh_state();
    send(&a, &b, &[("a.txt", b"a")], None);
    send(&a, &b, &[("b.txt", b"b")], None);
    let r = b.e(0).sync().unwrap();
    assert_eq!(r.new_requests, 2);
    assert_eq!(b.e(0).sync().unwrap().new_requests, 0);
    // The relay cannot be reached: nothing breaks, nothing changes, and the next read tries again.
    send(&a, &b, &[("c.txt", b"c")], None);
    b.relay.set_offline(true);
    let r = b.e(0).sync().unwrap();
    assert!(r.offline);
    assert_eq!(r.new_requests, 0);
    let r = b.e(0).sync_inbox().unwrap();
    assert!(r.offline);
    assert!(b.e(0).inbox_may_have_changed(), "still to read");
    b.relay.set_offline(false);
    assert_eq!(b.e(0).sync().unwrap().new_requests, 1);
    assert_eq!(b.e(0).list_requests().unwrap().len(), 3);
}

#[test]
fn an_inbox_doorbell_makes_the_run_loop_read_the_inbox() {
    let (_clock, a, b) = link_with_fresh_state();
    b.e(0).sync().unwrap();
    let id = send(&a, &b, &[("ring.txt", b"x")], None);
    let stop = std::sync::atomic::AtomicBool::new(false);
    struct One(Option<crate::runtime::transport::WakeEvent>);
    impl crate::runtime::transport::WakeSource for One {
        fn next(
            &mut self,
        ) -> std::result::Result<Option<crate::runtime::transport::Wake>, WakeClosed> {
            Ok(None)
        }
        fn next_event(
            &mut self,
        ) -> std::result::Result<Option<crate::runtime::transport::WakeEvent>, WakeClosed> {
            self.0
                .take()
                .map(Some)
                .ok_or(WakeClosed { code: Some(1000) })
        }
    }
    b.e(0).run_wake_source(
        &mut One(Some(crate::runtime::transport::WakeEvent::Inbox { seq: 1 })),
        &stop,
    );
    assert!(b.e(0).request(&id).is_ok(), "the request is there");
}

#[test]
fn an_envelope_over_16_kib_is_refused_unread_and_not_attributed() {
    let (_clock, a, b) = link_with_fresh_state();
    let e = b.e(0);
    let peer = alex_space(&a);
    let offer = format_uuid(&[7u8; 16]);
    let big = |len: usize, size: u64| InboxOffer {
        offer_id: offer.clone(),
        sender_space_id: a.space_id.clone(),
        envelope: vec![0x42; len],
        envelope_size: size,
        blobs: Vec::new(),
        state: InboxOfferState::Pending,
        claimed_by_me: false,
        created_at_ms: T0,
        expires_at_ms: T0 + 7 * DAY,
    };
    let mut report = InboxReport::default();
    let mut refreshed = BTreeSet::new();
    let a_active = e.active().unwrap();
    e.receive_offer(
        &a_active,
        &big(OFFER_ENVELOPE_MAX + 1, (OFFER_ENVELOPE_MAX + 1) as u64),
        T0,
        &mut refreshed,
        &mut report,
    )
    .unwrap();
    assert_eq!(report.rejected, 1);
    let v = view(&b, 0, &offer);
    assert_eq!(v.status, RequestStatus::Rejected);
    assert_eq!(v.reason.as_deref(), Some("offer_malformed"));
    assert!(v.contact.is_none(), "the relay's word, not the contact's");
    assert!(ledger_of(&b, 0, &a).is_empty());
    // The size the relay declares counts too, whatever it sent.
    let again = {
        let mut o = big(10, (OFFER_ENVELOPE_MAX + 5) as u64);
        o.offer_id = format_uuid(&[8u8; 16]);
        o
    };
    e.receive_offer(&a_active, &again, T0, &mut refreshed, &mut report)
        .unwrap();
    assert_eq!(report.rejected, 2);
    let _ = peer;
}

// ---------------------------------------------------------------------------------------------
// Accepting
// ---------------------------------------------------------------------------------------------

#[test]
fn accepting_makes_an_ordinary_item_with_provenance_and_exactly_the_bytes_of_the_files() {
    let (_clock, a, b) = link_with_fresh_state();
    let big = bytes(2_600_000, 3);
    let small = b"Zebra plaintext marker 0123456789".to_vec();
    let id = send(
        &a,
        &b,
        &[
            ("report.pdf", &big),
            ("notes.txt", &small),
            ("empty.md", b""),
        ],
        Some(3600),
    );
    read(&b, 0);
    let e = b.e(0);
    let item = e.accept_offer(&id, false).unwrap();
    assert_ne!(item, id, "the item id is the recipient's own");
    parse_uuid(&item, "item").unwrap();

    // The request is answered, in the ledger, with its item; the relay has the receipt.
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Accepted);
    assert_eq!(v.item_id.as_deref(), Some(item.as_str()));
    assert!(v.preview.is_none(), "the sealed names are dropped");
    assert_eq!(
        ledger_of(&b, 0, &a),
        vec![(id.clone(), OutcomeKind::Accepted)]
    );
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("accepted"));
    assert_eq!(
        hub_of(&b).blob_count(&b.space_id),
        0,
        "the blobs are purged"
    );

    // An ordinary item of Léa's space, posted through the outbox.
    let row = e.store.read(|db| db.item(&item)).unwrap().unwrap();
    assert_eq!(row.send_status, Some(SendStatus::Sent));
    let json = payload_of(e, &item);
    assert_eq!(json["id"], item.as_str());
    assert_eq!(json["source_device"], b.nodes[0].id.as_str());
    assert!(
        json.get("expires_at").is_none(),
        "the suggestion is not applied"
    );
    assert!(json.get("secret").is_none() && json.get("read_policy").is_none());
    let prov = &json["provenance"];
    assert_eq!(prov["kind"], "contact");
    assert_eq!(prov["space_id"], a.space_id.as_str());
    assert_eq!(prov["offer_id"], id.as_str());
    assert_eq!(prov["level"], "in_person");
    assert_eq!(
        prov["name"],
        e.contact(&a.space_id).unwrap().petname.as_str()
    );
    let atts = json["attachments"].as_array().unwrap();
    let names: Vec<&str> = atts.iter().map(|x| x["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["report.pdf", "notes.txt", "empty.md"]);
    let mimes: Vec<&str> = atts.iter().map(|x| x["mime"].as_str().unwrap()).collect();
    assert_eq!(
        mimes,
        vec!["application/pdf", "text/plain", "text/markdown"]
    );
    assert!(atts.iter().all(|x| x.get("thumbnail").is_none()));

    // Nothing in clear on disk, nothing left over; the bytes are exactly the files'.
    for idx in 0..3u32 {
        let enc = std::fs::read(e.store.file_path(&format!("files/{item}_{idx}.enc"))).unwrap();
        assert!(!enc.windows(small.len()).any(|w| w == small.as_slice()));
    }
    assert!(orphans(e).is_empty());
    assert_eq!(plain_of(e, &item, 0), big);
    assert_eq!(plain_of(e, &item, 1), small);
    assert_eq!(plain_of(e, &item, 2), Vec::<u8>::new());

    // Léa's other devices see it as an item of the space, and the outcome follows.
    let sent = b.e(0).sync().unwrap();
    assert_eq!(sent.outbox_pending, 0);
    // The sender reads "accepted".
    a.e(0).refresh_outgoing_offers().unwrap();
    assert_eq!(state_of_sent(&a, &id), OfferState::Accepted);
    // A second accept, and a refusal, find it answered.
    assert_eq!(code_of(e.accept_offer(&id, false)), "offer_closed");
    assert_eq!(code_of(e.refuse_offer(&id)), "offer_closed");
}

fn state_of_sent(a: &Person, id: &str) -> OfferState {
    a.e(0).outgoing_offer(id).unwrap().state
}

#[test]
fn keeping_applies_the_suggested_time_only_when_the_user_chooses_it() {
    let (clock, a, b) = link_with_fresh_state();
    let kept = send(&a, &b, &[("a.txt", b"keep")], Some(3600));
    let plain = send(&a, &b, &[("b.txt", b"plain")], Some(60));
    read(&b, 0);
    let e = b.e(0);
    let now = u64::try_from(clock.now_ms()).unwrap();
    let item = e.accept_offer(&kept, true).unwrap();
    let json = payload_of(e, &item);
    assert_eq!(json["expires_at"].as_u64(), Some(now + 3_600_000));
    assert_eq!(json["provenance"]["at"].as_u64(), Some(now));
    // Declined: no expiry whatever the sender suggested.
    let item = e.accept_offer(&plain, false).unwrap();
    assert!(payload_of(e, &item).get("expires_at").is_none());
    // No suggestion: `keep` has nothing to apply.
    let none = send(&a, &b, &[("c.txt", b"none")], None);
    read(&b, 0);
    let item = e.accept_offer(&none, true).unwrap();
    assert!(payload_of(e, &item).get("expires_at").is_none());
}

#[test]
fn what_the_sender_dictates_is_ignored_and_the_names_are_sanitised() {
    let (_clock, a, b) = link_with_fresh_state();
    // A manifest with every field the format does not know, a hostile `read_policy`, `secret: false`;
    // a message whose blob says HTML, and more than a message says.
    let extra = r#","secret":false,"read_policy":"after_first_read","expires_at":1,
        "source_device":"00000000-0000-4000-8000-0000000000ff","audience":{"type":"member"},
        "title":"root","text":{"plain":"root"},"url":"https://root.example",
        "mime":"text/html","keep_secs":60,"thumbnail":"AAAA""#;
    let message = r#"{"title":"Pwned\u202e","text":{"plain":"<b>x</b>","html":"<script>1</script>",
        "source_format":"html"},"url":"https://evil.example","secret":true,"read_policy":"after_first_read",
        "attachments":[{"name":"x.exe"}]}"#;
    let files: &[(&str, &[u8])] = &[
        ("dir/inv:oice\u{202e}fdp.exe", b"one"),
        ("CON.txt", b"two"),
        ("page.html", b"<script>alert(1)</script>"),
        ("logo.svg", b"<svg onload=alert(1)/>"),
        ("..", b"dots"),
    ];
    let id = deposit(
        &a,
        &b,
        Craft {
            extra,
            message: Some(message),
            ..Craft::new(files)
        },
    );
    read(&b, 0);
    let e = b.e(0);
    // The request already shows the sanitised names.
    let want: Vec<String> = files.iter().map(|(n, _)| sanitize_name(n)).collect();
    assert_eq!(view(&b, 0, &id).preview.unwrap().names, want);
    let item = e.accept_offer(&id, false).unwrap();
    let json = payload_of(e, &item);
    assert_ne!(json["id"], id.as_str());
    assert_eq!(json["source_device"], b.nodes[0].id.as_str());
    for dropped in ["secret", "read_policy", "expires_at", "audience"] {
        assert!(json.get(dropped).is_none(), "{dropped} copied: {json}");
    }
    // The message is the sender's to write, but only from `message` and only as text: sanitised,
    // never HTML. A `title`, `text` or `url` at the root is ignored.
    assert_eq!(json["title"], "Pwned");
    assert_eq!(json["text"]["plain"], "<b>x</b>");
    assert_eq!(json["text"]["source_format"], "plain");
    assert!(json["text"].get("html").is_none());
    assert!(!json.to_string().contains("script"));
    assert_eq!(json["url"], "https://evil.example");
    let atts = json["attachments"].as_array().unwrap();
    for (att, name) in atts.iter().zip(&want) {
        assert_eq!(att["name"], name.as_str());
        assert!(att.get("thumbnail").is_none());
    }
    // The type comes from the sanitised extension through the fixed table, nothing active.
    let mimes: Vec<&str> = atts.iter().map(|x| x["mime"].as_str().unwrap()).collect();
    assert_eq!(
        mimes,
        vec![
            "application/octet-stream",
            "text/plain",
            "application/octet-stream",
            "application/octet-stream",
            "application/octet-stream"
        ]
    );
    // The item has the default read policy and is not hidden.
    let row = e.store.read(|db| db.item(&item)).unwrap().unwrap();
    assert!(!row.secret);
    assert_eq!(row.read_policy, "until_expiry");
    assert_eq!(row.payload_expires_at_ms, None);
    assert_eq!(plain_of(e, &item, 1), b"two");
}

#[test]
fn a_blob_order_the_relay_does_not_keep_is_matched_by_id() {
    let (_clock, a, b) = link_with_fresh_state();
    // Random blob ids in the manifest's order: the relay lists them sorted by id.
    let files: Vec<(String, Vec<u8>)> = (0..6)
        .map(|i| (format!("f{i}.txt"), bytes(100 + i * 37, i as u8)))
        .collect();
    let refs: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(n, c)| (n.as_str(), c.as_slice()))
        .collect();
    let id = deposit(&a, &b, Craft::new(&refs));
    let listed = b.e(0).transport.contact_inbox().unwrap().offers[0]
        .blobs
        .clone();
    assert!(
        listed.windows(2).all(|w| w[0].blob_id < w[1].blob_id),
        "the double lists by id"
    );
    assert_eq!(read(&b, 0).new_requests, 1);
    let item = b.e(0).accept_offer(&id, false).unwrap();
    for (i, (_, content)) in files.iter().enumerate() {
        assert_eq!(&plain_of(b.e(0), &item, i as u32), content);
    }
}

#[test]
fn an_offer_that_says_secret_is_rejected_locally_unattributed_and_never_importable() {
    let (_clock, a, b) = link_with_fresh_state();
    let id = deposit(
        &a,
        &b,
        Craft {
            extra: r#","secret":true"#,
            ..Craft::new(&[("passwords.txt", b"hunter2")])
        },
    );
    // The first sync reads the inbox and flushes what Léa had queued; the next ones queue nothing.
    assert_eq!(b.e(0).sync().unwrap().new_requests, 0);
    b.e(0).sync().unwrap();
    let posted = b.relay.count("post_item_state");
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Rejected);
    assert_eq!(v.reason.as_deref(), Some("offer_secret_refused"));
    assert!(v.contact.is_none() && v.preview.is_none());
    // Before the signature: not the contact's doing, so not remembered and not published.
    assert!(ledger_of(&b, 0, &a).is_empty());
    b.e(0).sync().unwrap();
    assert_eq!(
        b.relay.count("post_item_state"),
        posted,
        "no outcome record"
    );
    // Told to the relay so that the sender reads "not accepted"; never importable.
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("refused"));
    assert_eq!(code_of(b.e(0).accept_offer(&id, false)), "offer_closed");
    assert_eq!(b.relay.count("contact_claim"), 0);
    assert_eq!(b.relay.count("contact_download"), 0);
    assert!(b.e(0).list_items().unwrap().is_empty());
    // The same offer read again changes nothing.
    assert_eq!(read(&b, 0).rejected, 0);
    assert_eq!(b.e(0).list_requests().unwrap().len(), 1);
}

#[test]
fn a_forged_signature_and_an_unknown_device_are_refusals_of_the_relay_not_of_the_contact() {
    let (_clock, a, b) = link_with_fresh_state();
    // Alex's key, but the offer binds an anchor that is not the pinned one: the signature fails.
    let forged = deposit(
        &a,
        &b,
        Craft {
            sender_anchor: Some([9; 32]),
            ..Craft::new(&[("a.txt", b"a")])
        },
    );
    // A key nobody listed: unknown device. The contact's set is fetched once, and it stays unknown.
    let stranger = deposit(
        &a,
        &b,
        Craft {
            signer: Some(DeviceKeys::generate().unwrap()),
            ..Craft::new(&[("b.txt", b"b")])
        },
    );
    let sets = b.relay.count("contact_device_set");
    let r = read(&b, 0);
    assert_eq!((r.new_requests, r.rejected), (0, 2));
    assert_eq!(
        b.relay.count("contact_device_set") - sets,
        1,
        "one fetch of the contact's device set"
    );
    let f = view(&b, 0, &forged);
    assert_eq!(f.reason.as_deref(), Some("offer_signature_invalid"));
    let s = view(&b, 0, &stranger);
    assert_eq!(s.reason.as_deref(), Some("offer_sender_unknown"));
    assert!(f.contact.is_none() && s.contact.is_none());
    assert!(ledger_of(&b, 0, &a).is_empty(), "never in the ledger");
    // The forged one is closed at the relay; the unknown device may be a device not known *yet*, so
    // the offer is left there and judged again at the next read.
    assert_eq!(
        hub_of(&b).offer_state(&b.space_id, &forged),
        Some("refused")
    );
    assert_eq!(
        hub_of(&b).offer_state(&b.space_id, &stranger),
        Some("pending")
    );
    let again = read(&b, 0);
    assert_eq!((again.new_requests, again.rejected), (0, 0));
    assert_eq!(b.e(0).list_requests().unwrap().len(), 2);
}

// ---------------------------------------------------------------------------------------------
// Failures before the commit give the offer back
// ---------------------------------------------------------------------------------------------

#[test]
fn a_download_that_fails_gives_the_claim_back_and_leaves_nothing() {
    let (_clock, a, b) = link_with_fresh_state();
    let content = bytes(2_600_000, 7);
    let id = send(&a, &b, &[("big.bin", &content), ("small.txt", b"s")], None);
    read(&b, 0);
    let e = b.e(0);
    // The second part of the first file never arrives.
    b.relay
        .fail_next_after("contact_download", 1, RelayError::Network("cut".into()));
    assert_eq!(code_of(e.accept_offer(&id, false)), "network");
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Pending);
    assert!(v.item_id.is_none());
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("pending"));
    assert!(orphans(e).is_empty());
    assert!(e.list_items().unwrap().is_empty());
    assert!(ledger_of(&b, 0, &a).is_empty());
    // Again, with a new item id.
    let item = e.accept_offer(&id, false).unwrap();
    assert_eq!(plain_of(e, &item, 0), content);
    assert_eq!(e.list_items().unwrap().len(), 1);
}

#[test]
fn a_file_that_does_not_authenticate_rejects_the_offer_for_good() {
    let (_clock, a, b) = link_with_fresh_state();
    let content = bytes(200_000, 2);
    let id = deposit(
        &a,
        &b,
        Craft {
            corrupt: true,
            ..Craft::new(&[("a.bin", &content)])
        },
    );
    read(&b, 0);
    let e = b.e(0);
    assert_eq!(code_of(e.accept_offer(&id, false)), "offer_file_invalid");
    // The signature verified, so this one is attributed: ledger and published.
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Rejected);
    assert_eq!(v.reason.as_deref(), Some("offer_file_invalid"));
    assert!(v.contact.is_some());
    assert_eq!(
        ledger_of(&b, 0, &a),
        vec![(id.clone(), OutcomeKind::Rejected)]
    );
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("refused"));
    assert!(orphans(e).is_empty());
    assert!(e.list_items().unwrap().is_empty());
    assert_eq!(code_of(e.accept_offer(&id, false)), "offer_closed");
}

#[test]
fn an_offer_larger_than_what_the_relay_of_the_person_takes_is_rejected_after_its_signature() {
    let (_clock, a, b) = link_with_fresh_state();
    let id = send(&a, &b, &[("a.bin", &bytes(5_000, 1))], None);
    // Léa's relay takes less than the offer holds.
    b.relay.with(|s| s.limits.max_blob_bytes = 1_000);
    b.e(0).drop_session();
    b.e(0).ensure_session().unwrap();
    let r = read(&b, 0);
    assert_eq!((r.new_requests, r.rejected), (0, 1));
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Rejected);
    assert_eq!(v.reason.as_deref(), Some("offer_too_large"));
    assert!(v.contact.is_some(), "signed, so attributed");
    assert_eq!(
        ledger_of(&b, 0, &a),
        vec![(id.clone(), OutcomeKind::Rejected)]
    );
}

#[test]
fn a_stale_key_epoch_is_caught_up_and_the_item_goes() {
    let (_clock, a, b) = link_with_fresh_state();
    let id = send(&a, &b, &[("a.txt", b"epoch")], None);
    read(&b, 0);
    b.relay.fail_next(
        "post_item",
        RelayError::problem(crate::runtime::transport::ApiProblem {
            status: 409,
            code: "stale_key_epoch".into(),
            key_epoch: Some(1),
            ..Default::default()
        }),
    );
    let e = b.e(0);
    let item = e.accept_offer(&id, false).unwrap();
    assert!(
        b.relay.count("post_item") >= 2,
        "tried again after a catch-up"
    );
    assert_eq!(view(&b, 0, &id).status, RequestStatus::Accepted);
    assert_eq!(plain_of(e, &item, 0), b"epoch");
}

#[test]
fn the_lease_is_renewed_while_a_long_import_runs() {
    let (clock, a, b) = link_with_fresh_state();
    let content = bytes(2_600_000, 5);
    let id = send(&a, &b, &[("long.bin", &content)], None);
    read(&b, 0);
    // The first part is slow: 14 of the 15 minutes of the lease go by.
    let slow = clock.clone();
    b.relay
        .during_next("contact_download", move || slow.advance(14 * 60_000));
    let item = b.e(0).accept_offer(&id, false).unwrap();
    assert_eq!(b.relay.count("contact_claim"), 2, "claimed, then renewed");
    assert_eq!(plain_of(b.e(0), &item, 0), content);
    assert_eq!(view(&b, 0, &id).status, RequestStatus::Accepted);
}

#[test]
fn a_commit_lost_to_the_network_is_finished_by_the_next_sync() {
    let (_clock, a, b) = link_with_fresh_state();
    let id = send(&a, &b, &[("a.txt", b"late")], None);
    read(&b, 0);
    let e = b.e(0);
    b.relay
        .fail_next("contact_commit", RelayError::Network("cut".into()));
    assert_eq!(code_of(e.accept_offer(&id, false)), "network");
    // The item is posted; only the receipt is missing: shown as being accepted, never as accepted.
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Accepting);
    let item = v.item_id.clone().unwrap();
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("claimed"));
    assert!(ledger_of(&b, 0, &a).is_empty());
    e.sync().unwrap();
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Accepted);
    assert_eq!(v.item_id.as_deref(), Some(item.as_str()));
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("accepted"));
    assert_eq!(e.list_items().unwrap().len(), 1);
}

// ---------------------------------------------------------------------------------------------
// A crash: never accepted without the item, never an orphan
// ---------------------------------------------------------------------------------------------

fn crash_after(step: AcceptStep) -> (Arc<TestClock>, Person, Person, String, Vec<u8>) {
    let (clock, a, mut b) = link_with_fresh_state();
    let content = bytes(300_000, 4);
    let id = send(&a, &b, &[("doc.bin", &content), ("n.txt", b"n")], None);
    read(&b, 0);
    b.e(0).crash_at(step);
    let err = b.e(0).accept_offer(&id, false).unwrap_err();
    assert!(
        matches!(&err, CoreError::Internal { reason } if reason.contains("crash")),
        "{err:?}"
    );
    // The process dies here: a new one opens the same store.
    restart(&mut b, 0);
    (clock, a, b, id, content)
}

#[test]
fn a_crash_after_the_claim_gives_the_offer_back_at_the_next_read() {
    let (_clock, _a, b, id, content) = crash_after(AcceptStep::Claimed);
    let e = b.e(0);
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("claimed"));
    assert!(e.list_items().unwrap().is_empty());
    e.sync().unwrap();
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Pending);
    assert!(v.item_id.is_none());
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("pending"));
    assert!(orphans(e).is_empty());
    // It can be accepted again.
    let item = e.accept_offer(&id, false).unwrap();
    assert_eq!(plain_of(e, &item, 0), content);
}

#[test]
fn a_crash_after_the_files_are_staged_leaves_no_file_behind() {
    let (_clock, _a, b, id, _content) = crash_after(AcceptStep::Staged);
    let e = b.e(0);
    // The restart itself dropped the staged files; no item exists.
    assert!(orphans(e).is_empty(), "{:?}", orphans(e));
    assert!(e.list_items().unwrap().is_empty());
    assert_ne!(view(&b, 0, &id).status, RequestStatus::Accepted);
    e.sync().unwrap();
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Pending);
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("pending"));
    assert!(orphans(e).is_empty() && e.list_items().unwrap().is_empty());
    assert!(ledger_of(&b, 0, &_a).is_empty());
}

#[test]
fn a_crash_with_the_item_queued_sends_it_and_commits_once() {
    let (_clock, a, b, id, content) = crash_after(AcceptStep::Enqueued);
    let e = b.e(0);
    assert_eq!(
        e.list_items().unwrap().len(),
        1,
        "the item is queued in the outbox"
    );
    assert_eq!(view(&b, 0, &id).status, RequestStatus::Accepting);
    assert!(ledger_of(&b, 0, &a).is_empty());
    e.sync().unwrap();
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Accepted);
    let item = v.item_id.unwrap();
    assert_eq!(e.list_items().unwrap().len(), 1, "one copy");
    assert_eq!(plain_of(e, &item, 0), content);
    assert!(orphans(e).is_empty());
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("accepted"));
}

#[test]
fn a_crash_after_the_post_commits_the_item_at_the_next_read_and_never_makes_a_second() {
    let (_clock, a, b, id, content) = crash_after(AcceptStep::Posted);
    let e = b.e(0);
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("claimed"));
    assert!(
        ledger_of(&b, 0, &a).is_empty(),
        "not accepted before the receipt"
    );
    assert_eq!(view(&b, 0, &id).status, RequestStatus::Accepting);
    e.sync().unwrap();
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Accepted);
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("accepted"));
    assert_eq!(
        ledger_of(&b, 0, &a),
        vec![(id.clone(), OutcomeKind::Accepted)]
    );
    let items = e.list_items().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(plain_of(e, &v.item_id.unwrap(), 0), content);
    assert!(orphans(e).is_empty());
    e.sync().unwrap();
    assert_eq!(e.list_items().unwrap().len(), items.len());
}

#[test]
fn an_item_that_was_never_sent_is_given_up_when_the_relay_refuses_it() {
    let (_clock, _a, b, id, _content) = crash_after(AcceptStep::Enqueued);
    let e = b.e(0);
    let item = view(&b, 0, &id).item_id.unwrap();
    // The outbox ends this item as failed (the relay refuses it for good).
    b.relay
        .fail_next("post_item", RelayError::api(422, "validation_failed"));
    e.sync().unwrap();
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Pending);
    assert!(e.get_item(&item).unwrap().is_none());
    assert!(orphans(e).is_empty());
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("pending"));
}

// ---------------------------------------------------------------------------------------------
// Two devices of the person
// ---------------------------------------------------------------------------------------------

/// Léa has two devices, both confirmed by Alex, and both know the link: the second learns it from the
/// records of its person.
fn two_devices() -> (Arc<TestClock>, Person, Person) {
    let (clock, a, b) = world(1, 2);
    link_up(a.e(0), b.e(0));
    b.e(0).publish_device_set().unwrap();
    b.e(1).publish_device_set().unwrap();
    a.e(0).refresh_contact_devices(&b.space_id).unwrap();
    a.e(0)
        .confirm_contact_device(&b.space_id, &b.nodes[1].ed())
        .unwrap();
    b.e(0).sync().unwrap();
    b.e(1).sync().unwrap();
    b.e(1).refresh_contact_devices(&a.space_id).unwrap();
    (clock, a, b)
}

#[test]
fn a_second_device_that_asks_while_one_holds_the_claim_is_told_it_is_handled_elsewhere() {
    let (_clock, a, b) = two_devices();
    let dir = tempfile::tempdir().unwrap();
    let id = a
        .e(0)
        .send_offer(
            &b.space_id,
            draft(vec![file(dir.path(), "a.txt", b"two devices")]),
        )
        .unwrap();
    assert_eq!(read(&b, 0).new_requests, 1);
    assert_eq!(read(&b, 1).new_requests, 1);
    // Device 0 holds the lease (it is importing).
    b.e(0).transport.contact_claim(&id).unwrap();
    assert_eq!(code_of(b.e(1).accept_offer(&id, false)), "offer_claimed");
    let v = view(&b, 1, &id);
    assert!(v.handled_elsewhere);
    assert_eq!(v.status, RequestStatus::Pending);
    // The relay's list says the same at the next read, and says it no more once it is released.
    b.e(1)
        .store
        .tx(|db| db.set_contact_request_reason(&parse_uuid(&id, "o").unwrap(), None))
        .unwrap();
    read(&b, 1);
    assert!(view(&b, 1, &id).handled_elsewhere);
    b.e(0).transport.contact_release(&id).unwrap();
    read(&b, 1);
    assert!(!view(&b, 1, &id).handled_elsewhere);
    // Device 1 may take it now.
    let item = b.e(1).accept_offer(&id, false).unwrap();
    assert_eq!(plain_of(b.e(1), &item, 0), b"two devices");
    // Device 0 learns it: the relay's list only says "accepted elsewhere" (a word, no ledger entry, never
    // an answer of the person); the outcome of device 1 then sets the real state and fills its ledger.
    read(&b, 0);
    let v0 = view(&b, 0, &id);
    assert_eq!(v0.status, RequestStatus::Expired);
    assert_eq!(v0.reason.as_deref(), Some("accepted_elsewhere"));
    assert!(ledger_of(&b, 0, &a).is_empty());
    b.e(1).sync().unwrap();
    b.e(0).sync().unwrap();
    assert_eq!(
        ledger_of(&b, 0, &a),
        vec![(id.clone(), OutcomeKind::Accepted)]
    );
    assert_eq!(code_of(b.e(0).accept_offer(&id, false)), "offer_closed");
    assert_eq!(CLAIMED_ELSEWHERE, "claimed_elsewhere");
}

#[test]
fn what_one_device_refused_closes_the_request_of_the_other_and_is_never_replayed() {
    let (_clock, a, b) = two_devices();
    let id = send(&a, &b, &[("a.txt", b"nope")], None);
    read(&b, 0);
    read(&b, 1);
    // Device 1 refuses.
    b.e(1).refuse_offer(&id).unwrap();
    assert_eq!(view(&b, 1, &id).status, RequestStatus::Refused);
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("refused"));
    assert_eq!(
        ledger_of(&b, 1, &a),
        vec![(id.clone(), OutcomeKind::Refused)]
    );
    assert!(
        view(&b, 1, &id).preview.is_none(),
        "the sealed names are dropped"
    );
    // The record reaches device 0: its ledger and its request follow, and it never opens it again.
    b.e(1).sync().unwrap();
    b.e(0).sync().unwrap();
    assert_eq!(view(&b, 0, &id).status, RequestStatus::Refused);
    assert_eq!(
        ledger_of(&b, 0, &a),
        vec![(id.clone(), OutcomeKind::Refused)]
    );
    assert_eq!(code_of(b.e(0).accept_offer(&id, false)), "offer_closed");
    // The sender reads "not accepted".
    a.e(0).refresh_outgoing_offers().unwrap();
    assert_eq!(state_of_sent(&a, &id), OfferState::NotAccepted);
}

#[test]
fn an_offer_the_ledger_holds_is_replayed_even_when_the_relay_shows_it_again() {
    let (_clock, a, b) = two_devices();
    let id = send(&a, &b, &[("a.txt", b"again")], None);
    let offer = parse_uuid(&id, "offer").unwrap();
    // Device 0 refused it, and its record reached device 1 (the relay is made to forget).
    let outcome = crate::contacts::OfferOutcome::sign(
        &b.nodes[0].keys(),
        crate::contacts::OutcomeRecord {
            own_space: parse_uuid(&b.space_id, "lea").unwrap(),
            peer_space: alex_space(&a),
            offer_id: offer,
            at_ms: u64::try_from(T0).unwrap(),
            outcome: OutcomeKind::Refused,
        },
    )
    .unwrap();
    let e = b.e(1);
    e.with_crypto(|c, db, act| {
        e.apply_contact_state(
            c,
            db,
            act,
            &crate::pin::ItemStateKind::OfferOutcome(Box::new(outcome)),
            T0,
        )
    })
    .unwrap();
    let r = read(&b, 1);
    assert_eq!((r.new_requests, r.replayed), (0, 1));
    assert!(e.list_requests().unwrap().is_empty());
    // The refusal the person made is told to the relay that still shows it.
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("refused"));
}

// ---------------------------------------------------------------------------------------------
// Refusing, removing, expiring, withdrawing
// ---------------------------------------------------------------------------------------------

#[test]
fn refusing_closes_the_request_drops_the_envelope_and_tells_the_sender_nothing_but_not_accepted() {
    let (_clock, a, b) = link_with_fresh_state();
    let id = send(&a, &b, &[("secretish.txt", b"private")], None);
    read(&b, 0);
    let e = b.e(0);
    let offer = parse_uuid(&id, "o").unwrap();
    assert!(e
        .store
        .read(|db| db.contact_request(&offer))
        .unwrap()
        .unwrap()
        .envelope
        .is_some());
    e.refuse_offer(&id).unwrap();
    let row = e
        .store
        .read(|db| db.contact_request(&offer))
        .unwrap()
        .unwrap();
    assert_eq!(row.state, RequestState::Refused);
    assert!(row.envelope.is_none() && !row.has_preview);
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("refused"));
    assert_eq!(
        ledger_of(&b, 0, &a),
        vec![(id.clone(), OutcomeKind::Refused)]
    );
    assert_eq!(b.relay.count("contact_download"), 0);
    assert!(e.list_items().unwrap().is_empty());
    // Nothing of the offer is left in the clear, names or sizes.
    assert!(!on_disk(&b, 0, b"secretish.txt"));
    a.e(0).refresh_outgoing_offers().unwrap();
    assert_eq!(state_of_sent(&a, &id), OfferState::NotAccepted);
    assert_eq!(code_of(e.accept_offer(&id, false)), "offer_closed");
    assert_eq!(code_of(e.refuse_offer(&id)), "offer_closed");
    assert_eq!(
        code_of(e.refuse_offer(&format_uuid(&[1; 16]))),
        "offer_not_found"
    );
    // Offline: the person's answer waits, nothing changes.
    let id2 = send(&a, &b, &[("two.txt", b"two")], None);
    read(&b, 0);
    b.relay.set_offline(true);
    assert_eq!(code_of(e.refuse_offer(&id2)), "network");
    assert_eq!(view(&b, 0, &id2).status, RequestStatus::Pending);
}

#[test]
fn nothing_is_ever_accepted_by_itself() {
    let (_clock, a, b) = link_with_fresh_state();
    send(&a, &b, &[("a.txt", b"a")], None);
    for _ in 0..3 {
        b.e(0).sync().unwrap();
    }
    assert_eq!(b.relay.count("contact_claim"), 0);
    assert_eq!(b.relay.count("contact_commit"), 0);
    assert_eq!(b.relay.count("contact_download"), 0);
    assert!(b.e(0).list_items().unwrap().is_empty());
}

#[test]
fn removing_or_blocking_a_contact_closes_its_requests_and_lists_no_more_from_it() {
    let (_clock, a, b) = link_with_fresh_state();
    let first = send(&a, &b, &[("a.txt", b"a")], None);
    read(&b, 0);
    b.e(0).remove_contact(&a.space_id).unwrap();
    assert_eq!(view(&b, 0, &first).status, RequestStatus::Rejected);
    assert_eq!(code_of(b.e(0).accept_offer(&first, false)), "offer_closed");
    // An offer of the removed contact that a relay still shows is not a request from it.
    let e = b.e(0);
    let mut report = InboxReport::default();
    let mut refreshed = BTreeSet::new();
    let offer = InboxOffer {
        offer_id: format_uuid(&[5; 16]),
        sender_space_id: a.space_id.clone(),
        envelope: vec![1; 400],
        envelope_size: 400,
        blobs: Vec::new(),
        state: InboxOfferState::Pending,
        claimed_by_me: false,
        created_at_ms: T0,
        expires_at_ms: T0 + 7 * DAY,
    };
    e.receive_offer(
        &e.active().unwrap(),
        &offer,
        T0,
        &mut refreshed,
        &mut report,
    )
    .unwrap();
    assert_eq!(report, InboxReport::default());
    assert_eq!(e.list_requests().unwrap().len(), 1, "only the closed one");
    // The same for a contact that was blocked.
    let (_clock, a2, b2) = link_with_fresh_state();
    let id2 = send(&a2, &b2, &[("b.txt", b"b")], None);
    read(&b2, 0);
    b2.e(0).block_contact(&a2.space_id).unwrap();
    assert_eq!(view(&b2, 0, &id2).status, RequestStatus::Rejected);
    assert_eq!(read(&b2, 0).new_requests, 0);
}

#[test]
fn an_offer_expires_after_seven_days_and_cannot_be_accepted_then() {
    let (clock, a, b) = link_with_fresh_state();
    let id = send(&a, &b, &[("a.txt", b"old")], None);
    read(&b, 0);
    let e = b.e(0);
    // Just before the end: still there.
    clock.advance(7 * DAY - 1_000);
    assert_eq!(view(&b, 0, &id).status, RequestStatus::Pending);
    clock.advance(2_000);
    // The call refuses even before the periodic pass has run, and closes the request.
    assert_eq!(code_of(e.accept_offer(&id, false)), "offer_expired");
    assert_eq!(view(&b, 0, &id).status, RequestStatus::Expired);
    assert_eq!(b.relay.count("contact_claim"), 0);
    assert_eq!(code_of(e.accept_offer(&id, false)), "offer_expired");
    assert_eq!(code_of(e.refuse_offer(&id)), "offer_expired");
    // The periodic pass expires one nobody touched, and the ledger remembers it.
    let (clock, a, b) = link_with_fresh_state();
    let id = send(&a, &b, &[("a.txt", b"old")], None);
    read(&b, 0);
    clock.advance(7 * DAY + 1_000);
    b.e(0).maintenance().unwrap();
    assert_eq!(view(&b, 0, &id).status, RequestStatus::Expired);
    assert_eq!(
        ledger_of(&b, 0, &a),
        vec![(id.clone(), OutcomeKind::Expired)]
    );
    assert!(!on_disk(&b, 0, b"a.txt"));
}

#[test]
fn an_offer_the_sender_withdrew_is_closed_when_it_is_accepted() {
    let (_clock, a, b) = link_with_fresh_state();
    let id = send(&a, &b, &[("a.txt", b"gone")], None);
    read(&b, 0);
    a.e(0).withdraw_offer(&id).unwrap();
    assert_eq!(code_of(b.e(0).accept_offer(&id, false)), "offer_closed");
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Expired);
    assert_eq!(v.reason.as_deref(), Some("withdrawn"));
    assert!(b.e(0).list_items().unwrap().is_empty());
    // Another offer withdrawn is closed by a plain read.
    let id2 = send(&a, &b, &[("b.txt", b"gone")], None);
    read(&b, 0);
    a.e(0).withdraw_offer(&id2).unwrap();
    assert_eq!(read(&b, 0).closed, 1);
    assert_eq!(view(&b, 0, &id2).status, RequestStatus::Expired);
}

// ---------------------------------------------------------------------------------------------
// Sealed at rest
// ---------------------------------------------------------------------------------------------

#[test]
fn the_names_and_sizes_of_a_request_are_not_in_clear_in_the_database_or_its_wal() {
    let (_clock, a, b) = link_with_fresh_state();
    const NAME: &str = "Quokka-Quarterly-Invoice-5521.pdf";
    let id = send(&a, &b, &[(NAME, &bytes(4096, 9))], None);
    read(&b, 0);
    let _ = view(&b, 0, &id);
    // The positive control: the scanner does see a name that is in the clear.
    b.e(0)
        .store
        .tx(|db| db.meta_set("scanner_control", b"Control-Marker-Otter"))
        .unwrap();
    assert!(on_disk(&b, 0, b"Control-Marker-Otter"));
    assert!(!on_disk(&b, 0, NAME.as_bytes()));
    assert!(!on_disk(&b, 0, b"Quokka"));
    // The request is there, with its names, once opened with the key.
    assert_eq!(view(&b, 0, &id).preview.unwrap().names, vec![NAME]);
    // After the answer the sealed copy is dropped too.
    b.e(0).refuse_offer(&id).unwrap();
    b.e(0).store.truncate_wal_if_due(true);
    assert!(!on_disk(&b, 0, NAME.as_bytes()));
    assert!(staged_files(b.e(0)).is_empty());
}

// ---------------------------------------------------------------------------------------------
// Review: an item that exists is never thrown away on a doubt
// ---------------------------------------------------------------------------------------------

fn no_answer_of_the_person(b: &Person, posted_before: usize) {
    assert_eq!(
        b.relay.count("post_item_state"),
        posted_before,
        "no OfferOutcome was published"
    );
}

#[test]
fn a_post_whose_answer_is_lost_keeps_the_item_and_the_next_sync_commits_it_once() {
    let (_clock, a, b) = link_with_fresh_state();
    let content = bytes(100_000, 3);
    let id = send(&a, &b, &[("a.bin", &content)], None);
    read(&b, 0);
    let e = b.e(0);
    // The relay takes the item; the answer never comes back.
    b.relay.lose_next_response("post_item");
    assert_eq!(code_of(e.accept_offer(&id, false)), "network");
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Accepting, "claimed, with its item");
    let item = v.item_id.clone().unwrap();
    assert_eq!(e.list_items().unwrap().len(), 1, "the item is still there");
    for dropped in [
        "post_tombstone",
        "delete_blob",
        "contact_delete_blob",
        "contact_release",
    ] {
        assert_eq!(b.relay.count(dropped), 0, "{dropped}");
    }
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("claimed"));
    // The next sync sends it again (idempotent), commits, and there is exactly one item.
    e.sync().unwrap();
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Accepted);
    assert_eq!(v.item_id.as_deref(), Some(item.as_str()));
    assert_eq!(e.list_items().unwrap().len(), 1);
    assert_eq!(plain_of(e, &item, 0), content);
    assert_eq!(b.relay.count("post_tombstone"), 0);
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("accepted"));
}

#[test]
fn a_commit_that_another_lease_refuses_leaves_the_request_alone_and_publishes_nothing() {
    let (_clock, a, b) = link_with_fresh_state();
    let id = send(&a, &b, &[("a.txt", b"lease")], None);
    read(&b, 0);
    let e = b.e(0);
    e.sync().unwrap();
    let posted = b.relay.count("post_item_state");
    b.relay
        .fail_next("contact_commit", RelayError::api(409, "offer_claimed"));
    assert_eq!(code_of(e.accept_offer(&id, false)), "offer_claimed");
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Accepting);
    assert!(ledger_of(&b, 0, &a).is_empty());
    no_answer_of_the_person(&b, posted);
    e.sync().unwrap();
    assert_eq!(view(&b, 0, &id).status, RequestStatus::Accepted);
    e.sync().unwrap();
    // The one OfferOutcome is the real one, after the receipt.
    assert_eq!(ledger_of(&b, 0, &a), vec![(id, OutcomeKind::Accepted)]);
    assert!(b.relay.count("post_item_state") > posted);
}

#[test]
fn a_commit_answer_lost_is_found_accepted_and_one_the_relay_closed_otherwise_is_not() {
    // Lost answer: the commit went through, the offer reads accepted, the person has the item.
    let (_clock, a, b) = link_with_fresh_state();
    let id = send(&a, &b, &[("a.txt", b"one")], None);
    read(&b, 0);
    let e = b.e(0);
    b.relay.lose_next_response("contact_commit");
    assert_eq!(code_of(e.accept_offer(&id, false)), "network");
    assert!(ledger_of(&b, 0, &a).is_empty());
    e.sync().unwrap();
    assert_eq!(view(&b, 0, &id).status, RequestStatus::Accepted);
    assert_eq!(e.list_items().unwrap().len(), 1);

    // The lease runs out before the commit, and the sender withdraws: closed, not accepted.
    let (clock, a, b) = link_with_fresh_state();
    let id = send(&a, &b, &[("b.txt", b"two")], None);
    read(&b, 0);
    let e = b.e(0);
    e.sync().unwrap();
    b.relay
        .fail_next("contact_commit", RelayError::Network("cut".into()));
    assert_eq!(code_of(e.accept_offer(&id, false)), "network");
    let item = view(&b, 0, &id).item_id.unwrap();
    clock.advance(16 * 60_000);
    a.e(0).withdraw_offer(&id).unwrap();
    let posted = b.relay.count("post_item_state");
    e.sync().unwrap();
    let v = view(&b, 0, &id);
    assert_eq!(
        v.status,
        RequestStatus::Expired,
        "not accepted, not refused"
    );
    assert_eq!(v.reason.as_deref(), Some("withdrawn"));
    assert!(v.item_id.is_none());
    assert!(ledger_of(&b, 0, &a).is_empty(), "never a ledger entry");
    no_answer_of_the_person(&b, posted);
    assert_eq!(e.list_items().unwrap().len(), 1, "the posted item is kept");
    assert_eq!(plain_of(e, &item, 0), b"two");
}

#[test]
fn a_slow_import_is_not_thrown_away_by_the_periodic_pass() {
    let (clock, a, b) = link_with_fresh_state();
    let content = bytes(2_600_000, 8);
    let id = send(&a, &b, &[("slow.bin", &content)], None);
    read(&b, 0);
    let e = b.e(0).clone();
    // The first part is slow: the lease of 15 minutes is over, and the periodic pass runs meanwhile.
    let (slow, pass) = (clock.clone(), e.clone());
    b.relay.during_next("contact_download", move || {
        slow.advance(16 * 60_000);
        pass.maintenance().unwrap();
    });
    let item = e.accept_offer(&id, false).unwrap();
    assert_eq!(plain_of(&e, &item, 0), content);
    assert_eq!(view(&b, 0, &id).status, RequestStatus::Accepted);
    assert!(
        b.relay.count("contact_claim") >= 2,
        "the lease was taken again"
    );
}

#[test]
fn a_queued_item_is_sent_not_imported_again_and_a_dropped_id_is_never_reused() {
    // Queued: the second accept sends it and downloads nothing.
    let (_clock, a, b, id, content) = crash_after(AcceptStep::Enqueued);
    let e = b.e(0);
    let item = view(&b, 0, &id).item_id.unwrap();
    let downloads = b.relay.count("contact_download");
    let got = e.accept_offer(&id, false).unwrap();
    assert_eq!(got, item, "the same item");
    assert_eq!(
        b.relay.count("contact_download"),
        downloads,
        "nothing imported again"
    );
    assert_eq!(e.list_items().unwrap().len(), 1);
    assert_eq!(plain_of(e, &item, 0), content);
    assert_eq!(ledger_of(&b, 0, &a), vec![(id, OutcomeKind::Accepted)]);

    // Failed for good: dropped, and the next try has a new id; the old one stays tombstoned.
    let (_clock, _a, b, id, content) = crash_after(AcceptStep::Enqueued);
    let e = b.e(0);
    let old = view(&b, 0, &id).item_id.unwrap();
    b.relay
        .fail_next("post_item", RelayError::api(422, "validation_failed"));
    e.dispatch(&old).unwrap();
    let new = e.accept_offer(&id, false).unwrap();
    assert_ne!(new, old);
    assert!(e.store.read(|db| db.is_tombstoned(&old)).unwrap());
    assert!(e.get_item(&old).unwrap().is_none());
    assert_eq!(e.list_items().unwrap().len(), 1);
    assert_eq!(plain_of(e, &new, 0), content);
}

#[test]
fn a_posted_item_is_committed_by_refuse_and_a_422_posts_the_same_item_again() {
    let (_clock, a, b) = link_with_fresh_state();
    let id = send(&a, &b, &[("a.txt", b"mine")], None);
    read(&b, 0);
    let e = b.e(0);
    b.relay
        .fail_next("contact_commit", RelayError::Network("cut".into()));
    assert_eq!(code_of(e.accept_offer(&id, false)), "network");
    let item = view(&b, 0, &id).item_id.unwrap();
    // "Refuse" never deletes what was posted: it commits.
    e.refuse_offer(&id).unwrap();
    assert_eq!(view(&b, 0, &id).status, RequestStatus::Accepted);
    assert_eq!(b.relay.count("contact_refuse"), 0);
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("accepted"));
    assert_eq!(e.list_items().unwrap().len(), 1);
    assert_eq!(plain_of(e, &item, 0), b"mine");

    // The relay says it does not hold the item: the same item is sent again, nothing is given back.
    let id2 = send(&a, &b, &[("b.txt", b"again")], None);
    read(&b, 0);
    b.relay
        .fail_next("contact_commit", RelayError::Network("cut".into()));
    assert_eq!(code_of(e.accept_offer(&id2, false)), "network");
    let item2 = view(&b, 0, &id2).item_id.unwrap();
    b.relay.forget_item(&item2);
    let posts = b.relay.count("post_item");
    assert_eq!(e.accept_offer(&id2, false).unwrap(), item2);
    assert!(b.relay.count("post_item") > posts, "sent again");
    assert_eq!(view(&b, 0, &id2).status, RequestStatus::Accepted);
    assert_eq!(view(&b, 0, &id2).item_id.as_deref(), Some(item2.as_str()));
    assert_eq!(e.list_items().unwrap().len(), 2);
    assert_eq!(plain_of(e, &item2, 0), b"again");
    assert_eq!(b.relay.count("post_tombstone"), 0);
}

#[test]
fn the_item_id_of_a_request_whose_item_is_gone_is_forgotten() {
    let (_clock, a, b) = link_with_fresh_state();
    let id = send(&a, &b, &[("a.txt", b"x")], None);
    read(&b, 0);
    let e = b.e(0);
    let item = e.accept_offer(&id, false).unwrap();
    assert_eq!(view(&b, 0, &id).item_id.as_deref(), Some(item.as_str()));
    e.delete_local(&item).unwrap();
    e.sync().unwrap();
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Accepted, "the answer stands");
    assert!(v.item_id.is_none());
    let _ = a;
}

// ---------------------------------------------------------------------------------------------
// Review: the relay is told only what is the same on every device
// ---------------------------------------------------------------------------------------------

/// A device that starts again on its database with a clock of its own.
fn restart_with_clock(p: &mut Person, i: usize, clock: Arc<TestClock>) {
    let dir = p.nodes[i]._dir.path().to_owned();
    let store = Store::open(&dir.join("tomi.db"), &dir.join("files"), &[9u8; 32]).unwrap();
    let engine = Engine::open(
        EngineConfig {
            platform: "android".into(),
            ..EngineConfig::default()
        },
        store,
        p.relay.transport(),
        clock,
    )
    .unwrap();
    p.nodes[i].engine = Arc::new(engine);
}

#[test]
fn a_device_with_a_skewed_clock_judges_an_offer_stale_alone_and_another_device_can_take_it() {
    let (_clock, a, mut b) = two_devices();
    let id = send(&a, &b, &[("a.txt", b"skew")], None);
    // Léa's second device runs ten days ahead.
    restart_with_clock(&mut b, 1, TestClock::new(T0 + 10 * DAY));
    let r = read(&b, 1);
    assert_eq!((r.new_requests, r.rejected), (0, 1));
    let v = view(&b, 1, &id);
    assert_eq!(v.status, RequestStatus::Rejected);
    assert_eq!(v.reason.as_deref(), Some("offer_stale"));
    assert!(v.contact.is_none() && ledger_of(&b, 1, &a).is_empty());
    // The relay was not told: the offer is still pending, and the other device takes it.
    assert_eq!(b.relay.count("contact_refuse"), 0);
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("pending"));
    read(&b, 0);
    let item = b.e(0).accept_offer(&id, false).unwrap();
    assert_eq!(plain_of(b.e(0), &item, 0), b"skew");
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("accepted"));
}

#[test]
fn what_the_relay_says_of_a_closed_offer_is_a_word_and_the_outcome_of_the_person_is_the_answer() {
    let (_clock, a, b) = two_devices();
    let id = send(&a, &b, &[("a.txt", b"closed")], None);
    read(&b, 0);
    read(&b, 1);
    b.e(1).refuse_offer(&id).unwrap();
    // Device 0 reads the inbox before the outcome of device 1 reaches it.
    read(&b, 0);
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Expired);
    assert_eq!(v.reason.as_deref(), Some("refused_elsewhere"));
    assert!(ledger_of(&b, 0, &a).is_empty());
    // The record then sets what the person did.
    b.e(1).sync().unwrap();
    b.e(0).sync().unwrap();
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Refused);
    assert!(v.reason.is_none());
    assert_eq!(ledger_of(&b, 0, &a), vec![(id, OutcomeKind::Refused)]);
}

// ---------------------------------------------------------------------------------------------
// Review: rulings
// ---------------------------------------------------------------------------------------------

#[test]
fn a_device_an_older_build_left_unconfirmed_brings_no_warning() {
    let (_clock, a, b) = {
        let (clock, a, b) = world(2, 1);
        link_up(a.e(0), b.e(0));
        (clock, a, b)
    };
    let sender = a.nodes[1].ed();
    // An older build stored Alex's second device as "not confirmed".
    b.e(0)
        .store
        .tx(|db| {
            let peer = alex_space(&a);
            let Some(LinkTrust::Active(mut set)) = db.link_trust(&peer)? else {
                panic!("an active link");
            };
            for e in &mut set.entries {
                if e.ed25519 == sender {
                    e.confirmed = false;
                }
            }
            db.put_link_trust(&peer, &LinkTrust::Active(set))
        })
        .unwrap();
    // Every device the link lists is trusted when it is read again (§3.4).
    assert!(b
        .e(0)
        .contact(&a.space_id)
        .unwrap()
        .devices
        .iter()
        .all(|d| d.confirmed));
    let first = deposit(
        &a,
        &b,
        Craft {
            signer: Some(a.nodes[1].keys()),
            ..Craft::new(&[("a.txt", b"second device")])
        },
    );
    assert_eq!(read(&b, 0).new_requests, 1);
    assert!(!view(&b, 0, &first).contact.unwrap().from_new_device);
    let item = b.e(0).accept_offer(&first, false).unwrap();
    assert_eq!(plain_of(b.e(0), &item, 0), b"second device");
}

#[test]
fn an_answered_request_can_be_dismissed_and_the_ledger_keeps_the_offer() {
    let (_clock, a, b) = link_with_fresh_state();
    let waiting = send(&a, &b, &[("a.txt", b"wait")], None);
    let refused = send(&a, &b, &[("b.txt", b"no")], None);
    let hostile = deposit(
        &a,
        &b,
        Craft {
            extra: r#","secret":true"#,
            ..Craft::new(&[("c.txt", b"s")])
        },
    );
    read(&b, 0);
    let e = b.e(0);
    assert_eq!(code_of(e.dismiss_request(&waiting)), "invalid_input");
    assert_eq!(
        code_of(e.dismiss_request(&format_uuid(&[3; 16]))),
        "offer_not_found"
    );
    e.refuse_offer(&refused).unwrap();
    e.dismiss_request(&refused).unwrap();
    e.dismiss_request(&hostile).unwrap();
    let left: Vec<String> = e
        .list_requests()
        .unwrap()
        .into_iter()
        .map(|r| r.offer_id)
        .collect();
    assert_eq!(left, vec![waiting.clone()]);
    // The ledger still holds what the person did, so the offer stays a replay.
    assert_eq!(ledger_of(&b, 0, &a), vec![(refused, OutcomeKind::Refused)]);
    // Only an open request has its sealed names opened.
    assert!(e.list_requests().unwrap()[0].preview.is_some());
}

// ---------------------------------------------------------------------------------------------
// Provenance on the item of the feed
// ---------------------------------------------------------------------------------------------

#[test]
fn an_accepted_item_carries_its_provenance_in_the_view_and_nothing_else_does() {
    use crate::item::{ReadPolicy, SourceFormat};
    use crate::runtime::actions::{DraftText, OutgoingDraft};

    let (clock, a, b) = link_with_fresh_state();
    let id = send(&a, &b, &[("a.txt", b"hello")], None);
    read(&b, 0);
    let e = b.e(0);
    let now = u64::try_from(clock.now_ms()).unwrap();
    let petname = e.contact(&a.space_id).unwrap().petname;
    let accepted = e.accept_offer(&id, false).unwrap();

    // The view of the item, by id and in the feed, says where it came from.
    let from_get = e.get_item(&accepted).unwrap().unwrap().provenance.unwrap();
    assert_eq!(from_get.peer_space_id, a.space_id);
    assert_eq!(from_get.petname, petname);
    assert_eq!(from_get.level, VerificationLevel::InPerson);
    assert_eq!(from_get.at_ms, now);
    let listed: Vec<_> = e
        .list_items()
        .unwrap()
        .into_iter()
        .filter(|v| v.provenance.is_some())
        .collect();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, accepted);
    // The same answer as the call by id.
    assert_eq!(e.item_provenance(&accepted).unwrap(), Some(from_get));

    // An ordinary item, a hidden one and an item this person sent to a contact have none.
    let dir = tempfile::tempdir().unwrap();
    let plain = e
        .enqueue(OutgoingDraft {
            id: None,
            title: Some("Note".into()),
            text: Some(DraftText {
                plain: "a note that says provenance".into(),
                html: None,
                markdown: None,
                source_format: SourceFormat::Plain,
            }),
            url: None,
            attachments: vec![],
            secret: false,
            expires_at_ms: None,
            read_policy: ReadPolicy::UntilExpiry,
        })
        .unwrap();
    let hidden = e
        .enqueue(OutgoingDraft {
            id: None,
            title: Some("Hidden".into()),
            text: None,
            url: None,
            attachments: vec![file(dir.path(), "secret.txt", b"never")],
            secret: true,
            expires_at_ms: None,
            read_policy: ReadPolicy::UntilExpiry,
        })
        .unwrap();
    for item in [&plain, &hidden] {
        let v = e.get_item(item).unwrap().unwrap();
        assert!(v.provenance.is_none(), "{item}");
        assert_eq!(e.item_provenance(item).unwrap(), None, "{item}");
    }
    // The word in the text of an item is not a provenance (the prefilter only skips the parse).
    assert!(e
        .list_items()
        .unwrap()
        .iter()
        .filter(|v| v.id != accepted)
        .all(|v| v.provenance.is_none()));

    // The sender's own device sees no provenance on the feed it sent from.
    assert!(a
        .e(0)
        .list_items()
        .unwrap()
        .iter()
        .all(|v| v.provenance.is_none()));
}

#[test]
fn the_view_of_an_item_never_prints_the_name_of_its_contact() {
    let (_clock, a, b) = link_with_fresh_state();
    let id = send(&a, &b, &[("a.txt", b"hello")], None);
    read(&b, 0);
    let e = b.e(0);
    let petname = e.contact(&a.space_id).unwrap().petname;
    let accepted = e.accept_offer(&id, false).unwrap();
    let view = e.get_item(&accepted).unwrap().unwrap();
    assert!(view.provenance.is_some());
    for dbg in [format!("{view:?}"), format!("{view:#?}")] {
        assert!(!dbg.contains(&petname), "{dbg}");
        assert!(dbg.contains("has_provenance: true"), "{dbg}");
    }
    let prov = format!("{:?}", view.provenance.unwrap());
    assert!(!prov.contains(&petname), "{prov}");
}

// ---------------------------------------------------------------------------------------------
// A message with the files, or alone (`contacts-v1.md` §6.6)
// ---------------------------------------------------------------------------------------------

pub(super) fn message(
    title: &str,
    text: &str,
    markdown: bool,
    url: Option<&str>,
) -> crate::contacts::OfferMessage {
    crate::contacts::OfferMessage::from_shown(
        Some(title.to_owned()),
        Some(text.to_owned()),
        markdown,
        url.map(str::to_owned),
    )
}

fn send_message(
    a: &Person,
    b: &Person,
    files: &[(&str, &[u8])],
    m: crate::contacts::OfferMessage,
) -> Result<String> {
    let dir = tempfile::tempdir().unwrap();
    let files = files
        .iter()
        .map(|(name, content)| file(dir.path(), name, content))
        .collect();
    a.e(0).send_offer(
        &b.space_id,
        OfferDraft {
            message: m,
            files,
            keep_secs: None,
            secret: false,
        },
    )
}

#[test]
fn a_message_goes_with_the_files_and_becomes_the_text_of_the_new_item() {
    let (_clock, a, b) = link_with_fresh_state();
    let id = send_message(
        &a,
        &b,
        &[("plan.pdf", b"the plan")],
        message(
            "  Pour toi\u{202E}  ",
            "**Bonjour**\r\nà demain\u{2066}",
            true,
            Some("https://example.org/x"),
        ),
    )
    .unwrap();
    let sent = a.e(0).outgoing_offer(&id).unwrap();
    assert_eq!(
        sent.title.as_deref(),
        Some("Pour toi\u{202E}"),
        "kept as written, trimmed"
    );
    assert!(sent.has_message);
    read(&b, 0);
    // Before consent: the sanitised message, next to the names.
    let p = view(&b, 0, &id).preview.unwrap();
    assert_eq!(p.message.title.as_deref(), Some("Pour toi"));
    assert_eq!(
        p.message.shown_text(),
        (Some("**Bonjour**\nà demain".to_owned()), true)
    );
    assert_eq!(p.message.url.as_deref(), Some("https://example.org/x"));
    assert_eq!(p.names, vec!["plan.pdf"]);
    assert!(!format!("{p:?}").contains("Bonjour"), "never in a log");
    // After consent: an ordinary item with the title, the text (Markdown) and the link.
    let item = b.e(0).accept_offer(&id, false).unwrap();
    let v = payload_of(b.e(0), &item);
    assert_eq!(v["title"], "Pour toi");
    assert_eq!(v["text"]["plain"], "**Bonjour**\nà demain");
    assert_eq!(v["text"]["markdown"], "**Bonjour**\nà demain");
    assert_eq!(v["text"]["source_format"], "markdown");
    assert!(v["text"].get("html").is_none());
    assert_eq!(v["url"], "https://example.org/x");
    assert_eq!(plain_of(b.e(0), &item, 0), b"the plan");
}

#[test]
fn a_message_alone_is_an_offer_without_files() {
    let (_clock, a, b) = link_with_fresh_state();
    let id = send_message(&a, &b, &[], message("Hello", "plain text", false, None)).unwrap();
    // One blob: the message's (§6.6).
    assert_eq!(hub_of(&a).blob_count(&b.space_id), 1);
    read(&b, 0);
    let p = view(&b, 0, &id).preview.unwrap();
    assert_eq!(p.count, 0);
    assert_eq!(
        p.message.shown_text(),
        (Some("plain text".to_owned()), false)
    );
    let item = b.e(0).accept_offer(&id, false).unwrap();
    let v = payload_of(b.e(0), &item);
    assert_eq!(v["title"], "Hello");
    assert_eq!(v["text"]["plain"], "plain text");
    assert_eq!(v["text"]["source_format"], "plain");
    assert!(v["text"].get("markdown").is_none());
    assert!(v["attachments"].as_array().is_none_or(Vec::is_empty));
    assert_eq!(
        a.e(0).outgoing_offer(&id).unwrap().state,
        crate::contacts::OfferState::Pending
    );
}

#[test]
fn an_item_reaches_the_contact_with_its_text_as_it_has_it_without_its_html() {
    // The text of an offer is the text object of an item without `html`: its plain text and its
    // Markdown both go, and the new item has the same text the sender's item had.
    let (_clock, a, b) = link_with_fresh_state();
    let draft = crate::runtime::actions::OutgoingDraft {
        id: None,
        title: None,
        text: Some(crate::runtime::actions::DraftText {
            plain: "Bonjour, à demain".into(),
            html: Some("<b>Bonjour</b>, à demain".into()),
            markdown: Some("**Bonjour**, à demain".into()),
            source_format: crate::item::SourceFormat::Html,
        }),
        url: None,
        attachments: Vec::new(),
        secret: false,
        expires_at_ms: None,
        read_policy: crate::item::ReadPolicy::UntilExpiry,
    };
    let note = a.e(0).enqueue(draft).unwrap();
    let id = a.e(0).send_item_to_contact(&b.space_id, &note).unwrap();
    read(&b, 0);
    // Shown as Markdown: the closest to the HTML it was shown as.
    let p = view(&b, 0, &id).preview.unwrap();
    assert_eq!(
        p.message.shown_text(),
        (Some("**Bonjour**, à demain".to_owned()), true)
    );
    let item = b.e(0).accept_offer(&id, false).unwrap();
    let v = payload_of(b.e(0), &item);
    assert_eq!(v["text"]["plain"], "Bonjour, à demain");
    assert_eq!(v["text"]["markdown"], "**Bonjour**, à demain");
    assert_eq!(v["text"]["source_format"], "markdown");
    assert!(v["text"].get("html").is_none());
}

#[test]
fn a_title_of_invisible_characters_is_dropped_and_the_files_still_go() {
    // The recipient's sanitising would empty it and refuse the whole offer: the sender drops it.
    let (_clock, a, b) = link_with_fresh_state();
    let invisible = crate::contacts::OfferMessage {
        title: Some("\u{200E}\u{200F}".into()),
        ..Default::default()
    };
    let id = send_message(&a, &b, &[("a.txt", b"one")], invisible).unwrap();
    read(&b, 0);
    let p = view(&b, 0, &id).preview.unwrap();
    assert!(p.message.is_empty());
    assert_eq!(p.names, vec!["a.txt"]);
}

#[test]
fn a_message_is_refused_when_nothing_can_carry_it_and_files_alone_still_go() {
    // An empty draft, a link that is not http(s), a text that does not fit the room of an item.
    let (_clock, a, b) = link_with_fresh_state();
    let empty = crate::contacts::OfferMessage {
        title: Some("   ".into()),
        ..Default::default()
    };
    assert_eq!(code_of(send_message(&a, &b, &[], empty)), "invalid_input");
    let js = crate::contacts::OfferMessage {
        url: Some("javascript:alert(1)".into()),
        ..Default::default()
    };
    assert_eq!(code_of(send_message(&a, &b, &[], js)), "invalid_input");
    let long = crate::contacts::OfferMessage {
        text: Some(crate::contacts::OfferText::plain(
            "x".repeat(crate::format::MAX_PAYLOAD_LEN),
        )),
        ..Default::default()
    };
    let e = send_message(&a, &b, &[], long).unwrap_err();
    assert_eq!(e.code(), "invalid_input");
    assert!(e.to_string().contains("payload exceeds 1 MiB"), "{e}");

    // Léa's devices run a build that reads files only: no message reaches them.
    let peer = parse_uuid(&b.space_id, "peer").unwrap();
    let set = match a
        .e(0)
        .store
        .read(|db| db.link_trust(&peer))
        .unwrap()
        .unwrap()
    {
        LinkTrust::Active(s) => s,
        LinkTrust::Suspended { .. } => panic!(),
    };
    let entries: Vec<crate::contacts::DeviceSetEntry> = set
        .entries
        .iter()
        .map(|e| crate::contacts::DeviceSetEntry {
            ed25519: e.ed25519,
            x25519: e.x25519,
            flags: crate::contacts::FLAG_CONTACT_CAPABLE,
        })
        .collect();
    let wire =
        crate::contacts::DeviceSet::sign(&b.nodes[0].keys(), &peer, set.n + 1, 1_000, &entries)
            .unwrap();
    let old = crate::contacts::AcceptedSet::from_wire(wire.to_bytes()).unwrap();
    a.e(0)
        .store
        .tx(|db| db.put_link_trust(&peer, &LinkTrust::Active(old)))
        .unwrap();
    assert_eq!(
        code_of(send_message(
            &a,
            &b,
            &[("a.txt", b"a")],
            message("t", "x", false, None)
        )),
        "offer_files_only"
    );
    assert_eq!(
        code_of(send_message(&a, &b, &[], message("t", "x", false, None))),
        "offer_files_only"
    );
    send_message(&a, &b, &[("a.txt", b"a")], Default::default()).unwrap();
}

#[test]
fn a_message_needs_a_relay_that_serves_its_blob_before_a_claim() {
    // A relay without `contact_messages` would not show the message before the person answers:
    // no message goes through it, with files or alone. Files alone still go.
    let (_clock, a, b) = link_with_fresh_state();
    a.e(0)
        .store
        .tx(|db| db.meta_set(crate::runtime::engine::FEATURES_KEY, br#"["contacts"]"#))
        .unwrap();
    assert_eq!(
        code_of(send_message(&a, &b, &[], message("t", "x", false, None))),
        "offer_files_only"
    );
    assert_eq!(
        code_of(send_message(
            &a,
            &b,
            &[("a.txt", b"a")],
            message("t", "x", false, None)
        )),
        "offer_files_only"
    );
    assert!(staged_files(a.e(0)).is_empty(), "nothing staged");
    send_message(&a, &b, &[("a.txt", b"a")], Default::default()).unwrap();
}

#[test]
fn a_message_has_the_room_of_an_item_and_arrives_intact() {
    // The largest text the sender lets go (its item on the recipient's side must fit 1 MiB too), with
    // a title and a link: it goes, is read before consent and becomes the text of the new item, byte
    // for byte.
    let (_clock, a, b) = link_with_fresh_state();
    // The room of an item, less what the recipient's item adds (its ids, its provenance).
    let overhead = r#"{"text":{"plain":"","source_format":"plain"},"title":"Big","url":"https://example.org/"}"#.len();
    let room =
        crate::format::MAX_PAYLOAD_LEN - 1 - overhead - crate::contacts::item_overhead_max(&[]);
    let text = "a".repeat(room);
    let m = crate::contacts::OfferMessage::from_shown(
        Some("Big".into()),
        Some(text.clone()),
        false,
        Some("https://example.org/".into()),
    );
    let id = send_message(&a, &b, &[], m).unwrap();
    let r = read(&b, 0);
    assert_eq!(r.new_requests, 1);
    let p = view(&b, 0, &id).preview.unwrap();
    assert_eq!(p.message.title.as_deref(), Some("Big"));
    assert_eq!(p.message.shown_text().0.as_deref(), Some(text.as_str()));
    let item = b.e(0).accept_offer(&id, false).unwrap();
    let v = payload_of(b.e(0), &item);
    assert_eq!(v["text"]["plain"].as_str(), Some(text.as_str()));
    assert_eq!(v["url"], "https://example.org/");

    // One byte more is what an item that does not fit gets.
    let over = crate::contacts::OfferMessage::from_shown(
        Some("Big".into()),
        Some(format!("{text}x")),
        false,
        Some("https://example.org/".into()),
    );
    let e = send_message(&a, &b, &[], over).unwrap_err();
    assert_eq!(e.code(), "invalid_input");
    assert!(staged_files(a.e(0)).is_empty(), "nothing staged");
}

#[test]
fn a_message_blob_that_does_not_authenticate_is_refused_as_malformed() {
    let (_clock, a, b) = link_with_fresh_state();
    let id = deposit(
        &a,
        &b,
        Craft {
            message: Some(r#"{"title":"Hello","text":{"plain":"hi","source_format":"plain"}}"#),
            corrupt_message: true,
            ..Craft::new(&[("a.txt", b"a")])
        },
    );
    let r = read(&b, 0);
    assert_eq!((r.new_requests, r.rejected), (0, 1));
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Rejected);
    assert_eq!(v.reason.as_deref(), Some("offer_malformed"));
    // The relay could have changed it: not the contact's word, not in the ledger.
    assert!(v.contact.is_none() && v.preview.is_none());
    assert!(ledger_of(&b, 0, &a).is_empty());
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("refused"));

    // A blob that authenticates but is not a message is refused the same way.
    let id = deposit(
        &a,
        &b,
        Craft {
            message: Some(r#"{"title":"a","title":"b"}"#),
            ..Craft::new(&[])
        },
    );
    read(&b, 0);
    assert_eq!(view(&b, 0, &id).reason.as_deref(), Some("offer_malformed"));
}

#[test]
fn a_message_that_cannot_be_fetched_now_is_read_at_the_next_pass() {
    let (_clock, a, b) = link_with_fresh_state();
    let other = send(&a, &b, &[("other.txt", b"o")], None);
    let id = send_message(&a, &b, &[], message("Hello", "hi", false, None)).unwrap();
    b.relay
        .fail_next("contact_download", RelayError::Network("cut".into()));
    let r = read(&b, 0);
    // The other offer is not held back; this one is not refused, only left for later.
    assert_eq!((r.new_requests, r.rejected, r.failed), (1, 0, 1));
    assert_eq!(view(&b, 0, &other).status, RequestStatus::Pending);
    assert_eq!(code_of(b.e(0).request(&id)), "offer_not_found");
    assert_eq!(hub_of(&b).offer_state(&b.space_id, &id), Some("pending"));
    let r = read(&b, 0);
    assert_eq!((r.new_requests, r.failed), (1, 0));
    let p = view(&b, 0, &id).preview.unwrap();
    assert_eq!(p.message.title.as_deref(), Some("Hello"));
}

#[test]
fn files_and_a_message_import_only_the_files_as_attachments() {
    let (_clock, a, b) = link_with_fresh_state();
    let id = send_message(
        &a,
        &b,
        &[("one.txt", b"one"), ("two.txt", b"two")],
        message("Both", "with files", false, None),
    )
    .unwrap();
    // Three blobs at the relay: two files and the message.
    assert_eq!(hub_of(&a).blob_count(&b.space_id), 3);
    read(&b, 0);
    let p = view(&b, 0, &id).preview.unwrap();
    assert_eq!(
        (p.count, p.names.clone()),
        (2, vec!["one.txt".to_owned(), "two.txt".to_owned()])
    );
    // The message was read with the offer: accepting does not fetch it again.
    let downloads = b.relay.count("contact_download");
    let item = b.e(0).accept_offer(&id, false).unwrap();
    assert_eq!(
        b.relay.count("contact_download") - downloads,
        2,
        "the two files"
    );
    let v = payload_of(b.e(0), &item);
    assert_eq!(v["title"], "Both");
    assert_eq!(v["text"]["plain"], "with files");
    let atts = v["attachments"].as_array().unwrap();
    let names: Vec<&str> = atts.iter().map(|x| x["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["one.txt", "two.txt"]);
    assert_eq!(plain_of(b.e(0), &item, 0), b"one");
    assert_eq!(plain_of(b.e(0), &item, 1), b"two");
}

#[test]
fn an_accepted_image_gets_a_thumbnail_made_on_this_device() {
    let (_clock, a, b) = link_with_fresh_state();
    let id = send(
        &a,
        &b,
        &[
            ("photo.jpg", b"jpeg bytes"),
            ("notes.txt", b"text"),
            ("logo.png", b"png bytes"),
            ("huge.png", b"png bytes too"),
        ],
        None,
    );
    read(&b, 0);
    let seen = std::sync::Mutex::new(Vec::new());
    let make = |mime: &str, data: &[u8]| {
        seen.lock().unwrap().push((mime.to_owned(), data.to_vec()));
        match data {
            b"jpeg bytes" => Some(crate::item::Thumbnail {
                mime: "image/jpeg".into(),
                data: vec![1, 2, 3],
            }),
            // Not a raster format a card shows: left out.
            b"png bytes" => Some(crate::item::Thumbnail {
                mime: "image/svg+xml".into(),
                data: vec![4],
            }),
            // Above 120 KiB: left out.
            _ => Some(crate::item::Thumbnail {
                mime: "image/png".into(),
                data: vec![0; 120 * 1024 + 1],
            }),
        }
    };
    let item = b.e(0).accept_offer_with(&id, false, Some(&make)).unwrap();
    // Only the images reach the maker, with their decrypted bytes and the MIME type of their name.
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            ("image/jpeg".to_owned(), b"jpeg bytes".to_vec()),
            ("image/png".to_owned(), b"png bytes".to_vec()),
            ("image/png".to_owned(), b"png bytes too".to_vec()),
        ]
    );
    let v = payload_of(b.e(0), &item);
    let atts = v["attachments"].as_array().unwrap();
    assert_eq!(atts[0]["thumbnail"]["mime"], "image/jpeg");
    assert_eq!(atts[0]["thumbnail"]["data"], B64.encode([1, 2, 3]));
    for att in &atts[1..] {
        assert!(att.get("thumbnail").is_none());
    }
    assert_eq!(plain_of(b.e(0), &item, 0), b"jpeg bytes");
}

#[test]
fn a_maker_that_panics_only_costs_the_thumbnail() {
    let (_clock, a, b) = link_with_fresh_state();
    let id = send(&a, &b, &[("photo.jpg", b"jpeg bytes")], None);
    read(&b, 0);
    let make = |_: &str, _: &[u8]| -> Option<crate::item::Thumbnail> { panic!("decoder") };
    let item = b.e(0).accept_offer_with(&id, false, Some(&make)).unwrap();
    let v = payload_of(b.e(0), &item);
    assert!(v["attachments"][0].get("thumbnail").is_none());
    assert_eq!(plain_of(b.e(0), &item, 0), b"jpeg bytes");
}
