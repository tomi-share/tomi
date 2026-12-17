//! The periodic pass (`Engine::maintenance`) and the contacts tables: a child of `tests`, so that
//! it shares its `World`.

use super::*;
use crate::contacts::OfferState;
use crate::contacts::{LedgerEntry, OfferPreview, OutcomeKind, LEDGER_RETENTION_MS};
use crate::runtime::store::{NewContactRequest, OutgoingBlob, OutgoingOfferRow, RequestState};
use crate::LocalKey;

const ALEX: [u8; 16] = [0xA1; 16];
const DAY: u64 = 86_400_000;

fn put_request(w: &World, offer: u8, expires_at_ms: u64) {
    let preview = OfferPreview {
        hidden: false,
        message: Default::default(),
        names: vec!["maintenance-quokka.pdf".into()],
        sizes: vec![10],
        count: 1,
        total_bytes: 10,
        keep_secs: None,
        sender_confirmed: true,
    };
    let key = LocalKey::generate().unwrap();
    w.e(1)
        .store
        .tx(|db| {
            db.put_contact_request(
                &key,
                &NewContactRequest {
                    offer_id: [offer; 16],
                    peer_space: ALEX,
                    sender_device: [0x5D; 32],
                    sender_confirmed: true,
                    created_at_ms: T0 as u64,
                    received_at_ms: T0 as u64,
                    expires_at_ms,
                    envelope: &[1, 2, 3],
                    preview: &preview,
                },
            )
        })
        .unwrap();
}

fn put_sent(w: &World, offer: u8, state: OfferState) {
    let key = LocalKey::generate().unwrap();
    let row = OutgoingOfferRow {
        hidden: false,
        message: Default::default(),
        message_blob: None,
        offer_id: [offer; 16],
        peer_space: ALEX,
        state,
        created_at_ms: T0 as u64,
        at_ms: T0 as u64,
        expires_at_ms: T0 as u64 + 7 * DAY,
        recipients: vec![[1; 32]],
        blobs: vec![OutgoingBlob {
            blob_id: format!("00000000-0000-4000-8000-00000000b1{offer:02x}"),
            size: 10,
        }],
        names: vec!["sent-heron.pdf".into()],
        total_bytes: 10,
        dismissed: false,
        has_staging: false,
        has_staging_payload: false,
    };
    w.e(1)
        .store
        .tx(|db| db.put_outgoing_offer(&key, &row))
        .unwrap();
}

fn sent_count(w: &World) -> i64 {
    w.e(1)
        .store
        .row_counts()
        .iter()
        .find(|(n, _)| n == "outgoing_offers")
        .unwrap()
        .1
}

fn state(w: &World, offer: u8) -> Option<RequestState> {
    w.e(1)
        .store
        .read(|db| db.contact_request(&[offer; 16]))
        .unwrap()
        .map(|r| r.state)
}

#[test]
fn maintenance_expires_requests_releases_lapsed_claims_and_forgets_after_30_days() {
    let w = World::new(2, 2);
    let t0 = T0 as u64;
    let ledger = |offer: u8, outcome, at_ms| {
        w.e(1)
            .store
            .tx(|db| {
                db.contact_ledger_record(
                    &ALEX,
                    &LedgerEntry {
                        offer_id: [offer; 16],
                        outcome,
                        at_ms,
                    },
                )
            })
            .unwrap();
    };
    // The ledger: one entry past 30 days, one inside.
    ledger(0xE1, OutcomeKind::Refused, t0 - 31 * DAY);
    ledger(0xE2, OutcomeKind::Refused, t0 - 29 * DAY);
    // Three requests: one that the relay drops in an hour, one claimed whose lease lapses, one later.
    put_sent(&w, 0xA1, OfferState::Accepted);
    put_sent(&w, 0xA2, OfferState::Pending);
    put_request(&w, 1, t0 + 3_600_000);
    put_request(&w, 2, t0 + 2 * DAY);
    put_request(&w, 3, t0 + 6 * DAY);
    let item = "00000000-0000-4000-8000-0000000000c1";
    w.e(1)
        .store
        .tx(|db| db.claim_contact_request(&[2; 16], item, t0 + 900_000))
        .unwrap();

    w.e(1).maintenance().unwrap();
    let entries = |w: &World| {
        w.e(1)
            .store
            .read(|db| db.contact_ledger_entries(&ALEX))
            .unwrap()
    };
    assert_eq!(entries(&w).len(), 1, "the 31 day old entry is gone");
    assert_eq!(state(&w, 1), Some(RequestState::Pending));

    w.clock.advance(3_600_001);
    w.e(1).maintenance().unwrap();
    assert_eq!(state(&w, 1), Some(RequestState::Expired));
    assert_eq!(
        state(&w, 2),
        Some(RequestState::Pending),
        "lease lapsed: released"
    );
    assert_eq!(state(&w, 3), Some(RequestState::Pending));
    let expired = w
        .e(1)
        .store
        .read(|db| db.contact_ledger_get(&ALEX, &[1; 16]))
        .unwrap()
        .unwrap();
    assert_eq!(expired.outcome, OutcomeKind::Expired);
    assert_eq!(entries(&w).len(), 2);

    // 7 days on: every offer reached its expiry; 30 more days: the ledger and the answered
    // requests are forgotten.
    w.clock.advance(7 * DAY as i64);
    w.e(1).maintenance().unwrap();
    assert_eq!(state(&w, 2), Some(RequestState::Expired));
    assert_eq!(state(&w, 3), Some(RequestState::Expired));
    assert!(entries(&w).len() >= 3);
    w.clock.advance(LEDGER_RETENTION_MS as i64 + 1);
    w.e(1).maintenance().unwrap();
    assert!(entries(&w).is_empty());
    // The offer sent that ended is forgotten with them; the one still pending stays.
    assert_eq!(sent_count(&w), 1);
    assert_eq!(state(&w, 1), None);
    assert_eq!(state(&w, 3), None);
}

#[test]
fn a_cleared_offer_is_forgotten_by_maintenance_30_days_after_it_was_cleared() {
    let w = World::new(2, 2);
    let key = LocalKey::generate().unwrap();
    let t0 = T0 as u64;
    let row = |offer: u8| OutgoingOfferRow {
        hidden: false,
        message: Default::default(),
        message_blob: None,
        offer_id: [offer; 16],
        peer_space: ALEX,
        state: OfferState::Accepted,
        created_at_ms: t0,
        at_ms: t0,
        expires_at_ms: t0 + 7 * DAY,
        recipients: vec![[1; 32]],
        blobs: vec![OutgoingBlob {
            blob_id: format!("00000000-0000-4000-8000-00000000b2{offer:02x}"),
            size: 10,
        }],
        names: vec!["cleared-otter.pdf".into()],
        total_bytes: 10,
        dismissed: false,
        has_staging: false,
        has_staging_payload: false,
    };
    w.e(1)
        .store
        .tx(|db| {
            db.put_outgoing_offer(&key, &row(0xC1))?;
            db.put_outgoing_offer(&key, &row(0xC2))
        })
        .unwrap();
    // Both ended 20 days ago; the person clears one of them now.
    w.clock.advance(20 * DAY as i64);
    let cleared_at = u64::try_from(w.clock.now_ms()).unwrap();
    w.e(1)
        .store
        .tx(|db| db.dismiss_outgoing_offer(&key, &[0xC1; 16], cleared_at))
        .unwrap();
    // 31 days after they ended, 11 after the clearing: the other offer goes, the tombstone does not.
    w.clock.advance(11 * DAY as i64);
    w.e(1).maintenance().unwrap();
    assert_eq!(
        sent_count(&w),
        1,
        "the tombstone counts its 30 days from the clearing"
    );
    // 30 days after the clearing it goes too.
    w.clock.advance(20 * DAY as i64);
    w.e(1).maintenance().unwrap();
    assert_eq!(sent_count(&w), 0);
}
