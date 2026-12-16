//! The contacts surface of the bindings (`crate::ffi::contacts`) end to end: Alex and Léa drive
//! their cores only through [`RustTomiCore`] and the records and handles it returns, on a
//! [`ContactHub`]. The helpers of `super` (`world`, `Person`) apply.

use super::offers::bytes;
use super::*;
use crate::ffi::contacts::{
    ContactStateKind, ExchangePhaseKind, FfiContact, FfiContactConfirm, FfiContactExchange,
    FfiOfferDraft, FfiOfferFile, OfferStateKind, RequestStatusKind, VerificationLevelKind,
};
use crate::ffi::{RustTomiCore, TomiError};

fn crypto_code<T: std::fmt::Debug>(r: std::result::Result<T, TomiError>) -> String {
    match r.unwrap_err() {
        TomiError::Crypto { code } => code,
        other => panic!("not a Crypto error: {other:?}"),
    }
}

/// Both cores drive an exchange to its end on two threads, as the apps do.
fn exchange(
    a: &Arc<RustTomiCore>,
    b: &Arc<RustTomiCore>,
    mode: VerificationLevelKind,
) -> (FfiContact, FfiContact) {
    let inviter = a.start_contact_invite(mode).unwrap();
    assert_eq!(inviter.mode(), mode);
    assert_eq!(inviter.phase(), ExchangePhaseKind::AwaitPeer);
    let code = inviter.code().expect("the inviter shows a code");
    let joiner = b.join_contact(code, mode).unwrap();
    assert!(joiner.code().is_none() && joiner.link().is_none());
    assert!(inviter.expires_in_ms() > 0);
    let run = |x: &FfiContactExchange| {
        let prompt = x.wait_for_peer().unwrap();
        assert_eq!(
            prompt.sas.len(),
            7,
            "two groups of three digits: {}",
            prompt.sas
        );
        assert_eq!(x.prompt().unwrap().safety_code, prompt.safety_code);
        x.confirm(FfiContactConfirm {
            petname: None,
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
    assert_eq!(inviter.phase(), ExchangePhaseKind::Done);
    assert_eq!(inviter.outcome(), Some(va.clone()));
    assert_eq!(joiner.outcome(), Some(vb.clone()));
    (va, vb)
}

fn one_file(path: &std::path::Path, name: &str, keep_secs: Option<u64>) -> FfiOfferDraft {
    FfiOfferDraft {
        title: None,
        text: None,
        markdown: false,
        url: None,
        files: vec![FfiOfferFile {
            path: path.to_string_lossy().into_owned(),
            name: name.into(),
        }],
        secret: false,
        keep_secs,
    }
}

#[test]
fn two_people_exchange_and_send_files_through_the_bindings_only() {
    let (clock, a, b) = world(1, 1);
    let alex = RustTomiCore::with_engine(a.e(0).clone());
    let lea = RustTomiCore::with_engine(b.e(0).clone());
    assert!(alex.contacts_available() && lea.contacts_available());
    assert_eq!(alex.presented_name().unwrap(), "Alex");
    assert!(alex.list_contacts().unwrap().is_empty());

    // The QR code exists in person only, and is exactly the link.
    let invite = alex
        .start_contact_invite(VerificationLevelKind::InPerson)
        .unwrap();
    let link = invite.link().expect("a link in person");
    assert_eq!(invite.qr().as_deref(), Some(link.as_str()));
    assert!(link.contains("/l/contact#"), "{link}");
    // One exchange at a time; a remote one shows a code and no link, no QR code.
    assert_eq!(
        crypto_code(alex.start_contact_invite(VerificationLevelKind::Remote)),
        "exchange_busy"
    );
    invite.cancel();
    assert_eq!(invite.phase(), ExchangePhaseKind::Cancelled);
    let remote = alex
        .start_contact_invite(VerificationLevelKind::Remote)
        .unwrap();
    assert!(remote.code().is_some());
    assert!(remote.link().is_none() && remote.qr().is_none());
    remote.cancel();

    let (alex_sees, lea_sees) = exchange(&alex, &lea, VerificationLevelKind::InPerson);
    assert_eq!(alex_sees.peer_space_id, b.space_id);
    assert_eq!(lea_sees.peer_space_id, a.space_id);
    assert_eq!(alex_sees.petname, "Léa");
    assert_eq!(lea_sees.petname, "Alex");
    assert_eq!(alex_sees.safety_code, lea_sees.safety_code);
    assert_eq!(alex_sees.level, Some(VerificationLevelKind::InPerson));
    assert_eq!(alex_sees.state, ContactStateKind::Active);
    assert!(alex_sees.can_send);
    assert!(alex_sees.devices.iter().all(|d| d.ed25519.len() == 32));

    // The contacts.
    assert_eq!(alex.list_contacts().unwrap(), vec![alex_sees.clone()]);
    assert_eq!(alex.contact(b.space_id.clone()).unwrap(), alex_sees);
    let renamed = alex
        .rename_contact(b.space_id.clone(), "Léa D.".into())
        .unwrap();
    assert_eq!(renamed.petname, "Léa D.");
    assert!(
        alex.set_favourite(b.space_id.clone(), true)
            .unwrap()
            .favourite
    );
    assert_eq!(
        crypto_code(alex.contact(new_space_id().unwrap())),
        "contact_not_found"
    );

    // Alex sends.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("note.bin");
    std::fs::write(&path, bytes(3000, 7)).unwrap();
    let offer_id = alex
        .send_offer(b.space_id.clone(), one_file(&path, "note.bin", Some(3600)))
        .unwrap();
    // No file is an invalid input, not a contacts code.
    assert!(matches!(
        alex.send_offer(
            b.space_id.clone(),
            FfiOfferDraft {
                title: None,
                text: None,
                markdown: false,
                url: None,
                files: vec![],
                secret: false,
                keep_secs: None
            }
        ),
        Err(TomiError::InvalidInput { .. })
    ));
    let sent = alex.outgoing_offer(offer_id.clone()).unwrap();
    assert_eq!(sent.state, OfferStateKind::Pending);
    assert_eq!((sent.n_files, sent.total_bytes), (1, 3000));
    assert_eq!(sent.names, vec!["note.bin"]);
    assert!(sent.withdrawable);
    assert_eq!(
        alex.list_outgoing_offers(Some(b.space_id.clone())).unwrap(),
        vec![sent]
    );

    // Léa reads her inbox, sees who, what and how much, and accepts.
    let report = lea.sync_inbox().unwrap();
    assert_eq!(report.new_requests, 1);
    let requests = lea.list_requests().unwrap();
    assert_eq!(requests.len(), 1);
    let r = &requests[0];
    assert_eq!(r.offer_id, offer_id);
    assert_eq!(r.status, RequestStatusKind::Pending);
    let who = r.contact.as_ref().unwrap();
    assert_eq!(who.petname, "Alex");
    assert!(!who.from_new_device);
    let preview = r.preview.as_ref().unwrap();
    assert_eq!(preview.names, vec!["note.bin"]);
    assert_eq!((preview.count, preview.total_bytes), (1, 3000));
    assert_eq!(preview.keep_secs, Some(3600));
    let item = lea.accept_offer(offer_id.clone(), true).unwrap();
    let done = lea.request(offer_id.clone()).unwrap();
    assert_eq!(done.status, RequestStatusKind::Accepted);
    assert_eq!(done.item_id.as_deref(), Some(item.as_str()));

    // The item says where it came from, as Léa called Alex when she accepted.
    let p = lea.item_provenance(item.clone()).unwrap().unwrap();
    assert_eq!(p.petname, "Alex");
    assert_eq!(p.peer_space_id, a.space_id);
    assert_eq!(p.level, VerificationLevelKind::InPerson);
    // The same answer is already on the item of the feed, by id and in the list.
    let from_item = lea.get_item(item.clone()).unwrap().unwrap().provenance;
    assert_eq!(from_item.as_ref(), Some(&p));
    let in_feed = lea
        .items()
        .unwrap()
        .into_iter()
        .find(|i| i.id == item)
        .unwrap();
    assert_eq!(in_feed.provenance.as_ref(), Some(&p));
    lea.rename_contact(a.space_id.clone(), "Alex B.".into())
        .unwrap();
    assert_eq!(
        lea.item_provenance(item).unwrap().unwrap().petname,
        "Alex",
        "the provenance does not follow a rename"
    );
    lea.dismiss_request(offer_id.clone()).unwrap();
    assert!(lea.list_requests().unwrap().is_empty());

    // Alex reads "accepted" at his next sync.
    clock.advance(31_000);
    alex.sync(None).unwrap();
    assert_eq!(
        alex.outgoing_offer(offer_id).unwrap().state,
        OfferStateKind::Accepted
    );

    // A hidden item is never forwarded, and the decrypted copy of its file (under `files/cache/`)
    // is never sent by its path: both are `secret_not_allowed` through the bindings.
    let hidden = a
        .e(0)
        .enqueue(crate::runtime::actions::OutgoingDraft {
            id: None,
            title: Some("Bank code".into()),
            text: None,
            url: None,
            attachments: vec![crate::runtime::actions::DraftAttachment {
                path: path.to_string_lossy().into_owned(),
                name: "secret.bin".into(),
                mime: String::new(),
                thumbnail: None,
            }],
            secret: true,
            expires_at_ms: None,
            read_policy: crate::item::ReadPolicy::UntilExpiry,
        })
        .unwrap();
    assert_eq!(
        crypto_code(alex.send_item_to_contact(b.space_id.clone(), hidden.clone())),
        "secret_not_allowed"
    );
    let clear = a.e(0).attachment_path(&hidden, 0).unwrap().unwrap();
    assert!(clear.exists() && clear.to_string_lossy().contains("cache"));
    assert_eq!(
        crypto_code(alex.send_offer(b.space_id.clone(), one_file(&clear, "clear.bin", None))),
        "secret_not_allowed"
    );

    // A new draft that the app says is hidden is refused by the core too, with a file or with a text
    // alone: nothing is staged, nothing is listed. The same drafts go when they are not hidden (above).
    let listed = alex.list_outgoing_offers(None).unwrap().len();
    let mut hidden_file = one_file(&path, "note.bin", None);
    hidden_file.secret = true;
    assert_eq!(
        crypto_code(alex.send_offer(b.space_id.clone(), hidden_file.clone())),
        "secret_not_allowed"
    );
    let hidden_text = FfiOfferDraft {
        files: vec![],
        text: Some("0000".into()),
        ..hidden_file
    };
    assert_eq!(
        crypto_code(alex.send_offer(b.space_id.clone(), hidden_text)),
        "secret_not_allowed"
    );
    assert_eq!(alex.list_outgoing_offers(None).unwrap().len(), listed);

    // A second offer, taken back; then the contact is blocked.
    let second = alex
        .send_offer(b.space_id.clone(), one_file(&path, "again.bin", None))
        .unwrap();
    alex.withdraw_offer(second.clone()).unwrap();
    assert_eq!(
        alex.outgoing_offer(second).unwrap().state,
        OfferStateKind::Withdrawn
    );
    alex.block_contact(b.space_id.clone()).unwrap();
    assert!(alex.list_contacts().unwrap().is_empty());
    assert_eq!(
        crypto_code(alex.send_offer(b.space_id.clone(), one_file(&path, "late.bin", None))),
        "not_accepted"
    );
}

#[test]
fn a_sent_offer_is_cleared_through_the_bindings_once_it_is_finished() {
    let (_clock, a, b) = world(1, 1);
    link_up(a.e(0), b.e(0));
    let alex = RustTomiCore::with_engine(a.e(0).clone());
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("devis.pdf");
    std::fs::write(&path, bytes(2000, 3)).unwrap();
    let id = alex
        .send_offer(b.space_id.clone(), one_file(&path, "devis.pdf", None))
        .unwrap();
    // Waiting for an answer: it must be withdrawn first, and it is still listed.
    assert_eq!(
        crypto_code(alex.dismiss_outgoing_offer(id.clone())),
        "offer_not_finished"
    );
    assert_eq!(alex.list_outgoing_offers(None).unwrap().len(), 1);
    alex.withdraw_offer(id.clone()).unwrap();
    alex.dismiss_outgoing_offer(id.clone()).unwrap();
    // Twice is fine; the offer is gone from every read.
    alex.dismiss_outgoing_offer(id.clone()).unwrap();
    assert!(alex.list_outgoing_offers(None).unwrap().is_empty());
    assert!(alex
        .list_outgoing_offers(Some(b.space_id.clone()))
        .unwrap()
        .is_empty());
    assert_eq!(
        crypto_code(alex.outgoing_offer(id.clone())),
        "offer_not_found"
    );
    assert_eq!(
        crypto_code(alex.dismiss_outgoing_offer(crate::crypto::format_uuid(&[9; 16]))),
        "offer_not_found"
    );
}
