//! Sending offers (`spec/contacts-v1.md` §6, §7.5, `api-v1.md` §4.15.3) on a [`ContactHub`]: Alex
//! sends, Léa receives (her devices read the hub through their own transport). The tests of the
//! helpers of `super` (`world`, `link_up`, `Person`) apply.

use std::path::Path;

use super::*;
use crate::contacts::{open_offer, AcceptedSet, Ledger, LinkTrust, OfferLink, OpenedOffer};
use crate::crypto::{format_uuid, parse_uuid};
use crate::item::{ReadPolicy, SourceFormat};
use crate::runtime::actions::{DraftAttachment, DraftText, OutgoingDraft};
use crate::runtime::contact_transport::SentOfferState;
use crate::runtime::contacts::{OfferDraft, OutgoingOfferView};
use crate::runtime::engine::Clock;

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

/// Bytes that do not repeat on a chunk boundary.
pub(super) fn bytes(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i.wrapping_mul(31).wrapping_add(usize::from(seed)) % 251) as u8)
        .collect()
}

pub(super) fn file(dir: &Path, name: &str, content: &[u8]) -> DraftAttachment {
    let path = dir.join(name);
    std::fs::write(&path, content).unwrap();
    DraftAttachment {
        path: path.to_string_lossy().into_owned(),
        name: name.to_owned(),
        mime: "application/octet-stream".into(),
        thumbnail: None,
    }
}

pub(super) fn draft(files: Vec<DraftAttachment>) -> OfferDraft {
    OfferDraft {
        message: Default::default(),
        files,
        keep_secs: None,
        secret: false,
    }
}

/// The ed25519 keys an envelope is sealed to (`contacts-v1.md` §6.2).
fn recipients_in(envelope: &[u8]) -> Vec<[u8; 32]> {
    let n = usize::from(envelope[56]);
    (0..n)
        .map(|i| {
            let at = 57 + 136 * i;
            envelope[at..at + 32].try_into().unwrap()
        })
        .collect()
}

pub(super) fn staged_files(e: &Arc<Engine>) -> Vec<String> {
    match std::fs::read_dir(e.store.file_path("outbox")) {
        Ok(d) => d
            .flatten()
            .map(|f| f.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("offer_"))
            .collect(),
        Err(_) => Vec::new(),
    }
}

pub(super) fn hub_of(p: &Person) -> Arc<ContactHub> {
    p.relay.with(|s| s.contact_hub()).unwrap()
}

fn state_of(e: &Arc<Engine>, offer_id: &str) -> OfferState {
    e.outgoing_offer(offer_id).unwrap().state
}

fn offers_of(e: &Arc<Engine>) -> Vec<OutgoingOfferView> {
    e.list_outgoing_offers(None).unwrap()
}

/// Léa's device `dev` opens the offer `offer_id` of Alex as the recipient would (claim, download,
/// open, decrypt) and returns what it opened with the plaintext of every file, in order.
fn receive(a: &Person, b: &Person, dev: usize, offer_id: &str) -> (OpenedOffer, Vec<Vec<u8>>) {
    let e = b.e(dev);
    let inbox = e.transport.contact_inbox().unwrap();
    let offer = inbox
        .offers
        .iter()
        .find(|o| o.offer_id == offer_id)
        .expect("the offer is in the inbox");
    let alex = parse_uuid(&a.space_id, "alex").unwrap();
    let lea = parse_uuid(&b.space_id, "lea").unwrap();
    // What Léa trusts of Alex: read on her first device (a device that joined later has not synced
    // the link, and the link does not depend on the device that opens).
    let first = b.e(0);
    let lsk = first.active().unwrap().lsk.clone();
    let link = first
        .store
        .read(|db| db.contact_link(&lsk, &alex))
        .unwrap()
        .unwrap();
    let set: AcceptedSet = match first
        .store
        .read(|db| db.link_trust(&alex))
        .unwrap()
        .unwrap()
    {
        LinkTrust::Active(s) => s,
        LinkTrust::Suspended { .. } => panic!("suspended"),
    };
    // The relay lists the blobs by id; the sender gave the files ids in that order, so the list is the
    // one the signature binds.
    let sizes: Vec<u64> = offer.blobs.iter().map(|b| b.size).collect();
    let opened = open_offer(
        &offer.envelope,
        &sizes,
        &OfferLink::new(alex, lea, link.peer_anchor, link.own_anchor, &set),
        &b.nodes[dev].keys(),
        u64::try_from(b.clock.now_ms()).unwrap(),
        &Ledger::new(),
    )
    .unwrap();
    e.transport.contact_claim(offer_id).unwrap();
    let mut plain = Vec::new();
    for (i, f) in opened.manifest.files.iter().enumerate() {
        let blob_id = format_uuid(&f.blob_id);
        let blob = offer.blobs.iter().find(|b| b.blob_id == blob_id).unwrap();
        let data = e
            .transport
            .contact_download(offer_id, &blob.blob_id, 0, blob.size)
            .unwrap();
        let dec = opened.chunk_decryptor(u32::try_from(i).unwrap()).unwrap();
        let mut out = dec.update(&data).unwrap();
        dec.finalize().unwrap();
        out.truncate(usize::try_from(f.size).unwrap());
        plain.push(out);
    }
    e.transport.contact_release(offer_id).unwrap();
    (opened, plain)
}

/// The message of an offer as Léa's device `dev` reads it: its blob, fetched without a claim, decrypted
/// and read (`contacts-v1.md` §6.6). An offer without a message has an empty one.
fn message_of(
    b: &Person,
    dev: usize,
    offer_id: &str,
    opened: &OpenedOffer,
) -> crate::contacts::OfferMessage {
    let Some((blob_id, size)) = opened.message_blob() else {
        return Default::default();
    };
    let data = b
        .e(dev)
        .transport
        .contact_download(offer_id, &format_uuid(&blob_id), 0, size)
        .unwrap();
    let dec = opened.message_decryptor().unwrap().unwrap();
    let plain = dec.update(&data).unwrap();
    dec.finalize().unwrap();
    crate::contacts::decode_message(&plain).unwrap()
}

/// A sealed copy of what Léa's device could do next: it posts an item and commits the offer.
fn accept(b: &Person, dev: usize, offer_id: &str) {
    let e = b.e(dev);
    e.transport.contact_claim(offer_id).unwrap();
    let item = e
        .enqueue(OutgoingDraft {
            id: None,
            title: None,
            text: Some(DraftText {
                plain: "received".into(),
                html: None,
                markdown: None,
                source_format: SourceFormat::Plain,
            }),
            url: None,
            attachments: Vec::new(),
            secret: false,
            expires_at_ms: None,
            read_policy: ReadPolicy::UntilExpiry,
        })
        .unwrap();
    e.dispatch(&item).unwrap();
    e.transport.contact_commit(offer_id, &item).unwrap();
}

pub(super) fn link_with_fresh_state() -> (Arc<TestClock>, Person, Person) {
    let (clock, a, b) = world(1, 1);
    link_up(a.e(0), b.e(0));
    (clock, a, b)
}

// ---------------------------------------------------------------------------------------------
// The happy path
// ---------------------------------------------------------------------------------------------

#[test]
fn files_are_uploaded_then_posted_sealed_to_the_capable_devices_only() {
    // Léa has three devices. Her third joins after the link: trusted at once, nothing to confirm.
    let (clock, a, mut b) = world(1, 2);
    link_up(a.e(0), b.e(0));
    let third = b.add_device();
    b.e(0).publish_device_set().unwrap();
    a.e(0).refresh_contact_devices(&b.space_id).unwrap();
    b.e(third).publish_device_set().unwrap();
    let v = a.e(0).refresh_contact_devices(&b.space_id).unwrap();
    assert_eq!(v.devices.len(), 3, "the third is listed");
    assert!(v.devices.iter().all(|d| d.confirmed), "and trusted at once");
    let capable = |v: &ContactView| v.devices.iter().filter(|d| d.contact_capable).count();
    assert_eq!(
        capable(&v),
        2,
        "Léa's first device and her third can receive"
    );

    let dir = tempfile::tempdir().unwrap();
    let report = bytes(2_600_000, 1);
    let note = bytes(77, 2);
    let e = a.e(0);
    let id = e
        .send_offer(
            &b.space_id,
            OfferDraft {
                message: Default::default(),
                files: vec![
                    file(dir.path(), "report.pdf", &report),
                    file(dir.path(), "note.txt", &note),
                ],
                keep_secs: Some(3600),
                secret: false,
            },
        )
        .unwrap();

    let view = e.outgoing_offer(&id).unwrap();
    assert_eq!(view.state, OfferState::Pending);
    assert_eq!(view.n_files, 2);
    assert_eq!(view.total_bytes, (report.len() + note.len()) as u64);
    assert_eq!(view.names, vec!["report.pdf", "note.txt"]);
    assert_eq!(view.sizes, vec![report.len() as u64, note.len() as u64]);
    assert_eq!(view.peer_space_id, b.space_id);
    assert!(view.withdrawable);
    assert!(
        view.expires_at_ms > view.created_at_ms,
        "the relay's expiry is kept"
    );
    assert!(
        staged_files(e).is_empty(),
        "the staged files are dropped once posted"
    );
    let lsk = e.active().unwrap().lsk.clone();
    let offer_id = parse_uuid(&id, "offer").unwrap();
    // Nothing but the empty mark that this device made it: no key, no envelope.
    let kept = e
        .store
        .read(|db| db.outgoing_staging(&lsk, &offer_id))
        .unwrap()
        .unwrap();
    assert!(
        kept.files.is_empty() && kept.envelope.is_none(),
        "the keys are dropped once posted"
    );

    let hub = hub_of(&a);
    assert_eq!(hub.offer_state(&b.space_id, &id), Some("pending"));
    assert_eq!(hub.blob_count(&b.space_id), 2);
    let envelope = hub.envelope_of(&b.space_id, &id).unwrap();
    // The header: sealed to the capable devices, the new third included (not to the device that is
    // not capable).
    assert_eq!(&envelope[..4], b"TOFR");
    let mut want = vec![b.nodes[0].ed(), b.nodes[third].ed()];
    want.sort_unstable();
    assert_eq!(recipients_in(&envelope), want);
    // The payload is padded to a multiple of 256.
    assert_eq!((envelope.len() - 57 - 2 * 136 - 24 - 16) % 256, 0);
    assert!(envelope.len() <= crate::contacts::OFFER_ENVELOPE_MAX);

    // Léa's device opens it and gets exactly the files and the suggestion.
    let (opened, plain) = receive(&a, &b, 0, &id);
    assert_eq!(opened.manifest.keep_secs, Some(3600));
    assert_eq!(plain, vec![report.clone(), note.clone()]);
    assert_eq!(
        opened.blob_sizes,
        vec![
            crate::format::encrypted_attachment_len(report.len() as u64),
            crate::format::encrypted_attachment_len(note.len() as u64)
        ]
    );
    assert!(opened.sender_confirmed);

    // The next offer goes to the same devices, and the third opens it.
    clock.advance(1_000);
    let id2 = e
        .send_offer(
            &b.space_id,
            draft(vec![file(dir.path(), "again.txt", b"again")]),
        )
        .unwrap();
    let env2 = hub.envelope_of(&b.space_id, &id2).unwrap();
    assert_eq!(recipients_in(&env2), want);
    let (_, plain) = receive(&a, &b, third, &id2);
    assert_eq!(plain, vec![b"again".to_vec()]);
    // The contact was used now (recents).
    assert!(e.contact(&b.space_id).unwrap().last_used_ms.is_some());
    // Newest first.
    let ids: Vec<String> = offers_of(e).into_iter().map(|o| o.offer_id).collect();
    assert_eq!(ids, vec![id2, id]);
}

#[test]
fn an_item_of_the_feed_is_forwarded_chunk_by_chunk_and_arrives_intact() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    // Not a padded length: the copy in the feed is longer than the file (format-v1 §6.7).
    let content = bytes(200_001, 9);
    let e = a.e(0);
    let item = e
        .enqueue(OutgoingDraft {
            id: None,
            title: None,
            text: None,
            url: None,
            attachments: vec![file(dir.path(), "invoice.pdf", &content)],
            secret: false,
            expires_at_ms: None,
            read_policy: ReadPolicy::UntilExpiry,
        })
        .unwrap();
    let id = e.send_item_to_contact(&b.space_id, &item).unwrap();
    assert_eq!(state_of(e, &id), OfferState::Pending);
    let (opened, plain) = receive(&a, &b, 0, &id);
    // An offer is not padded: its length is checked against the manifest.
    let exact = crate::format::encrypted_attachment_len(content.len() as u64);
    assert_eq!(opened.blob_sizes, vec![exact]);
    assert_eq!(plain, vec![content]);
    // The offer carries the file name only: no title, no text (§6.6).
    assert_eq!(opened.manifest.files[0].name, "invoice.pdf");
    assert!(staged_files(e).is_empty());
    // The item itself is untouched.
    assert!(e.get_item(&item).unwrap().is_some());
}

// ---------------------------------------------------------------------------------------------
// What the core refuses
// ---------------------------------------------------------------------------------------------

pub(super) fn hidden_item(
    e: &Arc<Engine>,
    dir: &Path,
    title: Option<&str>,
    policy: ReadPolicy,
) -> String {
    e.enqueue(OutgoingDraft {
        id: None,
        title: title.map(str::to_owned),
        text: None,
        url: None,
        attachments: vec![file(dir, "secret.txt", b"never")],
        secret: true,
        expires_at_ms: None,
        read_policy: policy,
    })
    .unwrap()
}

pub(super) fn no_relay_trace(a: &Person) {
    for method in [
        "contact_blob_status",
        "contact_create_blob",
        "contact_put_blob_part",
        "contact_post_offer",
    ] {
        assert_eq!(a.relay.count(method), 0, "{method}");
    }
    assert!(hub_of(a).blob_count(&a.space_id) == 0);
}

#[test]
fn a_hidden_draft_is_refused_by_the_core_before_anything_is_read_or_sent() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    let mut d = draft(vec![file(dir.path(), "x.txt", b"x")]);
    d.secret = true;
    assert_eq!(
        code_of(e.send_offer(&b.space_id, d.clone())),
        "secret_not_allowed"
    );
    // Even for a contact that does not exist, and even when the file is not there.
    d.files[0].path = "/nowhere".into();
    assert_eq!(
        code_of(e.send_offer(&new_space_id().unwrap(), d)),
        "secret_not_allowed"
    );
    no_relay_trace(&a);
    assert!(offers_of(e).is_empty());
    assert!(staged_files(e).is_empty());
}

#[test]
fn a_hidden_item_is_never_forwarded_whatever_its_title() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    for (title, policy) in [
        (Some("Bank code"), ReadPolicy::UntilExpiry),
        // A hidden item with no title at all.
        (None, ReadPolicy::UntilExpiry),
        (None, ReadPolicy::AfterFirstRead),
    ] {
        let item = hidden_item(e, dir.path(), title, policy);
        assert_eq!(
            code_of(e.send_item_to_contact(&b.space_id, &item)),
            "secret_not_allowed"
        );
    }
    // Hidden with a text too: the secret rule comes first.
    let with_text = e
        .enqueue(OutgoingDraft {
            id: None,
            title: None,
            text: Some(DraftText {
                plain: "123456".into(),
                html: None,
                markdown: None,
                source_format: SourceFormat::Plain,
            }),
            url: None,
            attachments: Vec::new(),
            secret: true,
            expires_at_ms: None,
            read_policy: ReadPolicy::UntilExpiry,
        })
        .unwrap();
    assert_eq!(
        code_of(e.send_item_to_contact(&b.space_id, &with_text)),
        "secret_not_allowed"
    );
    // A read policy "after reading" is for hidden items only: refused even without the flag.
    let plain_after_read = e
        .enqueue(OutgoingDraft {
            id: None,
            title: None,
            text: None,
            url: None,
            attachments: vec![file(dir.path(), "once.txt", b"once")],
            secret: false,
            expires_at_ms: None,
            read_policy: ReadPolicy::AfterFirstRead,
        })
        .unwrap();
    assert_eq!(
        code_of(e.send_item_to_contact(&b.space_id, &plain_after_read)),
        "secret_not_allowed"
    );
    no_relay_trace(&a);
    assert!(offers_of(e).is_empty());
    assert!(staged_files(e).is_empty());
}

#[test]
fn a_sibling_shows_the_title_of_a_message_sent_alone() {
    let (_clock, a, b) = world(2, 1);
    link_up(a.e(0), b.e(0));
    let message = crate::contacts::OfferMessage::from_shown(
        Some("Pour toi".into()),
        Some("à demain".into()),
        false,
        None,
    );
    let mut d = draft(Vec::new());
    d.message = message;
    let id = a.e(0).send_offer(&b.space_id, d).unwrap();
    let mine = a.e(0).outgoing_offer(&id).unwrap();
    assert_eq!((mine.n_files, mine.title.as_deref()), (0, Some("Pour toi")));
    assert!(mine.has_message);
    // The detail, on the device that sent it.
    assert_eq!(mine.text.as_deref(), Some("à demain"));
    assert!(!mine.markdown && mine.url.is_none() && mine.sizes.is_empty());
    a.e(0).drain_outbox().unwrap();
    a.e(1).sync().unwrap();
    // The record carries no text: the other device knows the title (in place of a first file name).
    let theirs = a.e(1).outgoing_offer(&id).unwrap();
    assert_eq!(theirs.n_files, 0);
    assert!(theirs.names.is_empty());
    assert_eq!(theirs.title.as_deref(), Some("Pour toi"));
    assert!(theirs.text.is_none());
    assert!(
        theirs.has_message,
        "a file-less offer is a message, even known in part"
    );
    assert_eq!(theirs.state, OfferState::Pending);
}

#[test]
fn an_item_goes_to_a_contact_with_its_title_text_and_link() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    let mut item = OutgoingDraft {
        id: None,
        title: Some("Note".into()),
        text: Some(DraftText {
            plain: "a note".into(),
            html: Some("<b>a note</b>".into()),
            markdown: None,
            source_format: SourceFormat::Html,
        }),
        url: None,
        attachments: Vec::new(),
        secret: false,
        expires_at_ms: None,
        read_policy: ReadPolicy::UntilExpiry,
    };
    // A note alone: no file, the plain text (never the HTML flavour).
    let note = e.enqueue(item.clone()).unwrap();
    let id = e.send_item_to_contact(&b.space_id, &note).unwrap();
    let (opened, _) = receive(&a, &b, 0, &id);
    assert!(opened.manifest.files.is_empty());
    let message = message_of(&b, 0, &id, &opened);
    assert_eq!(message.title.as_deref(), Some("Note"));
    assert_eq!(
        message.text,
        Some(crate::contacts::OfferText::plain("a note"))
    );
    // A link.
    item.text = None;
    item.url = Some("https://example.org/".into());
    let link = e.enqueue(item.clone()).unwrap();
    let id = e.send_item_to_contact(&b.space_id, &link).unwrap();
    let (opened, _) = receive(&a, &b, 0, &id);
    assert_eq!(
        message_of(&b, 0, &id, &opened).url.as_deref(),
        Some("https://example.org/")
    );
    // A Markdown text with a file: both go.
    item.url = None;
    item.text = Some(DraftText {
        plain: "# caption".into(),
        html: None,
        markdown: Some("# caption".into()),
        source_format: SourceFormat::Markdown,
    });
    item.attachments = vec![file(dir.path(), "photo.jpg", b"jpg")];
    let both = e.enqueue(item).unwrap();
    let id = e.send_item_to_contact(&b.space_id, &both).unwrap();
    let (opened, plain) = receive(&a, &b, 0, &id);
    assert_eq!(
        message_of(&b, 0, &id, &opened).text,
        Some(crate::contacts::OfferText::markdown("# caption"))
    );
    assert_eq!(plain, vec![b"jpg".to_vec()]);
    assert_eq!(
        code_of(e.send_item_to_contact(&b.space_id, &new_space_id().unwrap())),
        "invalid_input",
        "no such item"
    );
    assert_eq!(
        code_of(e.send_offer(&b.space_id, draft(Vec::new()))),
        "invalid_input",
        "nothing to send"
    );
}

#[test]
fn limits_refuse_before_a_byte_is_encrypted_and_leave_nothing() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    // More than 32 files.
    let many: Vec<DraftAttachment> = (0..33)
        .map(|i| file(dir.path(), &format!("f{i}.txt"), b"x"))
        .collect();
    assert_eq!(
        code_of(e.send_offer(&b.space_id, draft(many))),
        "offer_too_large"
    );
    // A file above 25 MiB (not read: its size is enough).
    let big = dir.path().join("big.bin");
    std::fs::File::create(&big)
        .unwrap()
        .set_len(26 * 1024 * 1024)
        .unwrap();
    let big = DraftAttachment {
        path: big.to_string_lossy().into_owned(),
        name: "big.bin".into(),
        mime: String::new(),
        thumbnail: None,
    };
    assert_eq!(
        code_of(e.send_offer(&b.space_id, draft(vec![big]))),
        "offer_too_large"
    );
    // Names that do not fit the 12 KiB manifest.
    let names: Vec<DraftAttachment> = (0..32)
        .map(|i| {
            let name = format!("{i:02}{}", "n".repeat(240));
            file(dir.path(), &name, b"x")
        })
        .collect();
    assert_eq!(
        code_of(e.send_offer(&b.space_id, draft(names))),
        "offer_too_large"
    );
    // A suggestion out of range.
    let mut d = draft(vec![file(dir.path(), "ok.txt", b"ok")]);
    d.keep_secs = Some(0);
    assert_eq!(
        code_of(e.send_offer(&b.space_id, d.clone())),
        "invalid_input"
    );
    d.keep_secs = Some(2_592_001);
    assert_eq!(code_of(e.send_offer(&b.space_id, d)), "invalid_input");
    no_relay_trace(&a);
    assert!(offers_of(e).is_empty());
    assert!(staged_files(e).is_empty());
}

#[test]
fn no_capable_device_means_no_recipient_and_more_than_twenty_is_refused() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    let peer = parse_uuid(&b.space_id, "peer").unwrap();
    let set = match e.store.read(|db| db.link_trust(&peer)).unwrap().unwrap() {
        LinkTrust::Active(s) => s,
        LinkTrust::Suspended { .. } => panic!(),
    };
    // No device that can receive offers (an older build on each of them).
    let entries: Vec<DeviceSetEntry> = set
        .entries
        .iter()
        .map(|e| DeviceSetEntry {
            ed25519: e.ed25519,
            x25519: e.x25519,
            flags: 0,
        })
        .collect();
    let space = parse_uuid(&b.space_id, "space").unwrap();
    let wire = DeviceSet::sign(&b.nodes[0].keys(), &space, set.n + 1, 1_000, &entries).unwrap();
    let none = AcceptedSet::from_wire(wire.to_bytes()).unwrap();
    assert_eq!(none.recipients().count(), 0);
    e.store
        .tx(|db| db.put_link_trust(&peer, &LinkTrust::Active(none)))
        .unwrap();
    assert_eq!(
        code_of(e.send_offer(&b.space_id, draft(vec![file(dir.path(), "a.txt", b"a")]))),
        "no_confirmed_recipient"
    );
    // 21 capable devices.
    let extra: Vec<[u8; 32]> = (0..20)
        .map(|_| DeviceKeys::generate().unwrap().ed_public())
        .collect();
    let wire = crafted_set(&b, 0, 99, &[0], &extra);
    let big = AcceptedSet::from_wire(&wire).unwrap();
    assert_eq!(big.recipients().count(), 21);
    e.store
        .tx(|db| db.put_link_trust(&peer, &LinkTrust::Active(big)))
        .unwrap();
    assert_eq!(
        code_of(e.send_offer(&b.space_id, draft(vec![file(dir.path(), "a.txt", b"a")]))),
        "too_many_recipient_devices"
    );
    no_relay_trace(&a);
    assert!(offers_of(e).is_empty());
}

// ---------------------------------------------------------------------------------------------
// Not accepted: one answer
// ---------------------------------------------------------------------------------------------

#[test]
fn removed_blocked_and_unknown_links_all_read_not_accepted() {
    let dir = tempfile::tempdir().unwrap();
    let send = |a: &Person, peer: &str| {
        a.e(0)
            .send_offer(peer, draft(vec![file(dir.path(), "a.txt", b"a")]))
    };
    // Léa removed Alex.
    let (_c, a, b) = link_with_fresh_state();
    b.e(0).remove_contact(&a.space_id).unwrap();
    assert_eq!(code_of(send(&a, &b.space_id)), "not_accepted");
    assert!(offers_of(a.e(0)).is_empty(), "nothing is left behind");
    assert!(staged_files(a.e(0)).is_empty());
    assert_eq!(hub_of(&a).blob_count(&b.space_id), 0);
    // Léa blocked Alex.
    let (_c, a, b) = link_with_fresh_state();
    b.e(0).block_contact(&a.space_id).unwrap();
    assert_eq!(code_of(send(&a, &b.space_id)), "not_accepted");
    assert!(offers_of(a.e(0)).is_empty());
    // Alex removed Léa himself.
    let (_c, a, b) = link_with_fresh_state();
    a.e(0).remove_contact(&b.space_id).unwrap();
    assert_eq!(code_of(send(&a, &b.space_id)), "not_accepted");
    // Alex blocked Léa.
    let (_c, a, b) = link_with_fresh_state();
    a.e(0).block_contact(&b.space_id).unwrap();
    assert_eq!(code_of(send(&a, &b.space_id)), "not_accepted");
    // A space Alex never linked to.
    let (_c, a, _b) = link_with_fresh_state();
    assert_eq!(code_of(send(&a, &new_space_id().unwrap())), "not_accepted");
}

#[test]
fn a_404_of_the_status_reads_not_accepted_whatever_the_reason() {
    let dir = tempfile::tempdir().unwrap();
    for how in ["removed", "blocked"] {
        let (_c, a, b) = link_with_fresh_state();
        let e = a.e(0);
        let id = e
            .send_offer(&b.space_id, draft(vec![file(dir.path(), "a.txt", b"a")]))
            .unwrap();
        assert_eq!(state_of(e, &id), OfferState::Pending);
        match how {
            "removed" => b.e(0).remove_contact(&a.space_id).unwrap(),
            _ => b.e(0).block_contact(&a.space_id).unwrap(),
        }
        e.refresh_outgoing_offers().unwrap();
        assert_eq!(state_of(e, &id), OfferState::NotAccepted, "{how}");
        assert!(!e.outgoing_offer(&id).unwrap().withdrawable);
        assert_eq!(code_of(e.withdraw_offer(&id)), "offer_closed");
    }
    // Léa refused it: the same state, with no word on why.
    let (_c, a, b) = link_with_fresh_state();
    let e = a.e(0);
    let id = e
        .send_offer(&b.space_id, draft(vec![file(dir.path(), "a.txt", b"a")]))
        .unwrap();
    b.e(0).transport.contact_refuse(&id).unwrap();
    e.refresh_outgoing_offers().unwrap();
    assert_eq!(state_of(e, &id), OfferState::NotAccepted);
}

#[test]
fn a_recipient_with_no_capable_device_is_refused_at_once() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    // Léa's only device stops announcing that it can receive, and says so at the relay. Alex has
    // not read the new statement: his own trust still lists the device as capable.
    b.e(0).set_offers_capable(false);
    b.e(0).publish_device_set().unwrap();
    assert_eq!(
        code_of(e.send_offer(&b.space_id, draft(vec![file(dir.path(), "a.txt", b"a")]))),
        "recipient_not_capable"
    );
    assert!(offers_of(e).is_empty());
    assert!(staged_files(e).is_empty());
    assert_eq!(
        a.relay.count("contact_post_offer"),
        0,
        "refused at the reservation"
    );
    // Once Alex reads the statement he does not even try.
    e.refresh_contact_devices(&b.space_id).unwrap();
    assert_eq!(
        code_of(e.send_offer(&b.space_id, draft(vec![file(dir.path(), "a.txt", b"a")]))),
        "no_confirmed_recipient"
    );
}

#[test]
fn the_pending_cap_and_the_inbox_budget_are_typed_errors_that_leave_nothing() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    let hub = hub_of(&a);
    hub.set_limits(|l| l.max_pending_offers = 1);
    e.send_offer(
        &b.space_id,
        draft(vec![file(dir.path(), "one.txt", b"one")]),
    )
    .unwrap();
    assert_eq!(
        code_of(e.send_offer(
            &b.space_id,
            draft(vec![file(dir.path(), "two.txt", b"two")])
        )),
        "offer_limit"
    );
    assert_eq!(offers_of(e).len(), 1);
    assert_eq!(
        hub.blob_count(&b.space_id),
        1,
        "the reservation of the refused offer is given back"
    );
    assert!(staged_files(e).is_empty());
    hub.set_limits(|l| {
        l.max_pending_offers = 5;
        l.unattached_bytes = 100;
    });
    assert_eq!(
        code_of(e.send_offer(
            &b.space_id,
            draft(vec![file(dir.path(), "big.bin", &bytes(1000, 3))])
        )),
        "inbox_full"
    );
    assert_eq!(offers_of(e).len(), 1);
    assert!(staged_files(e).is_empty());
}

// ---------------------------------------------------------------------------------------------
// Withdrawing and the answers
// ---------------------------------------------------------------------------------------------

#[test]
fn an_offer_is_withdrawn_before_a_claim_and_too_late_after_one() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    let hub = hub_of(&a);
    let id = e
        .send_offer(&b.space_id, draft(vec![file(dir.path(), "a.txt", b"a")]))
        .unwrap();
    // Léa's device is accepting it: "too late, being accepted".
    b.e(0).transport.contact_claim(&id).unwrap();
    assert_eq!(code_of(e.withdraw_offer(&id)), "offer_claimed");
    assert_eq!(state_of(e, &id), OfferState::Pending);
    assert_eq!(hub.offer_state(&b.space_id, &id), Some("claimed"));
    // She let go: the offer is withdrawn now.
    b.e(0).transport.contact_release(&id).unwrap();
    e.withdraw_offer(&id).unwrap();
    assert_eq!(state_of(e, &id), OfferState::Withdrawn);
    assert_eq!(hub.offer_state(&b.space_id, &id), Some("withdrawn"));
    // Again is harmless; the recipient's side has nothing of it any more.
    e.withdraw_offer(&id).unwrap();
    assert!(b
        .e(0)
        .transport
        .contact_inbox()
        .unwrap()
        .offers
        .iter()
        .all(|o| o.offer_id != id));
    assert_eq!(
        code_of(e.withdraw_offer(&format_uuid(&[7; 16]))),
        "offer_not_found"
    );
}

#[test]
fn an_accepted_offer_reads_accepted_and_cannot_be_withdrawn() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    let id = e
        .send_offer(&b.space_id, draft(vec![file(dir.path(), "a.txt", b"a")]))
        .unwrap();
    e.refresh_outgoing_offers().unwrap();
    assert_eq!(state_of(e, &id), OfferState::Pending, "still waiting");
    accept(&b, 0, &id);
    // A withdrawal that arrives after the receipt: "already received", and the state follows.
    assert_eq!(code_of(e.withdraw_offer(&id)), "offer_closed");
    assert_eq!(state_of(e, &id), OfferState::Accepted);
    assert_eq!(
        a.e(0)
            .transport
            .contact_offer_status(&b.space_id, &id)
            .unwrap()
            .state,
        SentOfferState::Accepted
    );
}

#[test]
fn the_status_is_read_again_after_a_sync_and_its_record_reaches_the_other_device() {
    let (clock, a, b) = {
        let (clock, a, b) = world(2, 1);
        link_up(a.e(0), b.e(0));
        (clock, a, b)
    };
    let dir = tempfile::tempdir().unwrap();
    let (d0, d1) = (a.e(0), a.e(1));
    let id = d0
        .send_offer(
            &b.space_id,
            draft(vec![
                file(dir.path(), "first.txt", b"abc"),
                file(dir.path(), "second.txt", b"defgh"),
            ]),
        )
        .unwrap();
    // The other device of Alex sees it, with what a record carries, and can withdraw it.
    d0.sync().unwrap();
    d1.sync().unwrap();
    let seen = d1.outgoing_offer(&id).unwrap();
    assert_eq!(seen.state, OfferState::Pending);
    assert_eq!(seen.n_files, 2);
    assert_eq!(seen.total_bytes, 8);
    assert_eq!(seen.names[0], "first.txt");
    assert_eq!(seen.peer_space_id, b.space_id);
    assert!(seen.withdrawable);
    // Léa accepts. The next sync of the sending device (30 s on) reads it and tells the other.
    accept(&b, 0, &id);
    clock.advance(31_000);
    d0.sync().unwrap();
    assert_eq!(state_of(d0, &id), OfferState::Accepted);
    d1.sync().unwrap();
    assert_eq!(state_of(d1, &id), OfferState::Accepted);

    // A second offer, withdrawn from the other device.
    let id2 = d0
        .send_offer(
            &b.space_id,
            draft(vec![file(dir.path(), "third.txt", b"x")]),
        )
        .unwrap();
    d0.sync().unwrap();
    d1.sync().unwrap();
    d1.withdraw_offer(&id2).unwrap();
    assert_eq!(hub_of(&a).offer_state(&b.space_id, &id2), Some("withdrawn"));
    d1.sync().unwrap();
    d0.sync().unwrap();
    assert_eq!(state_of(d0, &id2), OfferState::Withdrawn);
}

#[test]
fn the_suggested_keep_time_never_makes_the_sender_delete_anything() {
    let (clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    let mut d = draft(vec![file(dir.path(), "a.txt", b"keep me")]);
    d.keep_secs = Some(60);
    let id = e.send_offer(&b.space_id, d).unwrap();
    let before = [
        "contact_withdraw_offer",
        "contact_delete_blob",
        "post_tombstone",
        "post_attachment_tombstone",
    ]
    .map(|m| a.relay.count(m));
    clock.advance(3 * 86_400_000);
    e.sync().unwrap();
    b.e(0).sync().unwrap();
    let after = [
        "contact_withdraw_offer",
        "contact_delete_blob",
        "post_tombstone",
        "post_attachment_tombstone",
    ]
    .map(|m| a.relay.count(m));
    assert_eq!(
        before, after,
        "nothing was withdrawn, deleted or tombstoned"
    );
    assert_eq!(state_of(e, &id), OfferState::Pending);
    assert_eq!(hub_of(&a).offer_state(&b.space_id, &id), Some("pending"));
    // The suggestion is only in the manifest, and the recipient's copy is not Alex's to touch.
    let (opened, plain) = receive(&a, &b, 0, &id);
    assert_eq!(opened.manifest.keep_secs, Some(60));
    assert_eq!(plain, vec![b"keep me".to_vec()]);
}

// ---------------------------------------------------------------------------------------------
// The upload: resumed, idempotent
// ---------------------------------------------------------------------------------------------

/// A device that starts again on the same database, with a new transport (the app was killed).
pub(super) fn restart(p: &mut Person, i: usize) {
    let dir = p.nodes[i]._dir.path().to_owned();
    let store = Store::open(&dir.join("tomi.db"), &dir.join("files"), &[9u8; 32]).unwrap();
    let engine = Engine::open(
        EngineConfig {
            platform: "android".into(),
            ..EngineConfig::default()
        },
        store,
        p.relay.transport(),
        p.clock.clone(),
    )
    .unwrap();
    engine.set_offers_capable(true);
    p.nodes[i].engine = Arc::new(engine);
}

#[test]
fn an_upload_cut_in_the_middle_goes_on_from_the_relays_offset_after_a_restart() {
    let (_clock, mut a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let content = bytes(2_600_000, 5);
    let small = bytes(300, 6);
    let hub = hub_of(&a);
    // The second part of the first file never arrives: the network drops.
    a.relay.fail_next_after(
        "contact_put_blob_part",
        1,
        RelayError::Network("connection lost".into()),
    );
    let id = a
        .e(0)
        .send_offer(
            &b.space_id,
            draft(vec![
                file(dir.path(), "big.bin", &content),
                file(dir.path(), "small.txt", &small),
            ]),
        )
        .unwrap();
    // The call returned the id: the offer is uploading, its files are staged, the relay has one part.
    assert_eq!(state_of(a.e(0), &id), OfferState::Uploading);
    assert!(a.e(0).outgoing_offer(&id).unwrap().withdrawable);
    assert_eq!(staged_files(a.e(0)).len(), 2);
    assert_eq!(
        hub.offer_state(&b.space_id, &id),
        None,
        "nobody was asked yet"
    );
    assert_eq!(a.relay.count("contact_put_blob_part"), 2);
    assert_eq!(a.relay.count("contact_post_offer"), 0);
    assert!(b.e(0).transport.contact_inbox().unwrap().offers.is_empty());

    // Killed and started again: a new engine on the same files.
    restart(&mut a, 0);
    assert_eq!(state_of(a.e(0), &id), OfferState::Uploading);
    let parts_before = a.relay.count("contact_put_blob_part");
    a.e(0).sync().unwrap();
    assert_eq!(state_of(a.e(0), &id), OfferState::Pending);
    // 2.6 MB in parts of 1 MiB is 3 parts; one was there, two came now, then the small file.
    assert_eq!(a.relay.count("contact_put_blob_part") - parts_before, 3);
    assert_eq!(hub.offer_state(&b.space_id, &id), Some("pending"));
    assert!(staged_files(a.e(0)).is_empty());
    let (_, plain) = receive(&a, &b, 0, &id);
    assert_eq!(
        plain,
        vec![content, small],
        "the bytes are the ones of the files, whole"
    );
}

#[test]
fn the_blob_of_a_message_is_staged_and_resumed_after_a_restart_like_a_file() {
    let (_clock, mut a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let hub = hub_of(&a);
    // The file goes up; the message's blob, after it, is cut.
    a.relay.fail_next_after(
        "contact_put_blob_part",
        1,
        RelayError::Network("connection lost".into()),
    );
    let mut d = draft(vec![file(dir.path(), "a.txt", b"a")]);
    d.message = crate::contacts::OfferMessage::from_shown(
        Some("Pour toi".into()),
        Some("à demain".into()),
        false,
        None,
    );
    let id = a.e(0).send_offer(&b.space_id, d).unwrap();
    assert_eq!(state_of(a.e(0), &id), OfferState::Uploading);
    // Two staged blobs: the file and the message, encrypted (never the text in the clear).
    let staged = staged_files(a.e(0));
    assert_eq!(staged.len(), 2);
    let outbox = a.e(0).store.file_path("outbox");
    for name in &staged {
        let data = std::fs::read(outbox.join(name)).unwrap();
        let clear = "à demain".as_bytes();
        assert!(!data.windows(clear.len()).any(|w| w == clear));
    }
    // What the sender shows is files only, with the message beside them.
    let view = a.e(0).outgoing_offer(&id).unwrap();
    assert_eq!(view.names, vec!["a.txt"]);
    assert_eq!(view.sizes, vec![1]);
    assert_eq!(view.title.as_deref(), Some("Pour toi"));

    restart(&mut a, 0);
    a.e(0).sync().unwrap();
    assert_eq!(state_of(a.e(0), &id), OfferState::Pending);
    assert!(staged_files(a.e(0)).is_empty());
    assert_eq!(hub.offer_state(&b.space_id, &id), Some("pending"));
    let (opened, plain) = receive(&a, &b, 0, &id);
    assert_eq!(plain, vec![b"a".to_vec()]);
    let m = message_of(&b, 0, &id, &opened);
    assert_eq!(m.title.as_deref(), Some("Pour toi"));
    assert_eq!(m.shown_text().0.as_deref(), Some("à demain"));
}

#[test]
fn a_post_whose_answer_was_lost_is_repeated_byte_for_byte() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    let hub = hub_of(&a);
    a.relay.lose_next_response("contact_post_offer");
    let id = e
        .send_offer(
            &b.space_id,
            draft(vec![file(dir.path(), "a.txt", b"payload")]),
        )
        .unwrap();
    // The relay has it; Alex does not know.
    assert_eq!(state_of(e, &id), OfferState::Uploading);
    assert_eq!(hub.offer_state(&b.space_id, &id), Some("pending"));
    let first = hub.envelope_of(&b.space_id, &id).unwrap();
    // The same offer id and envelope again: the relay answers with the original (idempotent).
    e.resume_outgoing_offers().unwrap();
    assert_eq!(state_of(e, &id), OfferState::Pending);
    assert_eq!(a.relay.count("contact_post_offer"), 2);
    assert_eq!(hub.envelope_of(&b.space_id, &id).unwrap(), first);
    assert_eq!(b.e(0).transport.contact_inbox().unwrap().offers.len(), 1);
    // And at the transport: the same body twice is a replay, another envelope is a conflict.
    let post = PostOffer {
        offer_id: id.clone(),
        envelope: first,
        blob_ids: e
            .store
            .read(|db| {
                let lsk = e.active().unwrap().lsk.clone();
                db.outgoing_offer(&lsk, &parse_uuid(&id, "id").unwrap())
            })
            .unwrap()
            .unwrap()
            .blobs
            .iter()
            .map(|b| b.blob_id.clone())
            .collect(),
        message_blob_id: None,
    };
    let again = e.transport.contact_post_offer(&b.space_id, &post).unwrap();
    assert!(again.replayed);
    assert_eq!(a.relay.count("contact_post_offer"), 3);
    // Idempotent for the files too: the last part of a file whose answer was lost.
    let dir2 = tempfile::tempdir().unwrap();
    a.relay.lose_next_response("contact_put_blob_part");
    let id2 = e
        .send_offer(
            &b.space_id,
            draft(vec![file(dir2.path(), "b.txt", b"second")]),
        )
        .unwrap();
    assert_eq!(state_of(e, &id2), OfferState::Uploading);
    e.resume_outgoing_offers().unwrap();
    assert_eq!(state_of(e, &id2), OfferState::Pending);
    let (_, plain) = receive(&a, &b, 0, &id2);
    assert_eq!(plain, vec![b"second".to_vec()]);
}

#[test]
fn an_envelope_sealed_to_a_device_the_contact_no_longer_lists_is_sealed_again() {
    // Léa has two capable devices; she drops the second from her set while Alex still trusts it.
    let (_clock, a, b) = world(1, 2);
    b.e(1).publish_device_set().unwrap();
    b.e(0).publish_device_set().unwrap();
    link_up(a.e(0), b.e(0));
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    let v = e.contact(&b.space_id).unwrap();
    assert_eq!(
        v.devices
            .iter()
            .filter(|d| d.confirmed && d.contact_capable)
            .count(),
        2
    );
    let n = own_set(b.e(0)).n;
    put_set(&b, 0, n + 1, u64::try_from(T0).unwrap(), &[0]);
    let id = e
        .send_offer(&b.space_id, draft(vec![file(dir.path(), "a.txt", b"a")]))
        .unwrap();
    assert_eq!(state_of(e, &id), OfferState::Pending);
    assert_eq!(
        a.relay.count("contact_post_offer"),
        2,
        "the first was refused: stale"
    );
    let envelope = hub_of(&a).envelope_of(&b.space_id, &id).unwrap();
    assert_eq!(recipients_in(&envelope), vec![b.nodes[0].ed()]);
    receive(&a, &b, 0, &id);
}

#[test]
fn an_offer_the_relay_refuses_after_a_restart_ends_as_not_accepted_and_leaves_no_file() {
    let (clock, mut a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    a.relay.fail_next(
        "contact_put_blob_part",
        RelayError::Network("connection lost".into()),
    );
    let id = a
        .e(0)
        .send_offer(&b.space_id, draft(vec![file(dir.path(), "a.txt", b"a")]))
        .unwrap();
    assert_eq!(state_of(a.e(0), &id), OfferState::Uploading);
    // A staged file nobody owns (a crash between the staging and the row).
    let orphan = a
        .e(0)
        .store
        .file_path(&format!("outbox/offer_{}_0.enc", "ab".repeat(16)));
    std::fs::write(&orphan, b"ciphertext").unwrap();
    // Léa removes Alex meanwhile.
    b.e(0).remove_contact(&a.space_id).unwrap();
    restart(&mut a, 0);
    a.e(0).sync().unwrap();
    assert_eq!(state_of(a.e(0), &id), OfferState::NotAccepted);
    assert!(
        staged_files(a.e(0)).is_empty(),
        "the staged files and the orphan are gone"
    );
    let lsk = a.e(0).active().unwrap().lsk.clone();
    let kept = a
        .e(0)
        .store
        .read(|db| db.outgoing_staging(&lsk, &parse_uuid(&id, "id").unwrap()))
        .unwrap()
        .unwrap();
    assert!(
        kept.files.is_empty() && kept.envelope.is_none(),
        "no key is kept"
    );
    let _ = clock;
}

#[test]
fn an_upload_that_took_more_than_a_day_is_given_up() {
    let (clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    a.relay.fail_next(
        "contact_put_blob_part",
        RelayError::Network("connection lost".into()),
    );
    let e = a.e(0);
    let id = e
        .send_offer(&b.space_id, draft(vec![file(dir.path(), "a.txt", b"a")]))
        .unwrap();
    clock.advance(25 * 3_600_000);
    e.resume_outgoing_offers().unwrap();
    assert_eq!(state_of(e, &id), OfferState::Failed);
    assert!(staged_files(e).is_empty());
    assert_eq!(code_of(e.withdraw_offer(&id)), "offer_closed");
}

#[test]
fn cancelling_an_upload_gives_the_reservations_back() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    a.relay.fail_next(
        "contact_put_blob_part",
        RelayError::Network("connection lost".into()),
    );
    let e = a.e(0);
    let id = e
        .send_offer(&b.space_id, draft(vec![file(dir.path(), "a.txt", b"a")]))
        .unwrap();
    assert_eq!(hub_of(&a).blob_count(&b.space_id), 1);
    e.withdraw_offer(&id).unwrap();
    assert_eq!(state_of(e, &id), OfferState::Withdrawn);
    assert_eq!(hub_of(&a).blob_count(&b.space_id), 0);
    assert!(staged_files(e).is_empty());
    // Nothing goes on afterwards.
    e.resume_outgoing_offers().unwrap();
    assert_eq!(a.relay.count("contact_post_offer"), 0);
}

#[test]
fn removing_the_contact_cancels_an_upload_in_progress() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    a.relay.fail_next(
        "contact_put_blob_part",
        RelayError::Network("connection lost".into()),
    );
    let e = a.e(0);
    let id = e
        .send_offer(&b.space_id, draft(vec![file(dir.path(), "a.txt", b"a")]))
        .unwrap();
    e.remove_contact(&b.space_id).unwrap();
    assert_eq!(state_of(e, &id), OfferState::Withdrawn);
    e.sync().unwrap();
    assert!(staged_files(e).is_empty(), "swept");
    assert_eq!(a.relay.count("contact_post_offer"), 0);
}

// ---------------------------------------------------------------------------------------------
// A relay without contacts
// ---------------------------------------------------------------------------------------------

#[test]
fn a_relay_without_contacts_refuses_every_offer_call_and_sync_does_nothing_more() {
    let clock = TestClock::new(T0);
    let a = Person::new(&clock, None, 1);
    let e = a.e(0);
    e.sync().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let peer = new_space_id().unwrap();
    let d = draft(vec![file(dir.path(), "a.txt", b"a")]);
    assert_eq!(
        code_of(e.send_offer(&peer, d.clone())),
        "contacts_unavailable"
    );
    assert_eq!(
        code_of(e.list_outgoing_offers(None)),
        "contacts_unavailable"
    );
    assert_eq!(code_of(e.outgoing_offer(&peer)), "contacts_unavailable");
    assert_eq!(code_of(e.withdraw_offer(&peer)), "contacts_unavailable");
    assert_eq!(code_of(e.resume_outgoing_offers()), "contacts_unavailable");
    assert_eq!(code_of(e.refresh_outgoing_offers()), "contacts_unavailable");
    let item = e
        .enqueue(OutgoingDraft {
            id: None,
            title: None,
            text: None,
            url: None,
            attachments: vec![file(dir.path(), "b.txt", b"b")],
            secret: false,
            expires_at_ms: None,
            read_policy: ReadPolicy::UntilExpiry,
        })
        .unwrap();
    assert_eq!(
        code_of(e.send_item_to_contact(&peer, &item)),
        "contacts_unavailable"
    );
    // The hidden rule holds there too.
    let hidden = hidden_item(e, dir.path(), None, ReadPolicy::UntilExpiry);
    assert_eq!(
        code_of(e.send_item_to_contact(&peer, &hidden)),
        "secret_not_allowed"
    );
    let mut secret = d;
    secret.secret = true;
    assert_eq!(code_of(e.send_offer(&peer, secret)), "secret_not_allowed");
    // The sync is what it was: no contact call, ever.
    clock.advance(3_600_000);
    let report = e.sync().unwrap();
    assert!(!report.offline);
    for method in [
        "contact_blob_status",
        "contact_create_blob",
        "contact_put_blob_part",
        "contact_post_offer",
        "contact_offer_status",
        "contact_withdraw_offer",
        "contact_delete_blob",
        "contact_links",
        "contact_device_set",
    ] {
        assert_eq!(a.relay.count(method), 0, "{method}");
    }
    assert!(staged_files(e).is_empty());
}

// ---------------------------------------------------------------------------------------------
// Review: whose offer it is, what is adopted, what is refused
// ---------------------------------------------------------------------------------------------

fn problem(status: u16, code: &str) -> RelayError {
    RelayError::problem(ApiProblem {
        status,
        code: code.to_owned(),
        ..ApiProblem::default()
    })
}

/// Alex has two devices; the first starts an offer, is cut mid-upload and tells the other one.
fn cut_on_the_first_device(dir: &Path) -> (Arc<TestClock>, Person, Person, String) {
    let (clock, a, b) = world(2, 1);
    link_up(a.e(0), b.e(0));
    a.relay.fail_next(
        "contact_put_blob_part",
        RelayError::Network("connection lost".into()),
    );
    let id = a
        .e(0)
        .send_offer(&b.space_id, draft(vec![file(dir, "a.txt", b"payload")]))
        .unwrap();
    assert_eq!(state_of(a.e(0), &id), OfferState::Uploading);
    // The record goes out; the first device does not resume yet.
    a.e(0).drain_outbox().unwrap();
    a.e(1).sync().unwrap();
    assert_eq!(state_of(a.e(1), &id), OfferState::Uploading);
    (clock, a, b, id)
}

#[test]
fn a_sibling_never_drives_gives_up_or_ends_the_offer_of_another_device() {
    let dir = tempfile::tempdir().unwrap();
    let (clock, a, b, id) = cut_on_the_first_device(dir.path());
    let (d0, d1) = (a.e(0), a.e(1));
    let hub = hub_of(&a);
    assert_eq!(hub.blob_count(&b.space_id), 1, "the reservation is there");
    // More than a day passes: the device that holds the staging would give up, the other must not.
    clock.advance(25 * 3_600_000);
    d1.resume_outgoing_offers().unwrap();
    d1.sync().unwrap();
    assert_eq!(state_of(d1, &id), OfferState::Uploading);
    for method in [
        "contact_delete_blob",
        "contact_post_offer",
        "contact_withdraw_offer",
    ] {
        assert_eq!(a.relay.count(method), 0, "{method}");
    }
    // The device that made it does give up, and the other one learns it.
    d0.resume_outgoing_offers().unwrap();
    assert_eq!(state_of(d0, &id), OfferState::Failed);
    d0.sync().unwrap();
    d1.sync().unwrap();
    assert_eq!(state_of(d1, &id), OfferState::Failed);
    assert!(staged_files(d0).is_empty());
}

#[test]
fn an_offer_posted_by_its_device_is_not_flipped_by_what_a_sibling_holds() {
    let dir = tempfile::tempdir().unwrap();
    let (_clock, a, b, id) = cut_on_the_first_device(dir.path());
    let (d0, d1) = (a.e(0), a.e(1));
    // The other device resumes: it has nothing to resume.
    d1.resume_outgoing_offers().unwrap();
    assert_eq!(hub_of(&a).offer_state(&b.space_id, &id), None);
    // The first device resumes and posts; the other one only reads.
    d0.sync().unwrap();
    assert_eq!(state_of(d0, &id), OfferState::Pending);
    // Its record goes out with the next sync; the other device reads it.
    d0.sync().unwrap();
    d1.sync().unwrap();
    d1.resume_outgoing_offers().unwrap();
    assert_eq!(state_of(d1, &id), OfferState::Pending);
    assert_eq!(state_of(d0, &id), OfferState::Pending);
    assert_eq!(hub_of(&a).offer_state(&b.space_id, &id), Some("pending"));
}

#[test]
fn an_upload_not_ours_is_withdrawn_at_the_relay_and_the_owner_follows() {
    let dir = tempfile::tempdir().unwrap();
    let (_clock, a, b, id) = cut_on_the_first_device(dir.path());
    let (d0, d1) = (a.e(0), a.e(1));
    let hub = hub_of(&a);
    // The other device withdraws an offer it only knows from its record: the relay is asked (it
    // answers 404, which is success), not just a local flag.
    d1.withdraw_offer(&id).unwrap();
    assert_eq!(a.relay.count("contact_withdraw_offer"), 1);
    assert_eq!(state_of(d1, &id), OfferState::Withdrawn);
    d1.sync().unwrap();
    // The device that holds the upload sees the record: it takes the offer back at the relay too,
    // gives the reservation back and never posts.
    d0.sync().unwrap();
    assert_eq!(state_of(d0, &id), OfferState::Withdrawn);
    assert_eq!(a.relay.count("contact_withdraw_offer"), 2);
    assert_eq!(hub.blob_count(&b.space_id), 0);
    assert!(staged_files(d0).is_empty());
    assert_eq!(a.relay.count("contact_post_offer"), 0);
    assert_eq!(hub.offer_state(&b.space_id, &id), None);
    // Settled: nothing is asked again.
    d0.sync().unwrap();
    assert_eq!(a.relay.count("contact_withdraw_offer"), 2);
}

#[test]
fn a_withdrawal_merged_over_a_pending_offer_is_made_at_the_relay_by_its_owner() {
    let (_clock, a, b) = {
        let (clock, a, b) = world(2, 1);
        link_up(a.e(0), b.e(0));
        (clock, a, b)
    };
    let dir = tempfile::tempdir().unwrap();
    let (d0, d1) = (a.e(0), a.e(1));
    let id = d0
        .send_offer(&b.space_id, draft(vec![file(dir.path(), "a.txt", b"x")]))
        .unwrap();
    d0.sync().unwrap();
    d1.sync().unwrap();
    // A record of withdrawal made on the other device without the relay having heard of it.
    let offer = parse_uuid(&id, "id").unwrap();
    let now = d1.clock.now_ms();
    d1.with_crypto(|c, db, act| {
        let o = db.outgoing_offer(&act.lsk, &offer)?.unwrap();
        super::super::offers::write_offer_state(c, db, act, &o, OfferState::Withdrawn, now)
    })
    .unwrap();
    d1.sync().unwrap();
    assert_eq!(hub_of(&a).offer_state(&b.space_id, &id), Some("pending"));
    d0.sync().unwrap();
    assert_eq!(state_of(d0, &id), OfferState::Withdrawn);
    assert_eq!(
        hub_of(&a).offer_state(&b.space_id, &id),
        Some("withdrawn"),
        "the device that holds the offer took it back"
    );
}

#[test]
fn an_offer_the_relay_already_holds_is_adopted_not_sealed_again_or_failed() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    let hub = hub_of(&a);
    // The relay stores the offer, the answer is lost, and the next post is refused for another
    // reason.
    a.relay.lose_next_response("contact_post_offer");
    let id = e
        .send_offer(&b.space_id, draft(vec![file(dir.path(), "a.txt", b"one")]))
        .unwrap();
    assert_eq!(state_of(e, &id), OfferState::Uploading);
    let stored = hub.envelope_of(&b.space_id, &id).unwrap();
    a.relay
        .fail_next("contact_post_offer", problem(409, "offer_limit"));
    e.resume_outgoing_offers().unwrap();
    assert_eq!(state_of(e, &id), OfferState::Pending, "not failed");
    assert_eq!(hub.envelope_of(&b.space_id, &id).unwrap(), stored);
    assert_eq!(a.relay.count("contact_delete_blob"), 0);

    // Same with a device set the relay calls forked: the stored envelope is not dropped.
    a.relay.lose_next_response("contact_post_offer");
    let id2 = e
        .send_offer(&b.space_id, draft(vec![file(dir.path(), "b.txt", b"two")]))
        .unwrap();
    assert_eq!(state_of(e, &id2), OfferState::Uploading);
    let stored2 = hub.envelope_of(&b.space_id, &id2).unwrap();
    a.relay.fail_next(
        "contact_post_offer",
        RelayError::problem(ApiProblem {
            status: 409,
            code: "device_set_conflict".into(),
            n: Some(9),
            ..ApiProblem::default()
        }),
    );
    e.resume_outgoing_offers().unwrap();
    assert_eq!(state_of(e, &id2), OfferState::Pending);
    assert_eq!(hub.envelope_of(&b.space_id, &id2).unwrap(), stored2);
    receive(&a, &b, 0, &id2);

    // A refusal whose status cannot be read: the offer stays as it is and nothing is lost.
    a.relay
        .fail_next("contact_post_offer", problem(409, "offer_limit"));
    a.relay
        .fail_next("contact_offer_status", RelayError::Network("cut".into()));
    let id3 = e
        .send_offer(
            &b.space_id,
            draft(vec![file(dir.path(), "c.txt", b"three")]),
        )
        .unwrap();
    assert_eq!(state_of(e, &id3), OfferState::Uploading);
    e.resume_outgoing_offers().unwrap();
    assert_eq!(state_of(e, &id3), OfferState::Pending);
}

#[test]
fn an_upload_that_keeps_being_resynchronised_resets_its_counter_and_never_fails() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    let mismatch = || problem(409, "upload_offset_mismatch");
    // Three parts. Two answers "wrong offset" before each part goes through: six in all, never more
    // than two in a row, so the count of resynchronisations starts again with every part.
    a.relay
        .fail_next_after("contact_put_blob_part", 0, mismatch());
    a.relay
        .fail_next_after("contact_put_blob_part", 0, mismatch());
    a.relay
        .fail_next_after("contact_put_blob_part", 1, mismatch());
    a.relay
        .fail_next_after("contact_put_blob_part", 0, mismatch());
    a.relay
        .fail_next_after("contact_put_blob_part", 1, mismatch());
    a.relay
        .fail_next_after("contact_put_blob_part", 0, mismatch());
    let content = bytes(2_600_000, 4);
    let id = e
        .send_offer(
            &b.space_id,
            draft(vec![file(dir.path(), "big.bin", &content)]),
        )
        .unwrap();
    assert_eq!(state_of(e, &id), OfferState::Pending);
    assert_eq!(receive(&a, &b, 0, &id).1, vec![content]);

    // A relay that never agrees: the offer is not refused, it waits (and goes on later).
    for _ in 0..5 {
        a.relay.fail_next("contact_put_blob_part", mismatch());
    }
    let id2 = e
        .send_offer(&b.space_id, draft(vec![file(dir.path(), "x.txt", b"x")]))
        .unwrap();
    assert_eq!(state_of(e, &id2), OfferState::Uploading);
    assert_eq!(staged_files(e).len(), 1);
    e.resume_outgoing_offers().unwrap();
    assert_eq!(state_of(e, &id2), OfferState::Pending);
}

#[test]
fn a_path_into_the_stores_files_tree_is_never_sent() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    let item = hidden_item(e, dir.path(), Some("Code"), ReadPolicy::UntilExpiry);
    // The decrypted copy of a hidden item's attachment, as the app can open it.
    let clear = e.attachment_path(&item, 0).unwrap().unwrap();
    assert!(clear.exists());
    let draft_of = |path: &Path| {
        draft(vec![DraftAttachment {
            path: path.to_string_lossy().into_owned(),
            name: "x.txt".into(),
            mime: String::new(),
            thumbnail: None,
        }])
    };
    assert_eq!(
        code_of(e.send_offer(&b.space_id, draft_of(&clear))),
        "secret_not_allowed"
    );
    // A way round through `..`, and the encrypted copy.
    let sneaky = clear
        .parent()
        .unwrap()
        .join("..")
        .join("cache")
        .join(clear.file_name().unwrap());
    assert_eq!(
        code_of(e.send_offer(&b.space_id, draft_of(&sneaky))),
        "secret_not_allowed"
    );
    let enc = e
        .store
        .file_path(&crate::runtime::store::encrypted_file_name(&item, 0));
    assert_eq!(
        code_of(e.send_offer(&b.space_id, draft_of(&enc))),
        "secret_not_allowed"
    );
    no_relay_trace(&a);
    assert!(offers_of(e).is_empty());
    assert!(staged_files(e).is_empty());
    // A file outside the tree is fine.
    let ok = file(dir.path(), "fine.txt", b"fine");
    e.send_offer(&b.space_id, draft(vec![ok])).unwrap();
}

#[test]
fn the_reason_an_offer_ended_is_kept_in_the_diagnostic_only() {
    let (clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    a.relay.fail_next(
        "contact_put_blob_part",
        RelayError::Network("connection lost".into()),
    );
    let id = e
        .send_offer(&b.space_id, draft(vec![file(dir.path(), "a.txt", b"a")]))
        .unwrap();
    clock.advance(25 * 3_600_000);
    e.resume_outgoing_offers().unwrap();
    assert_eq!(state_of(e, &id), OfferState::Failed);
    let log = e.store.read(|db| db.diagnostics()).unwrap();
    assert!(
        format!("{log:?}").contains("upload_expired"),
        "the typed reason is logged: {log:?}"
    );
    // The staged files lost (the files directory was cleaned): `staging_lost`, still not fatal.
    a.relay.fail_next(
        "contact_put_blob_part",
        RelayError::Network("connection lost".into()),
    );
    let id2 = e
        .send_offer(&b.space_id, draft(vec![file(dir.path(), "b.txt", b"b")]))
        .unwrap();
    for f in staged_files(e) {
        std::fs::remove_file(e.store.file_path(&format!("outbox/{f}"))).unwrap();
    }
    e.resume_outgoing_offers().unwrap();
    assert_eq!(state_of(e, &id2), OfferState::Failed);
    let log = e.store.read(|db| db.diagnostics()).unwrap();
    assert!(format!("{log:?}").contains("staging_lost"), "{log:?}");
}

// ---------------------------------------------------------------------------------------------
// Clearing a finished offer from the sender's list (`dismiss_outgoing_offer`)
// ---------------------------------------------------------------------------------------------

/// Every call this person's relay has seen, whatever its name.
fn relay_calls(p: &Person) -> usize {
    p.relay.with(|s| s.calls.len())
}

fn net_cut() -> RelayError {
    RelayError::Network("connection lost".into())
}

/// One finished offer of each kind, from Alex's first device to Léa: accepted, not accepted (she
/// refused), withdrawn, failed (the upload was given up after a day).
fn finished_offers(
    a: &Person,
    b: &Person,
    clock: &Arc<TestClock>,
    dir: &Path,
) -> Vec<(OfferState, String)> {
    let e = a.e(0);
    let send = |name: &str| {
        e.send_offer(&b.space_id, draft(vec![file(dir, name, b"payload")]))
            .unwrap()
    };
    let accepted = send("one.txt");
    accept(b, 0, &accepted);
    let refused = send("two.txt");
    b.e(0).transport.contact_refuse(&refused).unwrap();
    e.refresh_outgoing_offers().unwrap();
    let withdrawn = send("three.txt");
    e.withdraw_offer(&withdrawn).unwrap();
    a.relay.fail_next("contact_put_blob_part", net_cut());
    let failed = send("four.txt");
    clock.advance(25 * 3_600_000);
    e.resume_outgoing_offers().unwrap();
    [accepted, refused, withdrawn, failed]
        .into_iter()
        .map(|id| (state_of(e, &id), id))
        .collect()
}

#[test]
fn a_finished_offer_is_cleared_from_this_devices_list_and_nothing_else_moves() {
    let (clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let (e, hub) = (a.e(0), hub_of(&a));
    let done = finished_offers(&a, &b, &clock, dir.path());
    let states: Vec<OfferState> = done.iter().map(|(s, _)| *s).collect();
    assert_eq!(
        states,
        [
            OfferState::Accepted,
            OfferState::NotAccepted,
            OfferState::Withdrawn,
            OfferState::Failed
        ]
    );
    assert_eq!(offers_of(e).len(), 4);
    // The lists say it before the person tries: every finished one (a settled withdrawal too) can go.
    for (_, id) in &done {
        assert!(e.outgoing_offer(id).unwrap().dismissable);
    }
    assert!(offers_of(e).iter().all(|o| o.dismissable));
    // What must not move: the relay, the recipient's inbox and feed.
    let at_relay: Vec<_> = done
        .iter()
        .map(|(_, id)| hub.offer_state(&b.space_id, id))
        .collect();
    let received = b.e(0).list_items().unwrap().len();
    let inbox = b.e(0).transport.contact_inbox().unwrap().offers.len();
    let calls = relay_calls(&a);

    for (n, (_, id)) in done.iter().enumerate() {
        e.dismiss_outgoing_offer(id).unwrap();
        assert_eq!(offers_of(e).len(), 3 - n);
        assert_eq!(code_of(e.outgoing_offer(id)), "offer_not_found");
        assert_eq!(code_of(e.withdraw_offer(id)), "offer_not_found");
        // Twice is harmless.
        e.dismiss_outgoing_offer(id).unwrap();
        assert_eq!(offers_of(e).len(), 3 - n);
    }
    assert!(e
        .list_outgoing_offers(Some(&b.space_id))
        .unwrap()
        .is_empty());
    assert_eq!(relay_calls(&a), calls, "no call of any kind was made");
    assert_eq!(
        done.iter()
            .map(|(_, id)| hub.offer_state(&b.space_id, id))
            .collect::<Vec<_>>(),
        at_relay
    );
    assert_eq!(b.e(0).list_items().unwrap().len(), received);
    assert_eq!(
        b.e(0).transport.contact_inbox().unwrap().offers.len(),
        inbox
    );
    assert!(staged_files(e).is_empty());
    // A sync (the relay is asked again about what is waiting) does not bring them back.
    e.sync().unwrap();
    assert!(offers_of(e).is_empty());
    // Each one is still a tombstone, dated by the clearing (the 30 days count from it), and the sweep
    // of the staging left them alone.
    let now = u64::try_from(clock.now_ms()).unwrap();
    e.with_crypto(|_c, db, act| {
        let rows = db.outgoing_offers(&act.lsk, None, None)?;
        assert_eq!(rows.len(), 4);
        for r in rows {
            assert!(r.dismissed);
            assert!(r.at_ms >= now, "dated by the clearing");
            assert!(db.outgoing_staging(&act.lsk, &r.offer_id)?.is_none());
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn an_offer_that_is_not_finished_is_not_cleared_withdraw_it_first() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    a.relay.fail_next("contact_put_blob_part", net_cut());
    let uploading = e
        .send_offer(&b.space_id, draft(vec![file(dir.path(), "u.txt", b"u")]))
        .unwrap();
    let pending = e
        .send_offer(&b.space_id, draft(vec![file(dir.path(), "p.txt", b"p")]))
        .unwrap();
    assert_eq!(state_of(e, &uploading), OfferState::Uploading);
    assert_eq!(state_of(e, &pending), OfferState::Pending);
    let calls = relay_calls(&a);
    for id in [&uploading, &pending] {
        assert_eq!(code_of(e.dismiss_outgoing_offer(id)), "offer_not_finished");
        let still = e.outgoing_offer(id).unwrap();
        assert!(still.withdrawable, "it is still there and still live");
        assert!(!still.dismissable, "the list does not offer to clear it");
    }
    assert_eq!(offers_of(e).len(), 2);
    assert!(!staged_files(e).is_empty(), "the upload keeps its files");
    assert_eq!(relay_calls(&a), calls);
    assert_eq!(
        code_of(e.dismiss_outgoing_offer(&format_uuid(&[7; 16]))),
        "offer_not_found"
    );
    assert_eq!(
        code_of(e.dismiss_outgoing_offer("nonsense")),
        "invalid_input"
    );
    // Taken back, both can go.
    e.withdraw_offer(&uploading).unwrap();
    e.withdraw_offer(&pending).unwrap();
    e.dismiss_outgoing_offer(&uploading).unwrap();
    e.dismiss_outgoing_offer(&pending).unwrap();
    assert!(offers_of(e).is_empty());
    assert!(staged_files(e).is_empty());
}

#[test]
fn a_withdrawal_still_to_settle_at_the_relay_is_not_cleared_until_it_is() {
    let (_clock, a, b) = {
        let (clock, a, b) = world(2, 1);
        link_up(a.e(0), b.e(0));
        (clock, a, b)
    };
    let dir = tempfile::tempdir().unwrap();
    let (d0, hub) = (a.e(0), hub_of(&a));
    let id = d0
        .send_offer(&b.space_id, draft(vec![file(dir.path(), "a.txt", b"x")]))
        .unwrap();
    // The withdrawal of another device was merged here, the relay has not been told yet.
    let offer = parse_uuid(&id, "id").unwrap();
    let at = u64::try_from(d0.clock.now_ms()).unwrap() + 1000;
    d0.store
        .tx(|db| db.set_outgoing_offer_state(&offer, OfferState::Withdrawn, at))
        .unwrap();
    assert_eq!(hub.offer_state(&b.space_id, &id), Some("pending"));
    // Withdrawn, but not settled: the list says so ("being withdrawn"), the same case as the refusal.
    let unsettled = d0.outgoing_offer(&id).unwrap();
    assert_eq!(unsettled.state, OfferState::Withdrawn);
    assert!(!unsettled.dismissable);
    assert!(!offers_of(d0)[0].dismissable);
    assert_eq!(
        code_of(d0.dismiss_outgoing_offer(&id)),
        "offer_not_finished"
    );
    assert_eq!(offers_of(d0).len(), 1);
    // The next sync takes the offer back at the relay; then it can be cleared, with no new call.
    d0.sync().unwrap();
    assert_eq!(hub.offer_state(&b.space_id, &id), Some("withdrawn"));
    assert!(d0.outgoing_offer(&id).unwrap().dismissable);
    assert!(offers_of(d0)[0].dismissable);
    let calls = relay_calls(&a);
    d0.dismiss_outgoing_offer(&id).unwrap();
    assert!(offers_of(d0).is_empty());
    assert_eq!(relay_calls(&a), calls);
    assert_eq!(hub.offer_state(&b.space_id, &id), Some("withdrawn"));
}

#[test]
fn clearing_releases_what_the_offer_still_held() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    a.relay.fail_next("contact_put_blob_part", net_cut());
    let id = e
        .send_offer(
            &b.space_id,
            draft(vec![file(dir.path(), "keys.txt", b"abcdef")]),
        )
        .unwrap();
    let offer = parse_uuid(&id, "id").unwrap();
    assert!(!staged_files(e).is_empty());
    // An offer that ended while its keys and its encrypted copy were still here (a crash between
    // the two writes): what a sweep would drop later is gone with the offer.
    let at = u64::try_from(e.clock.now_ms()).unwrap() + 1000;
    e.store
        .tx(|db| db.set_outgoing_offer_state(&offer, OfferState::Failed, at))
        .unwrap();
    e.with_crypto(|_c, db, act| {
        assert!(!db
            .outgoing_staging(&act.lsk, &offer)?
            .unwrap()
            .files
            .is_empty());
        Ok(())
    })
    .unwrap();
    e.dismiss_outgoing_offer(&id).unwrap();
    assert!(staged_files(e).is_empty());
    e.with_crypto(|_c, db, act| {
        let row = db.outgoing_offer(&act.lsk, &offer)?.unwrap();
        assert!(row.dismissed);
        assert_eq!(row.state, OfferState::Failed, "the state stays");
        assert_eq!(row.names, vec![String::new()], "no name");
        assert_eq!(row.total_bytes, 0, "no size");
        assert!(row.blobs.is_empty() && row.recipients.is_empty());
        assert!(db.outgoing_staging(&act.lsk, &offer)?.is_none(), "no key");
        assert!(db.outgoing_offer_record(&act.lsk, &offer)?.is_none());
        Ok(())
    })
    .unwrap();
}

#[test]
fn clearing_is_local_and_nothing_from_a_sibling_brings_the_offer_back() {
    let (clock, a, b) = {
        let (clock, a, b) = world(2, 1);
        link_up(a.e(0), b.e(0));
        (clock, a, b)
    };
    let dir = tempfile::tempdir().unwrap();
    let (d0, d1) = (a.e(0), a.e(1));
    let id = d0
        .send_offer(&b.space_id, draft(vec![file(dir.path(), "a.txt", b"x")]))
        .unwrap();
    d0.sync().unwrap();
    d1.sync().unwrap();
    accept(&b, 0, &id);
    clock.advance(31_000);
    d0.sync().unwrap();
    d1.sync().unwrap();
    assert_eq!(state_of(d1, &id), OfferState::Accepted);

    // The other device clears it. Its sibling keeps its own list: clearing is not a record.
    d1.dismiss_outgoing_offer(&id).unwrap();
    assert!(offers_of(d1).is_empty());
    d0.sync().unwrap();
    d1.sync().unwrap();
    assert_eq!(offers_of(d0).len(), 1);
    assert!(offers_of(d1).is_empty());

    // The record of the sibling arrives again (an event replayed), then a newer one: the row of
    // the device that cleared it neither comes back nor changes.
    let offer = parse_uuid(&id, "id").unwrap();
    let wire = d0
        .with_crypto(|_c, db, act| db.outgoing_offer_record(&act.lsk, &offer))
        .unwrap()
        .expect("the sending device kept the record it signed");
    let now = d1.clock.now_ms();
    let replay = |wire: &[u8]| {
        let st = OutgoingOffer::from_bytes(wire).unwrap();
        d1.with_crypto(|c, db, act| {
            d1.apply_contact_state(c, db, act, &ItemStateKind::OutgoingOffer(Box::new(st)), now)
        })
        .unwrap();
    };
    replay(&wire);
    clock.advance(1_000);
    let at_before = d1
        .with_crypto(|_c, db, act| Ok(db.outgoing_offer(&act.lsk, &offer)?.unwrap().at_ms))
        .unwrap();
    let newer = {
        let now = clock.now_ms();
        d0.with_crypto(|c, db, act| {
            let o = db.outgoing_offer(&act.lsk, &offer)?.unwrap();
            super::super::offers::write_offer_state(c, db, act, &o, OfferState::Accepted, now)?;
            db.outgoing_offer_record(&act.lsk, &offer)
        })
        .unwrap()
        .unwrap()
    };
    replay(&newer);
    d0.sync().unwrap();
    d1.sync().unwrap();
    assert!(offers_of(d1).is_empty());
    assert_eq!(code_of(d1.outgoing_offer(&id)), "offer_not_found");
    let (kept, record) = d1
        .with_crypto(|_c, db, act| {
            Ok((
                db.outgoing_offer(&act.lsk, &offer)?,
                db.outgoing_offer_record(&act.lsk, &offer)?,
            ))
        })
        .unwrap();
    let kept = kept.expect("the tombstone is still the row that stops a record from creating one");
    assert!(kept.dismissed);
    assert_eq!(kept.at_ms, at_before, "no record changes it");
    assert!(
        record.is_none(),
        "no record was kept on it, replayed or newer"
    );
    // The other device clears its own copy when it wants.
    assert_eq!(offers_of(d0).len(), 1);
    d0.dismiss_outgoing_offer(&id).unwrap();
    assert!(offers_of(d0).is_empty());
}
