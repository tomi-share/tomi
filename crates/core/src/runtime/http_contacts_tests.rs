//! The contact calls of the HTTP client (`api-v1.md` §4.15) against canned answers: the routes, the
//! bodies, the `Authorization` of each call, the typed answers and the typed errors.
//!
//! The tests that talk to the local canned server are compiled in debug builds only (`cfg(debug_assertions)`):
//! the server speaks plain HTTP, which the client refuses in release builds. In release they are absent from
//! the run, never green without having run.
#![cfg_attr(not(debug_assertions), allow(unused))]

use super::tests::{reply, serve};
use super::*;

const SESSION: &str = "tms1.session-of-the-device";
const PEER: &str = "3f1c2a9e-7b64-4d0a-9c1e-5a8b2d4f6e01";
const BLOB: &str = "5c0d7a12-91be-4f3a-8d27-0e6b4c9a1f33";
const OFFER: &str = "a7e4b3c1-2d58-4e69-b0f1-6c3d9a8e5b72";
const ITEM: &str = "0b9f6d2e-4a17-4c85-9e30-d1f7a5c28b46";
const AT: &str = "2026-11-04T09:12:00.000Z";

fn ok(body: &str) -> String {
    reply("200 OK", "", body)
}

fn lower(r: &str) -> String {
    r.to_ascii_lowercase()
}

/// The body of a raw request.
fn body_of(r: &str) -> Value {
    let body = r.split("\r\n\r\n").nth(1).unwrap_or_default();
    serde_json::from_str(body).unwrap_or(Value::Null)
}

#[test]
#[cfg(debug_assertions)]
fn contact_calls_use_the_documented_routes_bodies_and_authentication() {
    let anchor_a = B64.encode([0xa1u8; 32]);
    let anchor_b = B64.encode([0xb1u8; 32]);
    let links = format!(
        r#"{{"links":[{{"peer_space_id":"{PEER}","own_anchor":"{anchor_a}","peer_anchor":"{anchor_b}","generation":3,"state":"registered","registered_at":"{AT}"}},{{"peer_space_id":"{OFFER}","own_anchor":"{anchor_a}","peer_anchor":"{anchor_b}","generation":1,"state":"from_the_future","registered_at":"{AT}"}}]}}"#
    );
    let inbox = format!(
        r#"{{"inbox_seq":9,"offers":[
          {{"offer_id":"{OFFER}","sender_space_id":"{PEER}","envelope":"{}","envelope_size":3,"blobs":[{{"blob_id":"{BLOB}","size":2048}}],"state":"claimed","claimed_by_me":true,"created_at":"{AT}","expires_at":"{AT}"}},
          {{"offer_id":"{ITEM}","sender_space_id":"{PEER}","envelope":"AAAA","envelope_size":3,"blobs":[],"state":"from_the_future","claimed_by_me":false,"created_at":"{AT}","expires_at":"{AT}"}}],
          "closed":[{{"offer_id":"{ITEM}","outcome":"refused"}},{{"offer_id":"{BLOB}","outcome":"from_the_future"}}]}}"#,
        B64.encode([1u8, 2, 3])
    );
    let sets = format!(
        r#"{{"n":4,"statements":["{}","{}"]}}"#,
        B64.encode([5u8; 9]),
        B64.encode([6u8; 9])
    );
    let (url, h) = serve(vec![
        reply(
            "201 Created",
            "",
            &format!(r#"{{"channel_id":"4821","state":"open","expires_at":"{AT}"}}"#),
        ),
        ok(&format!(
            r#"{{"pairing_token":"tmc1.joiner","expires_at":"{AT}"}}"#
        )),
        reply("201 Created", "", r#"{"index":3}"#),
        ok(&format!(
            r#"{{"state":"claimed","expires_at":"{AT}","messages":[{{"index":1,"side":"inviter","body":"AQID"}}]}}"#
        )),
        reply("204 No Content", "", ""),
        ok(r#"{"state":"removed"}"#),
        ok(&links),
        reply("201 Created", "", "{}"),
        ok("{}"),
        ok(&sets),
        ok(&sets),
        reply(
            "201 Created",
            "",
            &format!(
                r#"{{"blob_id":"{BLOB}","size":2048,"upload_offset":0,"complete":false,"attached":false,"expires_at":"{AT}"}}"#
            ),
        ),
        ok(&format!(
            r#"{{"blob_id":"{BLOB}","size":2048,"upload_offset":1024,"complete":false,"attached":false}}"#
        )),
        reply("204 No Content", "Upload-Offset: 1031\r\n", ""),
        reply("204 No Content", "", ""),
        reply(
            "201 Created",
            "",
            &format!(
                r#"{{"offer_id":"{OFFER}","created_at":"{AT}","expires_at":"2026-11-11T09:12:00.000Z"}}"#
            ),
        ),
        ok(&format!(
            r#"{{"offer_id":"{OFFER}","created_at":"{AT}","expires_at":"2026-11-11T09:12:00.000Z"}}"#
        )),
        ok(&format!(
            r#"{{"state":"not_accepted","created_at":"{AT}","expires_at":"{AT}"}}"#
        )),
        reply("204 No Content", "", ""),
        ok(&inbox),
        reply("206 Partial Content", "", "cdef"),
        ok(r#"{"lease_expires_at":"2026-11-04T09:27:00.000Z"}"#),
        reply("204 No Content", "", ""),
        ok(&format!(r#"{{"offer_id":"{OFFER}","item_id":"{ITEM}"}}"#)),
        reply("204 No Content", "", ""),
    ]);
    let t = HttpTransport::new(&url).unwrap();
    t.set_session_token(Some(SESSION.into()));

    // Channels: the inviter by its session, the other device by its token, the claim by nothing.
    let c = t.contact_create_channel().unwrap();
    assert_eq!(
        (c.channel_id.as_str(), c.state),
        ("4821", ChannelState::Open)
    );
    let claim = t.contact_claim_channel("4821").unwrap();
    assert_eq!(claim.pairing_token, "tmc1.joiner");
    assert!(!format!("{claim:?}").contains("tmc1.joiner"));
    let joiner = PairingAuth::Joiner(&claim.pairing_token);
    assert_eq!(
        t.contact_post_message("4821", joiner, &[1, 2, 3]).unwrap(),
        3
    );
    let got = t
        .contact_messages("4821", PairingAuth::Inviter, 3, 40)
        .unwrap();
    assert_eq!((got.state, got.messages.len()), (ChannelState::Claimed, 1));
    t.contact_close_channel("4821", PairingAuth::Inviter)
        .unwrap();

    // Links.
    let removed = ContactLinkRequest {
        own_anchor: [0xa1; 32],
        peer_anchor: [0xb1; 32],
        generation: 3,
        state: ContactLinkState::Removed,
    };
    assert_eq!(
        t.contact_put_link(PEER, &removed).unwrap(),
        ContactLinkState::Removed
    );
    let halves = t.contact_links().unwrap();
    // A state this build does not know is not a link for it.
    assert_eq!(halves.len(), 1);
    assert_eq!(
        (
            halves[0].peer_space_id.as_str(),
            halves[0].generation,
            halves[0].state
        ),
        (PEER, 3, ContactLinkState::Registered)
    );
    assert_eq!(halves[0].own_anchor, [0xa1; 32]);

    // Device sets: 201 is "created", 200 is "known already".
    assert!(t.contact_put_device_set(&[1, 2, 3]).unwrap().created);
    assert!(!t.contact_put_device_set(&[1, 2, 3]).unwrap().created);
    let peer_sets = t.contact_device_set(PEER).unwrap();
    assert_eq!(peer_sets.n, 4);
    assert_eq!(peer_sets.statements, vec![vec![5u8; 9], vec![6u8; 9]]);
    assert_eq!(t.contact_own_device_set().unwrap(), peer_sets);

    // Blobs.
    let b = t.contact_create_blob(PEER, BLOB, 2048).unwrap();
    assert_eq!((b.size, b.upload_offset, b.complete), (2048, 0, false));
    assert_eq!(
        t.contact_blob_status(PEER, BLOB).unwrap().upload_offset,
        1024
    );
    assert_eq!(
        t.contact_put_blob_part(PEER, BLOB, 1024, &[7; 7]).unwrap(),
        1031
    );
    t.contact_delete_blob(PEER, BLOB).unwrap();

    // Offers.
    let post = PostOffer {
        offer_id: OFFER.into(),
        envelope: vec![9, 9, 9],
        blob_ids: vec![BLOB.into()],
        message_blob_id: None,
    };
    assert!(!format!("{post:?}").contains("\"envelope\""));
    let posted = t.contact_post_offer(PEER, &post).unwrap();
    assert!(!posted.replayed);
    assert_eq!(posted.created_at_ms, ts_parse(AT).unwrap());
    assert!(t.contact_post_offer(PEER, &post).unwrap().replayed);
    let status = t.contact_offer_status(PEER, OFFER).unwrap();
    assert_eq!(status.state, SentOfferState::NotAccepted);
    t.contact_withdraw_offer(PEER, OFFER).unwrap();

    // Inbox: what this build does not know is left out.
    let inbox = t.contact_inbox().unwrap();
    assert_eq!(inbox.inbox_seq, 9);
    assert_eq!(inbox.offers.len(), 1);
    let o = &inbox.offers[0];
    assert_eq!(
        (
            o.offer_id.as_str(),
            o.sender_space_id.as_str(),
            o.state,
            o.claimed_by_me
        ),
        (OFFER, PEER, InboxOfferState::Claimed, true)
    );
    assert_eq!((o.envelope.clone(), o.envelope_size), (vec![1, 2, 3], 3));
    assert_eq!(
        o.blobs,
        vec![BlobRef {
            blob_id: BLOB.into(),
            size: 2048
        }]
    );
    assert_eq!(
        inbox.closed,
        vec![ClosedOffer {
            offer_id: ITEM.into(),
            outcome: ClosedOutcome::Refused
        }]
    );
    assert!(!format!("{o:?}").contains("AQID"));
    assert_eq!(t.contact_download(OFFER, BLOB, 2, 4).unwrap(), b"cdef");
    assert_eq!(
        t.contact_claim(OFFER).unwrap(),
        ts_parse("2026-11-04T09:27:00.000Z").unwrap()
    );
    t.contact_release(OFFER).unwrap();
    t.contact_commit(OFFER, ITEM).unwrap();
    t.contact_refuse(OFFER).unwrap();

    let seen = h.join().unwrap();
    let low: Vec<String> = seen.iter().map(|r| lower(r)).collect();
    let line = |i: usize| seen[i].lines().next().unwrap_or_default().to_owned();
    let auth_bearer = |i: usize| low[i].contains(&format!("authorization: bearer {SESSION}"));
    let routes = [
        "POST /v1/contacts/channels HTTP".to_owned(),
        "POST /v1/contacts/channels/4821/claim HTTP".to_owned(),
        "POST /v1/contacts/channels/4821/messages HTTP".to_owned(),
        "GET /v1/contacts/channels/4821/messages?after=3&wait=25 HTTP".to_owned(),
        "DELETE /v1/contacts/channels/4821 HTTP".to_owned(),
        format!("PUT /v1/contacts/links/{PEER} HTTP"),
        "GET /v1/contacts/links HTTP".to_owned(),
        "PUT /v1/contacts/device-set HTTP".to_owned(),
        "PUT /v1/contacts/device-set HTTP".to_owned(),
        format!("GET /v1/contacts/links/{PEER}/device-set HTTP"),
        "GET /v1/contacts/device-set HTTP".to_owned(),
        format!("POST /v1/contacts/links/{PEER}/blobs HTTP"),
        format!("GET /v1/contacts/links/{PEER}/blobs/{BLOB}/status HTTP"),
        format!("PATCH /v1/contacts/links/{PEER}/blobs/{BLOB} HTTP"),
        format!("DELETE /v1/contacts/links/{PEER}/blobs/{BLOB} HTTP"),
        format!("POST /v1/contacts/links/{PEER}/offers HTTP"),
        format!("POST /v1/contacts/links/{PEER}/offers HTTP"),
        format!("GET /v1/contacts/links/{PEER}/offers/{OFFER} HTTP"),
        format!("DELETE /v1/contacts/links/{PEER}/offers/{OFFER} HTTP"),
        "GET /v1/contacts/inbox HTTP".to_owned(),
        format!("GET /v1/contacts/inbox/{OFFER}/blobs/{BLOB} HTTP"),
        format!("POST /v1/contacts/inbox/{OFFER}/claim HTTP"),
        format!("POST /v1/contacts/inbox/{OFFER}/release HTTP"),
        format!("POST /v1/contacts/inbox/{OFFER}/commit HTTP"),
        format!("POST /v1/contacts/inbox/{OFFER}/refuse HTTP"),
    ];
    assert_eq!(seen.len(), routes.len());
    for (i, r) in routes.iter().enumerate() {
        assert!(line(i).starts_with(r.as_str()), "{i}: {} ≠ {r}", line(i));
        // Every call but the claim of a channel carries the session or the channel token, and never
        // a secret in the URL.
        assert!(
            !line(i).contains("tms1.") && !line(i).contains("tmc1."),
            "{}",
            line(i)
        );
        match i {
            1 => assert!(
                !low[i].contains("authorization"),
                "a claim carries no credential"
            ),
            2 => {
                assert!(low[i].contains("authorization: pairing tmc1.joiner"));
                assert!(!low[i].contains("bearer"));
            }
            _ => assert!(auth_bearer(i), "{i}: {}", line(i)),
        }
    }
    // Bodies.
    assert_eq!(body_of(&seen[2])["body"], "AQID");
    let put = body_of(&seen[5]);
    assert_eq!(put["own_anchor"], B64.encode([0xa1u8; 32]));
    assert_eq!(put["peer_anchor"], B64.encode([0xb1u8; 32]));
    assert_eq!(
        (put["generation"].clone(), put["state"].clone()),
        (json!(3), json!("removed"))
    );
    assert_eq!(body_of(&seen[7])["statement"], B64.encode([1u8, 2, 3]));
    assert_eq!(body_of(&seen[11]), json!({ "blob_id": BLOB, "size": 2048 }));
    // One part: the offset in the header, raw bytes, no JSON.
    assert!(low[13].contains("upload-offset: 1024"));
    assert!(low[13].contains("content-type: application/octet-stream"));
    assert!(seen[13].ends_with("\u{7}\u{7}\u{7}\u{7}\u{7}\u{7}\u{7}"));
    assert_eq!(
        body_of(&seen[15]),
        json!({ "offer_id": OFFER, "envelope": B64.encode([9u8; 3]), "blob_ids": [BLOB] })
    );
    // The download asks a range, nothing else.
    assert!(low[20].contains("range: bytes=2-5"));
    assert_eq!(body_of(&seen[23]), json!({ "item_id": ITEM }));
}

#[test]
#[cfg(debug_assertions)]
fn every_404_of_a_contact_route_is_the_same_answer_and_the_codes_are_typed() {
    let problem = |status: &str, body: &str| reply(status, "", body);
    let (url, h) = serve(vec![
        // Three different 404 bodies: a removed link, an unknown space, nothing at all.
        problem(
            "404 Not Found",
            r#"{"code":"not_found","detail":"removed"}"#,
        ),
        problem(
            "404 Not Found",
            r#"{"code":"space_gone","detail":"unknown space"}"#,
        ),
        problem("404 Not Found", ""),
        problem("409 Conflict", r#"{"code":"device_set_stale","n":7}"#),
        problem("409 Conflict", r#"{"code":"device_set_conflict","n":8}"#),
        problem("409 Conflict", r#"{"code":"recipient_not_capable"}"#),
        problem("409 Conflict", r#"{"code":"offer_claimed"}"#),
        problem("409 Conflict", r#"{"code":"offer_not_claimed"}"#),
        problem("409 Conflict", r#"{"code":"offer_closed"}"#),
        problem("409 Conflict", r#"{"code":"offer_limit"}"#),
        problem("409 Conflict", r#"{"code":"offer_id_conflict"}"#),
        problem("409 Conflict", r#"{"code":"link_conflict"}"#),
        problem(
            "409 Conflict",
            r#"{"code":"stale_key_epoch","key_epoch":3}"#,
        ),
        problem("409 Conflict", r#"{"code":"blob_incomplete"}"#),
        problem("409 Conflict", r#"{"code":"blob_attached"}"#),
        problem(
            "507 Insufficient Storage",
            r#"{"code":"inbox_full","scope":"recipient"}"#,
        ),
        problem("503 Service Unavailable", r#"{"code":"unavailable"}"#),
        // A 409 whose body is not a problem document.
        problem("409 Conflict", "not json"),
    ]);
    let t = HttpTransport::new(&url).unwrap();
    t.set_session_token(Some(SESSION.into()));
    let a = t.contact_create_blob(PEER, BLOB, 5).unwrap_err();
    let b = t.contact_blob_status(PEER, BLOB).unwrap_err();
    let c = t.contact_device_set(PEER).unwrap_err();
    assert_eq!(a, RelayError::api(404, "not_found"));
    assert_eq!(a, b, "removed, unknown and nothing at all read the same");
    assert_eq!(a, c);
    assert!(a.is_not_accepted());
    let f = |r: TResult<()>| r.unwrap_err().contact_failure().unwrap();
    let post = PostOffer {
        offer_id: OFFER.into(),
        envelope: vec![1],
        blob_ids: vec![BLOB.into()],
        message_blob_id: None,
    };
    assert_eq!(
        t.contact_post_offer(PEER, &post)
            .unwrap_err()
            .contact_failure(),
        Some(ContactFailure::DeviceSetStale { n: Some(7) })
    );
    assert_eq!(
        t.contact_put_device_set(&[1])
            .unwrap_err()
            .contact_failure(),
        Some(ContactFailure::DeviceSetConflict { n: Some(8) })
    );
    assert_eq!(
        t.contact_create_blob(PEER, BLOB, 1)
            .unwrap_err()
            .contact_failure(),
        Some(ContactFailure::RecipientNotCapable)
    );
    assert_eq!(
        f(t.contact_withdraw_offer(PEER, OFFER)),
        ContactFailure::OfferClaimed
    );
    assert_eq!(
        t.contact_download(OFFER, BLOB, 0, 1)
            .unwrap_err()
            .contact_failure(),
        Some(ContactFailure::OfferNotClaimed)
    );
    assert_eq!(f(t.contact_refuse(OFFER)), ContactFailure::OfferClosed);
    assert_eq!(
        t.contact_post_offer(PEER, &post)
            .unwrap_err()
            .contact_failure(),
        Some(ContactFailure::OfferLimit)
    );
    assert_eq!(
        t.contact_post_offer(PEER, &post)
            .unwrap_err()
            .contact_failure(),
        Some(ContactFailure::OfferIdConflict)
    );
    assert_eq!(
        t.contact_put_link(
            PEER,
            &ContactLinkRequest {
                own_anchor: [1; 32],
                peer_anchor: [2; 32],
                generation: 1,
                state: ContactLinkState::Registered
            }
        )
        .unwrap_err()
        .contact_failure(),
        Some(ContactFailure::LinkConflict)
    );
    assert_eq!(
        f(t.contact_commit(OFFER, ITEM)),
        ContactFailure::StaleKeyEpoch { key_epoch: Some(3) }
    );
    assert_eq!(
        t.contact_post_offer(PEER, &post)
            .unwrap_err()
            .contact_failure(),
        Some(ContactFailure::BlobIncomplete)
    );
    assert_eq!(
        t.contact_post_offer(PEER, &post)
            .unwrap_err()
            .contact_failure(),
        Some(ContactFailure::BlobAttached)
    );
    let full = t.contact_create_blob(PEER, BLOB, 1).unwrap_err();
    assert_eq!(
        full.contact_failure(),
        Some(ContactFailure::InboxFull {
            scope: Some("recipient".into())
        })
    );
    // A 5xx stays retryable, whatever the contact reading says.
    let down = t.contact_inbox().unwrap_err();
    assert!(down.is_retryable());
    assert_eq!(
        down.contact_failure(),
        Some(ContactFailure::Other {
            status: 503,
            code: "unavailable".into()
        })
    );
    // An answer without a code takes the class of its status.
    let odd = t.contact_refuse(OFFER).unwrap_err();
    assert_eq!(odd.code(), Some("http_409"));
    assert_eq!(h.join().unwrap().len(), 18);
    // Nothing reached the relay: no network at all is no reading.
    let offline = HttpTransport::new("http://127.0.0.1:9").unwrap();
    assert_eq!(offline.contact_inbox().unwrap_err().contact_failure(), None);
}

#[test]
#[cfg(debug_assertions)]
fn identifiers_are_checked_before_they_are_written_into_a_path() {
    // A server that must never be reached.
    let (url, h) = serve(Vec::new());
    let t = HttpTransport::new(&url).unwrap();
    t.set_session_token(Some(SESSION.into()));
    let evil = [
        "../links",
        "a/b",
        "",
        "3F1C2A9E-7B64-4D0A-9C1E-5A8B2D4F6E01",
        "3f1c2a9e7b644d0a9c1e5a8b2d4f6e01",
        "x?y=1",
    ];
    for bad in evil {
        for r in [
            t.contact_create_blob(bad, BLOB, 1).map(|_| ()),
            t.contact_create_blob(PEER, bad, 1).map(|_| ()),
            t.contact_blob_status(bad, BLOB).map(|_| ()),
            t.contact_delete_blob(PEER, bad),
            t.contact_offer_status(PEER, bad).map(|_| ()),
            t.contact_withdraw_offer(bad, OFFER),
            t.contact_device_set(bad).map(|_| ()),
            t.contact_download(bad, BLOB, 0, 1).map(|_| ()),
            t.contact_claim(bad).map(|_| ()),
            t.contact_release(bad),
            t.contact_commit(OFFER, bad),
            t.contact_refuse(bad),
            t.contact_put_blob_part(PEER, bad, 0, &[1]).map(|_| ()),
        ] {
            let e = r.unwrap_err();
            assert!(
                e.is_offline() && e.contact_failure().is_none(),
                "{bad}: {e}"
            );
        }
    }
    for bad in ["", "0", "00001", "12345", "a1", "../x"] {
        assert!(t.contact_claim_channel(bad).is_err(), "{bad}");
        assert!(t
            .contact_post_message(bad, PairingAuth::Inviter, &[1])
            .is_err());
        assert!(t.contact_messages(bad, PairingAuth::Inviter, 0, 0).is_err());
        assert!(t.contact_close_channel(bad, PairingAuth::Inviter).is_err());
    }
    assert!(h.join().unwrap().is_empty(), "nothing was sent");
    // A relay that answers an identifier of another form is a protocol error, not a path.
    let body = format!(
        r#"{{"inbox_seq":1,"offers":[{{"offer_id":"../x","sender_space_id":"{PEER}","envelope":"AAAA","envelope_size":3,"blobs":[],"state":"pending","created_at":"{AT}","expires_at":"{AT}"}}],"closed":[]}}"#
    );
    // The row is dropped on its own: the listing is still read.
    assert!(contact_inbox_from(&serde_json::from_str(&body).unwrap())
        .unwrap()
        .offers
        .is_empty());
}

#[test]
fn one_unreadable_row_of_the_inbox_hides_neither_the_others_nor_the_listing() {
    let good = |id: &str, env: &str| {
        format!(
            r#"{{"offer_id":"{id}","sender_space_id":"{PEER}","envelope":"{env}","envelope_size":3,"blobs":[],"state":"pending","created_at":"{AT}","expires_at":"{AT}"}}"#
        )
    };
    let long = "A".repeat(super::ENVELOPE_B64_MAX + 1);
    let rows = [
        good(OFFER, "AAAA"),
        good("../x", "AAAA"),
        good("b8f5c4d2-3e69-4f7a-8102-7d4eaab9f683", "!!not base64!!"),
        r#"{"offer_id":42}"#.to_owned(),
        good("c9a6d5e3-4f7a-4a8b-9213-8e5fbbca0794", &long),
        good("d0b7e6f4-508b-4b9c-a324-9f60ccdb18a5", "AAAA"),
    ];
    let body = format!(
        r#"{{"inbox_seq":9,"offers":[{}],"closed":[{{"offer_id":"../y","outcome":"accepted"}},{{"offer_id":"{OFFER}","outcome":"refused"}}]}}"#,
        rows.join(",")
    );
    let inbox = contact_inbox_from(&serde_json::from_str(&body).unwrap()).unwrap();
    let ids: Vec<&str> = inbox.offers.iter().map(|o| o.offer_id.as_str()).collect();
    assert_eq!(
        ids,
        [
            OFFER,
            "c9a6d5e3-4f7a-4a8b-9213-8e5fbbca0794",
            "d0b7e6f4-508b-4b9c-a324-9f60ccdb18a5"
        ]
    );
    // An envelope string longer than any envelope is not decoded: listed with no bytes and a size that
    // the engine refuses.
    let big = &inbox.offers[1];
    assert!(big.envelope.is_empty());
    assert!(big.envelope_size > crate::contacts::OFFER_ENVELOPE_MAX as u64);
    assert_eq!(inbox.closed.len(), 1);
    assert_eq!(inbox.inbox_seq, 9);
    // The longest legal text is still decoded.
    let max = "A".repeat(super::ENVELOPE_B64_MAX);
    let ok = contact_inbox_from(
        &serde_json::from_str(&format!(
            r#"{{"inbox_seq":1,"offers":[{}],"closed":[]}}"#,
            good(OFFER, &max)
        ))
        .unwrap(),
    )
    .unwrap();
    assert_eq!(ok.offers[0].envelope.len(), super::ENVELOPE_B64_MAX / 4 * 3);
}

#[test]
#[cfg(debug_assertions)]
fn a_download_that_ignores_the_range_is_refused_like_a_blob_of_the_log() {
    let (url, _h) = serve(vec![
        // 200 for a range that does not start at 0, and a body longer than asked.
        reply("200 OK", "", "abcdefgh"),
        reply("206 Partial Content", "", "abcdefgh"),
        // A relay that answers 200 with the whole (short) blob for a range from 0 is fine.
        reply("200 OK", "", "abc"),
    ]);
    let t = HttpTransport::new(&url).unwrap();
    t.set_session_token(Some(SESSION.into()));
    assert!(t
        .contact_download(OFFER, BLOB, 4, 4)
        .unwrap_err()
        .is_offline());
    assert!(t
        .contact_download(OFFER, BLOB, 0, 4)
        .unwrap_err()
        .is_offline());
    assert_eq!(t.contact_download(OFFER, BLOB, 0, 8).unwrap(), b"abc");
    // No bytes asked, nothing asked.
    assert_eq!(
        t.contact_download(OFFER, BLOB, 0, 0).unwrap(),
        Vec::<u8>::new()
    );
}

#[test]
fn a_set_of_statements_without_any_statement_is_a_protocol_error() {
    assert!(stored_device_sets(&json!({ "n": 1, "statements": [] })).is_err());
    assert!(stored_device_sets(&json!({ "n": 1 })).is_err());
    assert!(stored_device_sets(&json!({ "n": 1, "statements": ["***"] })).is_err());
    let one = stored_device_sets(&json!({ "n": 1, "statements": ["AQID"] })).unwrap();
    assert_eq!((one.n, one.statements), (1, vec![vec![1, 2, 3]]));
}

#[test]
fn a_link_half_needs_its_generation() {
    let half = |extra: Value| {
        let mut v = json!({
            "peer_space_id": PEER,
            "own_anchor": B64.encode([1u8; 32]),
            "peer_anchor": B64.encode([2u8; 32]),
            "state": "registered",
            "registered_at": AT,
        });
        v.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        v
    };
    let ok = contact_link_half(&half(json!({ "generation": 7 })))
        .unwrap()
        .unwrap();
    assert_eq!(ok.generation, 7);
    // No default of 1: a half without a generation is a malformed answer.
    assert!(contact_link_half(&half(json!({}))).is_err());
    assert!(contact_link_half(&half(json!({ "generation": "7" }))).is_err());
    assert!(contact_link_half(&half(json!({ "generation": -1 }))).is_err());
}

#[test]
#[cfg(debug_assertions)]
fn the_answers_of_an_upload_are_typed_so_that_the_caller_can_resume() {
    let (url, h) = serve(vec![
        reply(
            "409 Conflict",
            "",
            r#"{"code":"upload_offset_mismatch","upload_offset":1024}"#,
        ),
        reply("409 Conflict", "", r#"{"code":"blob_attached"}"#),
        reply("409 Conflict", "", r#"{"code":"blob_id_conflict"}"#),
    ]);
    let t = HttpTransport::new(&url).unwrap();
    t.set_session_token(Some(SESSION.into()));
    assert_eq!(
        t.contact_put_blob_part(PEER, BLOB, 0, &[1])
            .unwrap_err()
            .contact_failure(),
        Some(ContactFailure::UploadOffsetMismatch {
            upload_offset: Some(1024)
        })
    );
    assert_eq!(
        t.contact_put_blob_part(PEER, BLOB, 1024, &[1])
            .unwrap_err()
            .contact_failure(),
        Some(ContactFailure::BlobAttached)
    );
    assert_eq!(
        t.contact_create_blob(PEER, BLOB, 5)
            .unwrap_err()
            .contact_failure(),
        Some(ContactFailure::BlobIdConflict)
    );
    h.join().unwrap();
}
