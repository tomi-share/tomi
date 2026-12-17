//! The cases of the Android `RequestLogicTest` and `RequestsViewModelTest`, ported, and what is Windows's own
//! (what the window reads, what is refused to the popover is in `contacts.rs`).

use super::*;
use crate::add_contact::tests::Fake;
use crate::contacts::{ContactDevice, RequestFile, RequestPreview, RequestSender, SafetyCode};

const LEA: &str = "11111111-1111-4111-8111-111111111111";

fn preview(names: &[&str], keep: Option<u64>) -> RequestPreview {
    RequestPreview {
        message: OfferMessage::default(),
        files: names
            .iter()
            .map(|n| RequestFile {
                name: (*n).into(),
                size: 10,
            })
            .collect(),
        file_count: names.len() as u32,
        total_bytes: 10 * names.len() as u64,
        keep_suggestion_secs: keep,
        hidden: false,
        has_executable: false,
    }
}

fn sender(peer: &str, name: &str) -> RequestSender {
    RequestSender {
        peer_space_id: peer.into(),
        petname: name.into(),
        level: Some(VerificationLevel::InPerson),
    }
}

fn request(id: &str, status: RequestStatus, received_at: i64) -> ContactRequest {
    ContactRequest {
        offer_id: id.into(),
        from: Some(sender(LEA, "Léa")),
        status,
        received_at,
        expires_at: received_at + 1_000,
        handled_elsewhere: false,
        reason: None,
        item_id: None,
        preview: Some(preview(&["a.pdf"], None)),
    }
}

fn pending(id: &str, at: i64) -> ContactRequest {
    request(id, RequestStatus::Pending, at)
}

fn contact(peer: &str, name: &str, state: ContactLinkState) -> Contact {
    Contact {
        peer_space_id: peer.into(),
        petname: name.into(),
        presented_name: name.into(),
        state,
        level: Some(VerificationLevel::InPerson),
        favourite: false,
        blocked: false,
        last_used: None,
        safety_code: SafetyCode::new(""),
        devices: vec![ContactDevice {
            fingerprint: "A1B2".into(),
            capable: true,
            confirmed: true,
        }],
        needs_verification: false,
        can_send: true,
        can_send_hidden: true,
    }
}

fn ids<'a>(list: &[&'a ContactRequest]) -> Vec<&'a str> {
    list.iter().map(|r| r.offer_id.as_str()).collect()
}

// ---------------------------------------------------------------- the rules

#[test]
fn the_requests_are_newest_first_whatever_order_the_core_gave() {
    let all = vec![pending("old", 1), pending("new", 3), pending("mid", 2)];
    assert_eq!(ids(&newest_first(&all)), ["new", "mid", "old"]);
    // Equal times keep the order of the core.
    let tie = vec![pending("a", 5), pending("b", 5)];
    assert_eq!(ids(&newest_first(&tie)), ["a", "b"]);
}

#[test]
fn open_and_answered_are_two_sections_and_nothing_is_in_both() {
    let all = vec![
        pending("p", 5),
        request("acc", RequestStatus::Accepting, 4),
        request("done", RequestStatus::Accepted, 3),
        request("no", RequestStatus::Refused, 2),
        request("rej", RequestStatus::Rejected, 1),
        request("exp", RequestStatus::Expired, 0),
    ];
    assert_eq!(ids(&open(&all)), ["p", "acc"]);
    assert_eq!(ids(&answered(&all)), ["done", "no", "rej", "exp"]);
}

#[test]
fn the_counter_counts_only_what_waits_for_an_answer() {
    let all = vec![
        pending("a", 1),
        pending("b", 2),
        request("c", RequestStatus::Accepting, 3),
        request("d", RequestStatus::Accepted, 4),
        request("e", RequestStatus::Refused, 5),
        request("f", RequestStatus::Rejected, 6),
        request("g", RequestStatus::Expired, 7),
    ];
    assert_eq!(pending_count(&all), 2);
    assert_eq!(pending_count(&[]), 0);
}

#[test]
fn the_first_pending_request_is_expanded_and_the_others_collapsed() {
    let all = vec![pending("old", 1), pending("new", 2)];
    let open = open(&all);
    assert_eq!(expanded_id(&open, None), Some("new"));
    let view = build(&all, &[], None);
    let flags: Vec<_> = view
        .open
        .iter()
        .map(|c| (c.offer_id.as_str(), c.expanded))
        .collect();
    assert_eq!(flags, [("new", true), ("old", false)]);
}

#[test]
fn a_card_the_person_opened_stays_open_and_a_gone_one_falls_back_to_the_first() {
    let all = vec![pending("old", 1), pending("new", 2)];
    let open = open(&all);
    assert_eq!(expanded_id(&open, Some("old")), Some("old"));
    assert_eq!(expanded_id(&open, Some("gone")), Some("new"));
    assert_eq!(expanded_id(&[], Some("old")), None);
}

#[test]
fn a_request_being_accepted_is_expanded_when_it_is_the_only_one() {
    let all = vec![request("acc", RequestStatus::Accepting, 1)];
    let open = open(&all);
    assert_eq!(expanded_id(&open, None), Some("acc"));
    let card = &build(&all, &[], None).open[0];
    assert!(card.accepting && !card.can_accept && !card.can_refuse && !card.can_block);
}

#[test]
fn a_plain_request_from_a_contact_has_no_warning() {
    assert!(warnings(&pending("p", 1)).is_empty());
}

#[test]
fn a_program_in_the_files_warns() {
    let mut r = pending("p", 1);
    r.preview = Some(preview(&["a.pdf", "setup.EXE"], None));
    assert_eq!(warnings(&r), [RequestWarning::Executable]);
    let view = build(&[r], &[], None);
    let files: Vec<_> = view.open[0].files.iter().map(|f| f.program).collect();
    assert_eq!(files, [false, true]);
    // Only the last extension counts.
    let mut safe = pending("q", 1);
    safe.preview = Some(preview(&["invoice.exe.pdf"], None));
    assert!(warnings(&safe).is_empty());
}

#[test]
fn a_request_that_could_not_be_attributed_warns_as_an_unknown_sender() {
    let mut r = pending("p", 1);
    r.from = None;
    assert_eq!(warnings(&r), [RequestWarning::UnknownSender]);
}

#[test]
fn the_warnings_add_up_in_the_order_they_are_shown() {
    let mut r = pending("p", 1);
    r.preview = Some(preview(&["x.bat"], None));
    assert_eq!(warnings(&r), [RequestWarning::Executable]);
    // Nobody to blame for a program that came with no sender: the unknown sender comes first.
    r.from = None;
    assert_eq!(
        warnings(&r),
        [RequestWarning::UnknownSender, RequestWarning::Executable]
    );
}

#[test]
fn the_warnings_of_a_card_do_not_depend_on_what_the_person_did() {
    let mut r = pending("p", 1);
    r.preview = Some(preview(&["x.msi"], Some(60)));
    let before = build(&[r.clone()], &[], None).open[0].warnings.clone();
    // Ticked or not, expanded or collapsed: the same warnings.
    for chosen in [None, Some("p"), Some("other")] {
        assert_eq!(build(&[r.clone()], &[], chosen).open[0].warnings, before);
    }
    assert_eq!(before, [RequestWarning::Executable]);
}

#[test]
fn the_keep_time_applies_only_when_ticked_and_suggested() {
    let mut r = pending("p", 1);
    r.preview = Some(preview(&["a"], Some(3_600)));
    assert!(keep_applies(&r, true));
    assert!(!keep_applies(&r, false));
    // A tick without a suggestion never becomes an expiry.
    let plain = pending("q", 1);
    assert!(!keep_applies(&plain, true));
    let mut no_preview = pending("r", 1);
    no_preview.preview = None;
    assert!(!keep_applies(&no_preview, true));
}

#[test]
fn a_pending_request_can_be_accepted_refused_and_its_sender_blocked() {
    let r = pending("p", 1);
    assert!(can_accept(&r, false, false) && can_refuse(&r, false) && can_block(&r, false));
}

#[test]
fn accept_is_off_while_this_device_imports() {
    let r = request("p", RequestStatus::Accepting, 1);
    assert!(!can_accept(&r, false, false));
    assert!(!can_refuse(&r, false));
    assert!(!can_block(&r, false));
}

#[test]
fn accept_is_off_while_another_device_accepts_but_the_request_can_still_be_refused() {
    let mut r = pending("p", 1);
    r.handled_elsewhere = true;
    assert!(!can_accept(&r, false, false));
    assert!(can_refuse(&r, false) && can_block(&r, false));
}

#[test]
fn accept_is_off_for_a_suspended_contact() {
    let r = pending("p", 1);
    assert!(!can_accept(&r, true, false));
    assert!(can_refuse(&r, false));
    let suspended = contact(LEA, "Léa", ContactLinkState::Suspended);
    let card = &build(&[r], &[suspended], None).open[0];
    assert!(card.suspended && !card.can_accept && card.can_refuse);
}

#[test]
fn every_button_waits_while_a_call_of_the_screen_runs() {
    let r = pending("p", 1);
    assert!(!can_accept(&r, false, true));
    assert!(!can_refuse(&r, true));
    assert!(!can_block(&r, true));
}

#[test]
fn a_request_that_could_not_be_attributed_cannot_be_accepted() {
    let mut r = pending("p", 1);
    r.from = None;
    assert!(!can_accept(&r, false, false));
    assert!(can_refuse(&r, false));
}

#[test]
fn a_request_without_a_contact_has_no_one_to_block() {
    let mut r = pending("p", 1);
    r.from = None;
    assert!(!can_block(&r, false));
    let card = &build(&[r], &[], None).open[0];
    assert!(card.sender.is_none() && !card.can_block);
}

#[test]
fn an_answered_request_reads_as_what_it_became() {
    assert_eq!(
        answered_line(&request("a", RequestStatus::Accepted, 1)),
        AnsweredLine::Accepted
    );
    assert_eq!(
        answered_line(&request("a", RequestStatus::Refused, 1)),
        AnsweredLine::Refused
    );
    assert_eq!(
        answered_line(&request("a", RequestStatus::Expired, 1)),
        AnsweredLine::Expired
    );
}

#[test]
fn every_automatic_refusal_reads_the_same() {
    for reason in [
        "offer_signature_invalid",
        "offer_stale",
        "offer_replayed",
        "offer_malformed",
        "offer_secret_refused",
        "anything",
    ] {
        let mut r = request("a", RequestStatus::Rejected, 1);
        r.reason = Some(reason.into());
        assert_eq!(
            answered_line(&r),
            AnsweredLine::RejectedUnverified,
            "{reason}"
        );
    }
}

#[test]
fn a_hidden_request_says_so_and_names_nothing() {
    let mut r = pending("p", 1);
    r.preview = Some(RequestPreview {
        file_count: 2,
        total_bytes: 2_300_000,
        hidden: true,
        has_executable: true,
        ..preview(&[], None)
    });
    let card = &build(&[r], &[], None).open[0];
    assert!(card.hidden && card.message.is_empty() && card.files.is_empty());
    assert_eq!((card.file_count, card.total_bytes), (2, 2_300_000));
    // The warning is there although the names are not.
    assert_eq!(card.warnings, [RequestWarning::Executable]);
    // It is answered like any other.
    assert!(card.can_accept && card.can_refuse && card.can_block);
    // An ordinary one is not marked.
    let mut plain = pending("q", 2);
    plain.preview = Some(preview(&["a.pdf"], None));
    let card = &build(&[plain], &[], None).open[0];
    assert!(!card.hidden && card.file_count == 1 && card.warnings.is_empty());
}

#[test]
fn a_request_closed_with_its_contact_reads_as_a_refusal() {
    // A local refusal with no reason is what a removed or blocked contact leaves behind.
    assert_eq!(
        answered_line(&request("a", RequestStatus::Rejected, 1)),
        AnsweredLine::Refused
    );
}

#[test]
fn the_footer_limits_are_the_ones_of_the_spec() {
    let v = build(&[], &[], None);
    assert_eq!((v.max_pending_per_contact, v.offer_lifetime_days), (5, 7));
}

#[test]
fn a_request_another_device_is_accepting_has_its_own_message() {
    assert_eq!(
        failure_code(ContactFailure::Claimed),
        "error.request_claimed"
    );
}

#[test]
fn a_transfer_that_ended_reads_already_over_not_not_accepted() {
    for f in [
        ContactFailure::OfferExpired,
        ContactFailure::Closed,
        ContactFailure::OfferNotFound,
        ContactFailure::NotAccepted,
    ] {
        assert_eq!(failure_code(f), "error.contact_offer_over", "{f:?}");
    }
}

#[test]
fn the_other_failures_keep_their_usual_message() {
    for f in [
        ContactFailure::Network,
        ContactFailure::Suspended,
        ContactFailure::FileInvalid,
        ContactFailure::Unexpected,
    ] {
        assert_eq!(failure_code(f), f.app_code());
    }
    let e = request_error(ContactFailure::Claimed);
    assert_eq!(e.code, "error.request_claimed");
    assert_eq!(e.params, serde_json::json!({ "reason": "claimed" }));
}

// ---------------------------------------------------------------- the answers

fn fake_with(requests: Vec<ContactRequest>, contacts: Vec<Contact>) -> std::sync::Arc<Fake> {
    let fake = Fake::new();
    fake.with(|s| {
        s.requests = requests;
        s.listed = contacts;
    });
    fake
}

#[tokio::test]
async fn the_screen_is_empty_and_says_so_when_the_contacts_are_not_available() {
    let v = RequestsView::unavailable();
    assert!(!v.available && v.open.is_empty() && v.answered.is_empty() && v.pending_count == 0);
    // And through the core: what it reads is what is drawn.
    let fake = fake_with(
        vec![pending("p", 1)],
        vec![contact(LEA, "Léa", ContactLinkState::Active)],
    );
    let v = view(&*fake, None).await.unwrap();
    assert!(v.available);
    assert_eq!((v.pending_count, v.open.len(), v.answered.len()), (1, 1, 0));
}

#[tokio::test]
async fn accept_asks_for_no_expiry_by_default() {
    let mut r = pending("p", 1);
    r.preview = Some(preview(&["a.pdf"], Some(3_600)));
    let fake = fake_with(vec![r], vec![contact(LEA, "Léa", ContactLinkState::Active)]);
    fake.with(|s| s.accept_result = Some(Ok("item-1".into())));
    assert_eq!(accept(&*fake, "p", false).await.unwrap(), "item-1");
    assert!(
        fake.log().contains(&"accept:p:false".to_string()),
        "{:?}",
        fake.log()
    );
}

#[tokio::test]
async fn accept_keeps_the_suggestion_only_when_the_box_is_ticked() {
    let mut r = pending("p", 1);
    r.preview = Some(preview(&["a.pdf"], Some(3_600)));
    let fake = fake_with(vec![r], vec![contact(LEA, "Léa", ContactLinkState::Active)]);
    fake.with(|s| s.accept_result = Some(Ok("item-1".into())));
    accept(&*fake, "p", true).await.unwrap();
    assert!(fake.log().contains(&"accept:p:true".to_string()));
}

#[tokio::test]
async fn a_ticked_box_without_a_suggestion_never_becomes_an_expiry() {
    let fake = fake_with(
        vec![pending("p", 1)],
        vec![contact(LEA, "Léa", ContactLinkState::Active)],
    );
    fake.with(|s| s.accept_result = Some(Ok("item-1".into())));
    accept(&*fake, "p", true).await.unwrap();
    assert!(fake.log().contains(&"accept:p:false".to_string()));
}

#[tokio::test]
async fn accepting_one_request_does_not_accept_the_others() {
    let fake = fake_with(
        vec![pending("a", 1), pending("b", 2)],
        vec![contact(LEA, "Léa", ContactLinkState::Active)],
    );
    fake.with(|s| s.accept_result = Some(Ok("item".into())));
    accept(&*fake, "a", false).await.unwrap();
    let accepts: Vec<_> = fake
        .log()
        .into_iter()
        .filter(|l| l.starts_with("accept:"))
        .collect();
    assert_eq!(accepts, ["accept:a:false"]);
}

#[tokio::test]
async fn nothing_is_accepted_that_the_card_would_not_let_the_person_accept() {
    // A suspended contact.
    let fake = fake_with(
        vec![pending("p", 1)],
        vec![contact(LEA, "Léa", ContactLinkState::Suspended)],
    );
    assert_eq!(
        accept(&*fake, "p", false).await.unwrap_err(),
        ContactFailure::Suspended
    );
    // Another device is accepting it.
    let mut elsewhere = pending("p", 1);
    elsewhere.handled_elsewhere = true;
    let fake2 = fake_with(
        vec![elsewhere],
        vec![contact(LEA, "Léa", ContactLinkState::Active)],
    );
    assert_eq!(
        accept(&*fake2, "p", false).await.unwrap_err(),
        ContactFailure::Claimed
    );
    // Nobody sent it.
    let mut unknown = pending("p", 1);
    unknown.from = None;
    let fake3 = fake_with(vec![unknown], vec![]);
    assert_eq!(
        accept(&*fake3, "p", false).await.unwrap_err(),
        ContactFailure::Unexpected
    );
    // Already answered, or gone.
    let fake4 = fake_with(
        vec![request("p", RequestStatus::Accepted, 1)],
        vec![contact(LEA, "Léa", ContactLinkState::Active)],
    );
    assert_eq!(
        accept(&*fake4, "p", false).await.unwrap_err(),
        ContactFailure::Closed
    );
    assert_eq!(
        accept(&*fake4, "nope", false).await.unwrap_err(),
        ContactFailure::OfferNotFound
    );
    for f in [&fake, &fake2, &fake3, &fake4] {
        assert!(
            !f.log().iter().any(|l| l.starts_with("accept:")),
            "{:?}",
            f.log()
        );
    }
}

#[tokio::test]
async fn a_failure_of_the_core_is_returned_and_leaves_the_request_where_it_was() {
    let fake = fake_with(
        vec![pending("p", 1)],
        vec![contact(LEA, "Léa", ContactLinkState::Active)],
    );
    for failure in [
        ContactFailure::Claimed,
        ContactFailure::Network,
        ContactFailure::OfferExpired,
    ] {
        fake.with(|s| s.accept_result = Some(Err(failure)));
        assert_eq!(accept(&*fake, "p", false).await.unwrap_err(), failure);
        // Still there, still pending: the core owns the state.
        let v = view(&*fake, None).await.unwrap();
        assert_eq!(v.pending_count, 1);
    }
}

#[tokio::test]
async fn refuse_answers_the_request_and_nothing_else() {
    let fake = fake_with(
        vec![pending("p", 1)],
        vec![contact(LEA, "Léa", ContactLinkState::Active)],
    );
    fake.with(|s| s.refuse_result = Some(Ok(())));
    refuse(&*fake, "p").await.unwrap();
    assert_eq!(fake.log(), ["refuse:p"]);
}

#[tokio::test]
async fn block_refuses_the_request_then_blocks_its_sender() {
    let fake = fake_with(
        vec![pending("p", 1)],
        vec![contact(LEA, "Léa", ContactLinkState::Active)],
    );
    fake.with(|s| {
        s.refuse_result = Some(Ok(()));
        s.block_result = Some(Ok(()));
    });
    block(&*fake, "p").await.unwrap();
    // The refusal comes first, so that the sender reads "not accepted" even if the block cannot reach the relay.
    assert_eq!(fake.log(), ["refuse:p".to_string(), format!("block:{LEA}")]);
}

#[tokio::test]
async fn a_refusal_that_fails_does_not_keep_the_block_from_going_through() {
    let fake = fake_with(
        vec![pending("p", 1)],
        vec![contact(LEA, "Léa", ContactLinkState::Active)],
    );
    fake.with(|s| {
        s.refuse_result = Some(Err(ContactFailure::Network));
        s.block_result = Some(Ok(()));
    });
    block(&*fake, "p").await.unwrap();
    assert!(fake.log().contains(&format!("block:{LEA}")));
    // A block that fails is the failure of the call.
    fake.with(|s| s.block_result = Some(Err(ContactFailure::Network)));
    assert_eq!(
        block(&*fake, "p").await.unwrap_err(),
        ContactFailure::Network
    );
}

#[tokio::test]
async fn a_request_without_a_contact_has_no_one_to_block_through_the_core_either() {
    let mut r = pending("p", 1);
    r.from = None;
    let fake = fake_with(vec![r], vec![]);
    assert_eq!(
        block(&*fake, "p").await.unwrap_err(),
        ContactFailure::ContactNotFound
    );
    assert!(
        fake.log().is_empty(),
        "nothing was refused or blocked: {:?}",
        fake.log()
    );
    // Nor one that was answered already.
    let fake = fake_with(
        vec![request("p", RequestStatus::Refused, 1)],
        vec![contact(LEA, "Léa", ContactLinkState::Active)],
    );
    assert_eq!(
        block(&*fake, "p").await.unwrap_err(),
        ContactFailure::Closed
    );
    assert!(fake.log().is_empty());
}

#[tokio::test]
async fn dismiss_forgets_an_answered_request() {
    let fake = fake_with(vec![request("p", RequestStatus::Accepted, 1)], vec![]);
    dismiss(&*fake, "p").await.unwrap();
    assert_eq!(fake.log(), ["dismiss:p"]);
}

// ---------------------------------------------------------------- nothing leaks

#[test]
fn no_view_prints_a_name_or_a_file() {
    let mut r = pending("p", 1);
    r.preview = Some(preview(&["devis-mars.pdf", "setup.exe"], Some(60)));
    let a = request("a", RequestStatus::Accepted, 0);
    let view = build(&[r.clone(), a], &[], None);
    let shown = format!(
        "{view:?} {:?} {:?}",
        view.open[0].files, view.open[0].sender
    );
    for secret in ["Léa", "devis-mars", "setup.exe", "a.pdf"] {
        assert!(!shown.contains(secret), "{secret} in {shown}");
    }
    // What the window reads has them, and no code, no key.
    let json = serde_json::to_string(&view).unwrap();
    assert!(json.contains("devis-mars.pdf") && json.contains("Léa"));
    assert!(
        !json.contains(LEA),
        "the id of a contact's space is not drawn: {json}"
    );
    for forbidden in ["safety", "ed25519", "key"] {
        assert!(!json.contains(forbidden), "{forbidden} in {json}");
    }
}

#[test]
fn a_card_shows_the_message_sent_with_the_files_or_alone() {
    let message = OfferMessage {
        title: Some("Devis".into()),
        text: Some("Voici le **devis**".into()),
        markdown: true,
        url: Some("https://example.org/devis".into()),
    };
    let mut r = pending("p", 1);
    r.preview = Some(RequestPreview {
        message: message.clone(),
        ..preview(&["a.pdf"], None)
    });
    let card = &build(&[r], &[], None).open[0];
    assert_eq!(card.message, message);
    assert_eq!(card.files.len(), 1);
    // A message alone: no file, and it can be accepted like any other request.
    let mut alone = pending("q", 2);
    alone.preview = Some(RequestPreview {
        message: OfferMessage {
            text: Some("12 rue des Lilas".into()),
            ..OfferMessage::default()
        },
        ..preview(&[], None)
    });
    let card = &build(&[alone], &[], None).open[0];
    assert!(card.files.is_empty());
    assert_eq!(card.total_bytes, 0);
    assert_eq!(card.message.text.as_deref(), Some("12 rue des Lilas"));
    assert!(!card.message.markdown);
    assert!(card.can_accept);
    // Files only: an empty message.
    let mut files = pending("f", 3);
    files.preview = Some(preview(&["a.pdf"], None));
    assert!(build(&[files], &[], None).open[0].message.is_empty());
    // What a card prints holds none of it.
    let mut r = pending("p", 1);
    r.preview = Some(RequestPreview {
        message,
        ..preview(&["a.pdf"], None)
    });
    let printed = format!("{:?}", build(&[r], &[], None));
    assert!(
        !printed.contains("Devis") && !printed.contains("example.org"),
        "{printed}"
    );
}

#[test]
fn the_card_says_everything_the_window_needs_in_camel_case() {
    let mut r = pending("p", 1);
    r.preview = Some(preview(&["a.pdf"], Some(3_600)));
    let json = serde_json::to_value(build(&[r], &[], None)).unwrap();
    let card = &json["open"][0];
    for key in [
        "offerId",
        "sender",
        "accepting",
        "message",
        "files",
        "fileCount",
        "totalBytes",
        "hidden",
        "receivedAt",
        "expiresAt",
        "keepSuggestionSecs",
        "handledElsewhere",
        "warnings",
        "suspended",
        "expanded",
        "canAccept",
        "canRefuse",
        "canBlock",
    ] {
        assert!(card.get(key).is_some(), "{key}");
    }
    assert_eq!(card["keepSuggestionSecs"], 3_600);
    assert_eq!(json["pendingCount"], 1);
    assert_eq!(json["maxPendingPerContact"], 5);
}
