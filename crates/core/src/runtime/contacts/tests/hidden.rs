//! Hidden offers (`spec/contacts-v1.md` §7.6): Alex sends a password or the photo of a card, it
//! arrives hidden at Léa's. What must hold: the ordinary sends still refuse hidden content, the hidden
//! ones take nothing else, an older contact is refused before anything leaves, nothing readable stays
//! on either side, and the item Léa accepts is an ordinary hidden item.

use super::inbox::{message, on_disk, orphans, payload_of, plain_of, read, view};
use super::offers::{
    draft, file, hidden_item, hub_of, link_with_fresh_state, no_relay_trace, restart, staged_files,
};
use super::*;
use crate::contacts::{LinkTrust, FLAG_CONTACT_CAPABLE, FLAG_OFFER_MESSAGE};
use crate::crypto::parse_uuid;
use crate::item::{ReadPolicy, Thumbnail};
use crate::runtime::contacts::{OfferDraft, RequestStatus};

const NAME: &str = "identity-Quokka.jpg";
const CONTENT: &[u8] = b"Quokka bytes of the card 0123456789";
const TITLE: &str = "Quokka title";
const TEXT: &str = "Quokka password 4821";
const LINK: &str = "https://quokka.example/login";
/// In every one of them: what no database, record or view may hold.
const MARK: &[u8] = b"uokka";

/// The draft of a card and a password, hidden.
fn hidden_draft(dir: &std::path::Path) -> OfferDraft {
    OfferDraft {
        message: message(TITLE, TEXT, false, Some(LINK)),
        keep_secs: Some(3600),
        secret: true,
        ..draft(vec![file(dir, NAME, CONTENT)])
    }
}

/// Alex's link to Léa as if all her devices ran a build with these `flags`.
fn contact_devices_with(a: &Person, b: &Person, flags: u8) {
    let peer = parse_uuid(&b.space_id, "lea").unwrap();
    let e = a.e(0);
    let set = match e.store.read(|db| db.link_trust(&peer)).unwrap().unwrap() {
        LinkTrust::Active(s) => s,
        LinkTrust::Suspended { .. } => panic!("suspended"),
    };
    let entries: Vec<crate::contacts::DeviceSetEntry> = set
        .entries
        .iter()
        .map(|e| crate::contacts::DeviceSetEntry {
            ed25519: e.ed25519,
            x25519: e.x25519,
            flags,
        })
        .collect();
    let wire =
        crate::contacts::DeviceSet::sign(&b.nodes[0].keys(), &peer, set.n + 1, 1_000, &entries)
            .unwrap();
    let old = crate::contacts::AcceptedSet::from_wire(wire.to_bytes()).unwrap();
    e.store
        .tx(|db| db.put_link_trust(&peer, &LinkTrust::Active(old)))
        .unwrap();
}

#[test]
fn a_hidden_card_and_password_arrive_hidden_and_leave_nothing_to_read() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    assert!(a.e(0).contact(&b.space_id).unwrap().can_send_hidden());
    let id = a
        .e(0)
        .send_hidden_offer(&b.space_id, hidden_draft(dir.path()))
        .unwrap();

    // Alex's record: the number and the total, nothing else, in the view and in the sealed row.
    let sent = a.e(0).outgoing_offer(&id).unwrap();
    assert_eq!(sent.state, OfferState::Pending);
    assert!(sent.hidden && sent.has_message);
    assert_eq!((sent.n_files, sent.total_bytes), (1, CONTENT.len() as u64));
    assert_eq!(sent.names, vec![String::new()]);
    assert!(sent.sizes.is_empty());
    assert!(sent.title.is_none() && sent.text.is_none() && sent.url.is_none());
    let lsk = a.e(0).active().unwrap().lsk.clone();
    let offer = parse_uuid(&id, "offer").unwrap();
    let row = a
        .e(0)
        .store
        .read(|db| db.outgoing_offer(&lsk, &offer))
        .unwrap()
        .unwrap();
    assert!(row.hidden && row.message.is_empty());
    assert_eq!(row.names, vec![String::new()], "forgotten once posted");
    assert!(staged_files(a.e(0)).is_empty());
    // The record for Alex's other devices: no name, no title.
    let wire = a
        .e(0)
        .store
        .read(|db| db.outgoing_offer_record(&lsk, &offer))
        .unwrap()
        .unwrap();
    assert!(!wire.windows(MARK.len()).any(|w| w == MARK));

    // Léa, before she answers.
    assert_eq!(read(&b, 0).new_requests, 1);
    let v = view(&b, 0, &id);
    assert_eq!(v.status, RequestStatus::Pending);
    let p = v.preview.as_ref().unwrap();
    assert!(p.hidden && !p.has_executable);
    assert_eq!((p.count, p.total_bytes), (1, CONTENT.len() as u64));
    assert_eq!(p.keep_secs, Some(3600));
    assert!(p.names.is_empty() && p.sizes.is_empty() && p.message.is_empty());
    for (who, dev) in [(&a, 0), (&b, 0)] {
        assert!(!on_disk(who, dev, MARK), "{}", who.space_id);
    }

    // Accepted: an ordinary hidden item, with its files, and no thumbnail even from a maker.
    let called = std::sync::atomic::AtomicBool::new(false);
    let make = |_: &str, _: &[u8]| {
        called.store(true, std::sync::atomic::Ordering::SeqCst);
        Some(Thumbnail {
            mime: "image/jpeg".into(),
            data: vec![1],
        })
    };
    let e = b.e(0);
    let item = e.accept_offer_with(&id, false, Some(&make)).unwrap();
    assert!(
        !called.load(std::sync::atomic::Ordering::SeqCst),
        "no decrypted image is handed to the app"
    );
    let json = payload_of(e, &item);
    assert_eq!(json["secret"], true);
    assert!(json.get("read_policy").is_none() && json.get("expires_at").is_none());
    assert_eq!(json["title"], TITLE);
    assert_eq!(json["text"]["plain"], TEXT);
    assert_eq!(json["url"], LINK);
    assert_eq!(json["attachments"][0]["name"], NAME);
    assert!(json["attachments"][0].get("thumbnail").is_none());
    assert_eq!(plain_of(e, &item, 0), CONTENT);
    let row = e.store.read(|db| db.item(&item)).unwrap().unwrap();
    assert!(row.secret, "the feed hides it");
    let from = e.item_provenance(&item).unwrap().unwrap();
    assert_eq!(from.peer_space_id, a.space_id, "and says who sent it");
    assert!(orphans(e).is_empty());
    assert!(!on_disk(&b, 0, MARK));
    a.e(0).refresh_outgoing_offers().unwrap();
    assert_eq!(
        a.e(0).outgoing_offer(&id).unwrap().state,
        OfferState::Accepted
    );
}

#[test]
fn a_message_alone_and_files_alone_arrive_hidden_too() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let text = OfferDraft {
        files: Vec::new(),
        ..hidden_draft(dir.path())
    };
    let card = OfferDraft {
        message: Default::default(),
        files: vec![file(dir.path(), "setup.pdf.exe", b"MZ")],
        ..hidden_draft(dir.path())
    };
    let text = a.e(0).send_hidden_offer(&b.space_id, text).unwrap();
    let card = a.e(0).send_hidden_offer(&b.space_id, card).unwrap();
    assert!(a.e(0).outgoing_offer(&text).unwrap().has_message);
    assert!(!a.e(0).outgoing_offer(&card).unwrap().has_message);
    read(&b, 0);
    let p = view(&b, 0, &text).preview.unwrap();
    assert!(p.hidden && p.message.is_empty());
    assert_eq!(p.count, 0);
    // The warning about a program is kept, without saying which file.
    let p = view(&b, 0, &card).preview.unwrap();
    assert!(p.hidden && p.has_executable && p.names.is_empty());
    for id in [text, card] {
        let item = b.e(0).accept_offer(&id, true).unwrap();
        let json = payload_of(b.e(0), &item);
        assert_eq!(json["secret"], true);
        assert!(
            json.get("expires_at").is_some(),
            "kept for the hour, by choice"
        );
    }
}

#[test]
fn a_hidden_item_is_forwarded_by_the_hidden_send_only() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    let item = hidden_item(e, dir.path(), Some(TITLE), ReadPolicy::UntilExpiry);
    let once = hidden_item(e, dir.path(), None, ReadPolicy::AfterFirstRead);
    assert_eq!(
        code_of(e.send_item_to_contact(&b.space_id, &item)),
        "secret_not_allowed"
    );
    assert_eq!(
        code_of(e.send_hidden_item_to_contact(&b.space_id, &once)),
        "secret_not_allowed",
        "after reading"
    );
    no_relay_trace(&a);
    let id = e.send_hidden_item_to_contact(&b.space_id, &item).unwrap();
    read(&b, 0);
    let got = b.e(0).accept_offer(&id, false).unwrap();
    let json = payload_of(b.e(0), &got);
    assert_eq!(
        (&json["secret"], &json["title"]),
        (&true.into(), &TITLE.into())
    );
    assert_eq!(plain_of(b.e(0), &got, 0), b"never");
    // Ordinary content, an item or a draft, does not go by the hidden send.
    let plain = b.e(0).send_item_to_contact(&a.space_id, &got);
    assert_eq!(code_of(plain), "secret_not_allowed", "nor on, from Léa");
    let ordinary = draft(vec![file(dir.path(), "a.txt", b"a")]);
    assert_eq!(
        code_of(e.send_hidden_offer(&b.space_id, ordinary)),
        "invalid_input"
    );
}

#[test]
fn a_path_into_the_store_is_refused_by_the_hidden_send_too() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    let item = hidden_item(e, dir.path(), None, ReadPolicy::UntilExpiry);
    let clear = e.attachment_path(&item, 0).unwrap().unwrap();
    let mut d = hidden_draft(dir.path());
    d.files[0].path = clear.to_string_lossy().into_owned();
    assert_eq!(
        code_of(e.send_hidden_offer(&b.space_id, d)),
        "secret_not_allowed"
    );
    no_relay_trace(&a);
}

#[test]
fn a_contact_whose_app_is_too_old_is_refused_before_anything_leaves() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    let e = a.e(0);
    for flags in [
        FLAG_CONTACT_CAPABLE,
        FLAG_CONTACT_CAPABLE | FLAG_OFFER_MESSAGE,
        // Bit 2 counts only with the two others.
        crate::contacts::FLAG_HIDDEN_OFFER | FLAG_CONTACT_CAPABLE,
    ] {
        contact_devices_with(&a, &b, flags);
        assert!(!e.contact(&b.space_id).unwrap().can_send_hidden());
        let files_only = OfferDraft {
            message: Default::default(),
            ..hidden_draft(dir.path())
        };
        for d in [hidden_draft(dir.path()), files_only] {
            assert_eq!(
                code_of(e.send_hidden_offer(&b.space_id, d)),
                "hidden_not_supported"
            );
        }
    }
    no_relay_trace(&a);
    assert!(staged_files(e).is_empty());
    assert!(e.list_outgoing_offers(None).unwrap().is_empty());
    // The same card, not hidden, still goes: nobody turned it into that.
    let card = draft(vec![file(dir.path(), NAME, CONTENT)]);
    e.send_offer(&b.space_id, card).unwrap();
}

#[test]
fn an_interrupted_hidden_upload_shows_nothing_and_goes_on_after_a_restart() {
    let (_clock, mut a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    a.relay.fail_next(
        "contact_put_blob_part",
        RelayError::Network("connection lost".into()),
    );
    let id = a
        .e(0)
        .send_hidden_offer(&b.space_id, hidden_draft(dir.path()))
        .unwrap();
    let sent = a.e(0).outgoing_offer(&id).unwrap();
    assert_eq!(sent.state, OfferState::Uploading);
    assert!(sent.hidden && sent.title.is_none());
    assert_eq!(sent.names, vec![String::new()], "never shown, even now");
    assert!(!on_disk(&a, 0, MARK));
    for f in staged_files(a.e(0)) {
        let bytes = std::fs::read(a.e(0).store.file_path(&format!("outbox/{f}"))).unwrap();
        assert!(!bytes.windows(MARK.len()).any(|w| w == MARK), "{f}");
    }
    restart(&mut a, 0);
    a.e(0).resume_outgoing_offers().unwrap();
    assert_eq!(
        a.e(0).outgoing_offer(&id).unwrap().state,
        OfferState::Pending
    );
    read(&b, 0);
    let item = b.e(0).accept_offer(&id, false).unwrap();
    let json = payload_of(b.e(0), &item);
    assert_eq!(json["attachments"][0]["name"], NAME);
    assert_eq!(json["text"]["plain"], TEXT);
}

#[test]
fn a_withdrawn_hidden_offer_keeps_no_name() {
    let (_clock, a, b) = link_with_fresh_state();
    let dir = tempfile::tempdir().unwrap();
    a.relay.fail_next(
        "contact_put_blob_part",
        RelayError::Network("connection lost".into()),
    );
    let id = a
        .e(0)
        .send_hidden_offer(&b.space_id, hidden_draft(dir.path()))
        .unwrap();
    a.e(0).withdraw_offer(&id).unwrap();
    let lsk = a.e(0).active().unwrap().lsk.clone();
    let offer = parse_uuid(&id, "offer").unwrap();
    let row = a
        .e(0)
        .store
        .read(|db| db.outgoing_offer(&lsk, &offer))
        .unwrap()
        .unwrap();
    assert_eq!(row.names, vec![String::new()]);
    assert_eq!(hub_of(&a).blob_count(&b.space_id), 0);
}
