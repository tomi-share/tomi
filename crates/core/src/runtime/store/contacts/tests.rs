//! Tests of the persistence of contacts (schema v5): migrations, round trips, what is sealed at
//! rest, and the states that change together.

use super::super::*;
use super::*;
use crate::contacts::{DeviceSetEntry, FLAG_CONTACT_CAPABLE};
use crate::device::DeviceKeys;

const ALEX: [u8; 16] = [0xA1; 16];
const LEA: [u8; 16] = [0xB2; 16];
const OFFER_1: [u8; 16] = [0x11; 16];
const OFFER_2: [u8; 16] = [0x22; 16];
const OFFER_3: [u8; 16] = [0x33; 16];
const OFFER_4: [u8; 16] = [0x44; 16];
const OFFER_5: [u8; 16] = [0x55; 16];
const OFFER_6: [u8; 16] = [0x66; 16];
const ITEM_ID: &str = "00000000-0000-4000-8000-0000000000c1";
const DAY: u64 = 86_400_000;
const NOW: u64 = 1_793_836_800_000;

fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::open(
        &dir.path().join("tomi.db"),
        &dir.path().join("files"),
        &[7u8; 32],
    )
    .unwrap();
    (dir, s)
}

fn lsk() -> LocalKey {
    LocalKey::generate().unwrap()
}

fn version(s: &Store) -> i64 {
    s.read(|d| {
        Ok(d.conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?)
    })
    .unwrap()
}

fn link(peer: [u8; 16], petname: &str) -> ContactLinkRow {
    ContactLinkRow {
        peer_space: peer,
        peer_anchor: [peer[0]; 32],
        own_anchor: [0x0F; 32],
        petname: petname.into(),
        presented_name: "Léa Presented".into(),
        status: LinkState::Active,
        generation: 1,
        at_ms: NOW,
        level: Some(VerificationLevel::InPerson),
        favourite: false,
        last_used_ms: None,
        blocked: false,
        statement: Some(format!("signed statement for {petname}").into_bytes()),
    }
}

fn preview(names: &[&str]) -> OfferPreview {
    OfferPreview {
        hidden: false,
        message: Default::default(),
        names: names.iter().map(|n| (*n).to_owned()).collect(),
        sizes: (1..=names.len() as u64).map(|n| n * 1000).collect(),
        count: names.len(),
        total_bytes: (1..=names.len() as u64).map(|n| n * 1000).sum(),
        keep_secs: Some(3600),
        sender_confirmed: true,
    }
}

fn request<'a>(
    offer: [u8; 16],
    peer: [u8; 16],
    envelope: &'a [u8],
    p: &'a OfferPreview,
    expires: u64,
) -> NewContactRequest<'a> {
    NewContactRequest {
        offer_id: offer,
        peer_space: peer,
        sender_device: [0x5D; 32],
        sender_confirmed: true,
        created_at_ms: NOW - 1000,
        received_at_ms: NOW,
        expires_at_ms: expires,
        envelope,
        preview: p,
    }
}

fn outgoing(offer: [u8; 16], names: &[&str]) -> OutgoingOfferRow {
    OutgoingOfferRow {
        hidden: false,
        message: Default::default(),
        message_blob: None,
        offer_id: offer,
        peer_space: ALEX,
        state: OfferState::Uploading,
        created_at_ms: NOW,
        at_ms: NOW,
        expires_at_ms: NOW + 7 * DAY,
        recipients: vec![[0x01; 32], [0x02; 32]],
        blobs: names
            .iter()
            .enumerate()
            .map(|(i, _)| OutgoingBlob {
                blob_id: format!("00000000-0000-4000-8000-00000000b10{i}"),
                size: 1000 + i as u64,
            })
            .collect(),
        names: names.iter().map(|n| (*n).to_owned()).collect(),
        total_bytes: (0..names.len() as u64).map(|i| 1000 + i).sum(),
        dismissed: false,
        has_staging: false,
        has_staging_payload: false,
    }
}

fn device_set(space: [u8; 16], n: u64, signer: &DeviceKeys, all: &[&DeviceKeys]) -> DeviceSet {
    let entries: Vec<DeviceSetEntry> = all
        .iter()
        .map(|k| DeviceSetEntry {
            ed25519: k.ed_public(),
            x25519: k.x_public(),
            flags: FLAG_CONTACT_CAPABLE,
        })
        .collect();
    DeviceSet::sign(signer, &space, n, NOW, &entries).unwrap()
}

fn accepted(set: &DeviceSet) -> AcceptedSet {
    AcceptedSet::from_wire(set.to_bytes()).unwrap()
}

// ---------------------------------------------------------------------------
// Migrations
// ---------------------------------------------------------------------------

const CONTACT_TABLES: [&str; 6] = [
    "contact_links",
    "contact_devices",
    "contact_ledger",
    "contact_requests",
    "outgoing_offers",
    "outgoing_offer_blobs",
];

fn has_contact_tables(s: &Store) -> bool {
    let counts = s.row_counts();
    CONTACT_TABLES
        .iter()
        .all(|t| counts.iter().any(|(n, c)| n == t && *c == 0))
}

#[test]
fn a_version_4_database_migrates_to_the_current_schema_and_keeps_its_data() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("v4.db");
    let pinned = "00000000-0000-4000-8000-0000000000bb";
    {
        let c = Connection::open(&db).unwrap();
        c.execute_batch(&format!(
            "BEGIN;{SCHEMA_V1}{MIGRATE_V2}{MIGRATE_V3}{MIGRATE_V4}PRAGMA user_version = 4;COMMIT;"
        ))
        .unwrap();
        c.execute(
            "INSERT INTO pins (item_id, pinned, at_ms) VALUES (?1,1,5)",
            [pinned],
        )
        .unwrap();
        c.execute(
            "INSERT INTO outbox (kind, created_at_ms) VALUES ('attachment_tombstone', 1)",
            [],
        )
        .unwrap();
    }
    let s = Store::open(&db, &dir.path().join("f"), &[1u8; 32]).unwrap();
    assert_eq!(version(&s), SCHEMA_VERSION);
    assert!(has_contact_tables(&s));
    assert!(s.read(|d| d.pin_book()).unwrap().is_pinned(pinned));
    assert_eq!(s.read(|d| d.pending_ops()).unwrap().len(), 1);
    // The new tables work, and the database reopens as it is.
    let k = lsk();
    s.tx(|d| d.put_contact_link(&k, &link(ALEX, "Alex")))
        .unwrap();
    drop(s);
    let s = Store::open(&db, &dir.path().join("f"), &[1u8; 32]).unwrap();
    assert_eq!(s.read(|d| d.contact_links(&k)).unwrap().len(), 1);
    // The two columns a received offer needs (`reason`, `attributed`) come with the same migration.
    let env = vec![1u8, 2, 3];
    let p = preview(&["v4.txt"]);
    s.tx(|d| d.put_contact_request(&k, &request(OFFER_1, ALEX, &env, &p, NOW + 7 * DAY)))
        .unwrap();
    s.tx(|d| {
        d.put_unattributed_refusal(&UnattributedRefusal {
            offer_id: OFFER_2,
            peer_space: ALEX,
            created_at_ms: NOW,
            received_at_ms: NOW,
            expires_at_ms: NOW + 7 * DAY,
            reason: "offer_malformed",
        })
    })
    .unwrap();
    let first = s.read(|d| d.contact_request(&OFFER_1)).unwrap().unwrap();
    assert!(first.attributed && first.reason.is_none());
    let second = s.read(|d| d.contact_request(&OFFER_2)).unwrap().unwrap();
    assert!(!second.attributed);
    assert_eq!(second.reason.as_deref(), Some("offer_malformed"));
}

#[test]
fn a_database_from_any_older_version_reaches_the_current_schema() {
    for v in 1..=3 {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("old.db");
        {
            // The schema of version `v`: v1 plus the migrations below `v`.
            let upto = match v {
                1 => String::new(),
                2 => MIGRATE_V2.to_owned(),
                _ => format!("{MIGRATE_V2}{MIGRATE_V3}"),
            };
            Connection::open(&db)
                .unwrap()
                .execute_batch(&format!(
                    "BEGIN;{SCHEMA_V1}{upto}PRAGMA user_version = {v};COMMIT;"
                ))
                .unwrap();
        }
        let s = Store::open(&db, &dir.path().join("f"), &[1u8; 32]).unwrap();
        assert_eq!(version(&s), SCHEMA_VERSION, "from v{v}");
        assert!(has_contact_tables(&s), "from v{v}");
    }
}

#[test]
fn a_fresh_database_has_the_contact_tables() {
    let (_d, s) = store();
    assert_eq!(version(&s), SCHEMA_VERSION);
    assert_eq!(SCHEMA_VERSION, 9);
    assert!(has_contact_tables(&s));
}

#[test]
fn a_database_from_a_newer_schema_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("future.db");
    drop(Store::open(&db, &dir.path().join("f"), &[1u8; 32]).unwrap());
    Connection::open(&db)
        .unwrap()
        .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
        .unwrap();
    let err = Store::open(&db, &dir.path().join("f"), &[1u8; 32]).unwrap_err();
    assert!(
        matches!(&err, CoreError::Storage { reason } if reason.contains("newer than this build")),
        "{err:?}"
    );
}

// ---------------------------------------------------------------------------
// Round trips
// ---------------------------------------------------------------------------

#[test]
fn a_link_round_trips_and_a_merge_keeps_the_local_flags_and_the_device_sets() {
    let (_d, s) = store();
    let k = lsk();
    let mut row = link(ALEX, "Alex");
    row.favourite = true;
    row.level = Some(VerificationLevel::Remote);
    s.tx(|d| d.put_contact_link(&k, &row)).unwrap();
    assert_eq!(s.read(|d| d.contact_link(&k, &ALEX)).unwrap().unwrap(), row);
    assert_eq!(s.read(|d| d.contact_link(&k, &LEA)).unwrap(), None);

    // A level of "none" and no statement.
    let mut bare = link(LEA, "Léa");
    bare.level = None;
    bare.statement = None;
    s.tx(|d| d.put_contact_link(&k, &bare)).unwrap();
    assert_eq!(s.read(|d| d.contact_link(&k, &LEA)).unwrap().unwrap(), bare);
    assert_eq!(s.read(|d| d.contact_links(&k)).unwrap().len(), 2);

    // The device sets, then a merge of the record (new petname, removed) that must keep both the
    // local flags and the device sets.
    let (a, b) = (
        DeviceKeys::generate().unwrap(),
        DeviceKeys::generate().unwrap(),
    );
    let set = device_set(ALEX, 1, &a, &[&a, &b]);
    let trust = LinkTrust::Active(accepted(&set));
    s.tx(|d| {
        d.put_link_trust(&ALEX, &trust)?;
        d.set_contact_last_used(&ALEX, NOW + 5)?;
        d.set_contact_blocked(&ALEX, true)?;
        Ok(())
    })
    .unwrap();
    let mut merged = row.clone();
    merged.petname = "Alex (work)".into();
    merged.status = LinkState::Removed;
    merged.generation = 2;
    s.tx(|d| d.put_contact_link(&k, &merged)).unwrap();
    let got = s.read(|d| d.contact_link(&k, &ALEX)).unwrap().unwrap();
    assert_eq!(got.petname, "Alex (work)");
    assert_eq!((got.status, got.generation), (LinkState::Removed, 2));
    assert_eq!(got.last_used_ms, Some(NOW + 5));
    assert!(got.blocked);
    assert_eq!(s.read(|d| d.link_trust(&ALEX)).unwrap(), Some(trust));

    // The last use never goes back; an unknown link is reported, not created.
    assert!(s.read(|d| d.set_contact_last_used(&ALEX, 1)).unwrap());
    assert_eq!(
        s.read(|d| d.contact_link(&k, &ALEX))
            .unwrap()
            .unwrap()
            .last_used_ms,
        Some(NOW + 5)
    );
    assert!(!s.read(|d| d.set_contact_last_used(&[9; 16], 1)).unwrap());
    assert!(!s.read(|d| d.set_contact_blocked(&[9; 16], true)).unwrap());

    // Deleting the link deletes its device sets.
    assert!(s.read(|d| d.delete_contact_link(&ALEX)).unwrap());
    assert_eq!(s.read(|d| d.link_trust(&ALEX)).unwrap(), None);
    assert!(!s.read(|d| d.delete_contact_link(&ALEX)).unwrap());
}

#[test]
fn a_link_that_is_too_long_or_dated_past_2_53_is_refused() {
    let (_d, s) = store();
    let k = lsk();
    let mut row = link(ALEX, &"x".repeat(PETNAME_MAX_BYTES + 1));
    assert_eq!(
        s.read(|d| d.put_contact_link(&k, &row)).unwrap_err().code(),
        "invalid_input"
    );
    row.petname = "Alex".into();
    row.at_ms = crate::contacts::JSON_INT_MAX + 1;
    assert_eq!(
        s.read(|d| d.put_contact_link(&k, &row)).unwrap_err().code(),
        "invalid_input"
    );
    assert!(s.read(|d| d.contact_links(&k)).unwrap().is_empty());
}

#[test]
fn recents_are_the_active_links_used_before_most_recent_first() {
    let (_d, s) = store();
    let k = lsk();
    s.tx(|d| {
        for (peer, name) in [
            ([1u8; 16], "A"),
            ([2; 16], "B"),
            ([3; 16], "C"),
            ([4; 16], "D"),
        ] {
            d.put_contact_link(&k, &link(peer, name))?;
        }
        d.set_contact_last_used(&[1; 16], 100)?;
        d.set_contact_last_used(&[2; 16], 300)?;
        d.set_contact_last_used(&[3; 16], 200)?;
        // D was never used; C is removed.
        let mut c = link([3; 16], "C");
        c.status = LinkState::Removed;
        d.put_contact_link(&k, &c)
    })
    .unwrap();
    let names = |limit| -> Vec<String> {
        s.read(|d| d.recent_contact_links(&k, limit))
            .unwrap()
            .into_iter()
            .map(|r| r.petname)
            .collect()
    };
    assert_eq!(names(10), ["B", "A"]);
    assert_eq!(names(1), ["B"]);
}

#[test]
fn a_blocked_anchor_is_found_even_when_the_link_is_removed() {
    let (_d, s) = store();
    let k = lsk();
    let mut row = link(ALEX, "Alex");
    s.tx(|d| d.put_contact_link(&k, &row)).unwrap();
    assert!(!s
        .read(|d| d.contact_anchor_blocked(&row.peer_anchor))
        .unwrap());
    // Block = remove + the flag.
    row.status = LinkState::Removed;
    row.generation = 2;
    s.tx(|d| {
        d.put_contact_link(&k, &row)?;
        d.set_contact_blocked(&ALEX, true).map(|_| ())
    })
    .unwrap();
    assert!(s
        .read(|d| d.contact_anchor_blocked(&row.peer_anchor))
        .unwrap());
    assert!(!s.read(|d| d.contact_anchor_blocked(&[0x77; 32])).unwrap());
    s.tx(|d| d.set_contact_blocked(&ALEX, false)).unwrap();
    assert!(!s
        .read(|d| d.contact_anchor_blocked(&row.peer_anchor))
        .unwrap());
}

#[test]
fn the_accepted_set_and_the_two_branches_of_a_fork_round_trip() {
    let (_d, s) = store();
    let k = lsk();
    let (a, b, c) = (
        DeviceKeys::generate().unwrap(),
        DeviceKeys::generate().unwrap(),
        DeviceKeys::generate().unwrap(),
    );
    s.tx(|d| d.put_contact_link(&k, &link(ALEX, "Alex")))
        .unwrap();
    assert_eq!(s.read(|d| d.link_trust(&ALEX)).unwrap(), None);

    let s1 = device_set(ALEX, 1, &a, &[&a, &b]);
    let active = LinkTrust::Active(accepted(&s1));
    s.tx(|d| d.put_link_trust(&ALEX, &active)).unwrap();
    let got = s.read(|d| d.link_trust(&ALEX)).unwrap().unwrap();
    assert_eq!(got, active);
    assert!(got.accepted().unwrap().entries.iter().all(|e| e.confirmed));

    // Replaced by a fork: both branches, with their own confirmations.
    let sa = device_set(ALEX, 2, &a, &[&a, &b]);
    let sb = device_set(ALEX, 2, &b, &[&a, &b, &c]);
    let fork = LinkTrust::Suspended {
        a: accepted(&sa),
        b: accepted(&sb),
    };
    s.tx(|d| d.put_link_trust(&ALEX, &fork)).unwrap();
    let got = s.read(|d| d.link_trust(&ALEX)).unwrap().unwrap();
    assert_eq!(got, fork);
    assert!(got.is_suspended() && got.accepted().is_none());
    assert_eq!(
        s.read(|d| d
            .conn
            .query_row("SELECT count(*) FROM contact_devices", [], |r| r
                .get::<_, i64>(0))
            .map_err(Into::into))
            .unwrap(),
        2
    );

    // Healed: back to one branch.
    s.tx(|d| d.put_link_trust(&ALEX, &active)).unwrap();
    assert_eq!(s.read(|d| d.link_trust(&ALEX)).unwrap(), Some(active));
    s.tx(|d| d.delete_link_trust(&ALEX)).unwrap();
    assert_eq!(s.read(|d| d.link_trust(&ALEX)).unwrap(), None);

    // A tampered stored statement is not trusted.
    s.tx(|d| d.put_link_trust(&ALEX, &LinkTrust::Active(accepted(&s1))))
        .unwrap();
    s.exec_for_test("UPDATE contact_devices SET n = 9");
    assert_eq!(
        s.read(|d| d.link_trust(&ALEX)).unwrap_err().code(),
        "storage"
    );
}

#[test]
fn the_own_device_set_and_n_round_trip_and_n_never_goes_back() {
    let (_d, s) = store();
    let a = DeviceKeys::generate().unwrap();
    assert_eq!(s.read(|d| d.own_contact_n()).unwrap(), 0);
    assert_eq!(s.read(|d| d.own_contact_device_set()).unwrap(), None);
    let set = device_set([0x0E; 16], 3, &a, &[&a]);
    s.tx(|d| d.set_own_contact_device_set(&set)).unwrap();
    assert_eq!(s.read(|d| d.own_contact_n()).unwrap(), 3);
    assert_eq!(s.read(|d| d.own_contact_device_set()).unwrap(), Some(set));
    s.tx(|d| d.set_own_contact_n(2)).unwrap();
    assert_eq!(s.read(|d| d.own_contact_n()).unwrap(), 3);
    s.tx(|d| d.set_own_contact_n(8)).unwrap();
    assert_eq!(s.read(|d| d.own_contact_n()).unwrap(), 8);
}

#[test]
fn the_ledger_round_trips_and_a_later_entry_supersedes() {
    let (_d, s) = store();
    let first = LedgerEntry {
        offer_id: OFFER_1,
        outcome: OutcomeKind::Refused,
        at_ms: NOW,
    };
    assert!(s.tx(|d| d.contact_ledger_record(&ALEX, &first)).unwrap());
    assert_eq!(
        s.read(|d| d.contact_ledger_get(&ALEX, &OFFER_1)).unwrap(),
        Some(first)
    );
    assert_eq!(
        s.read(|d| d.contact_ledger_get(&LEA, &OFFER_1)).unwrap(),
        None
    );
    assert!(s
        .read(|d| d.contact_ledger_contains(&ALEX, &OFFER_1, NOW))
        .unwrap());
    assert!(!s
        .read(|d| d.contact_ledger_contains(&ALEX, &OFFER_2, NOW))
        .unwrap());
    // The same entry again changes nothing; an older one does not supersede.
    assert!(!s.tx(|d| d.contact_ledger_record(&ALEX, &first)).unwrap());
    let older = LedgerEntry {
        at_ms: NOW - 1,
        outcome: OutcomeKind::Accepted,
        ..first
    };
    assert!(!s.tx(|d| d.contact_ledger_record(&ALEX, &older)).unwrap());
    let later = LedgerEntry {
        at_ms: NOW + 1,
        outcome: OutcomeKind::Accepted,
        ..first
    };
    assert!(s.tx(|d| d.contact_ledger_record(&ALEX, &later)).unwrap());
    assert_eq!(
        s.read(|d| d.contact_ledger_entries(&ALEX)).unwrap(),
        vec![later]
    );
    // Past the retention an entry no longer counts, even before it is purged.
    assert!(!s
        .read(|d| d.contact_ledger_contains(&ALEX, &OFFER_1, NOW + 1 + LEDGER_RETENTION_MS + 1))
        .unwrap());
}

#[test]
fn ledger_rows_older_than_30_days_are_purged_and_younger_ones_kept() {
    let (_d, s) = store();
    let entry = |offer, at_ms| LedgerEntry {
        offer_id: offer,
        outcome: OutcomeKind::Refused,
        at_ms,
    };
    let now = NOW + 40 * DAY;
    s.tx(|d| {
        d.contact_ledger_record(&ALEX, &entry(OFFER_1, now - 31 * DAY))?;
        d.contact_ledger_record(&LEA, &entry(OFFER_1, now - 30 * DAY - 1))?;
        // Exactly 30 days old still counts (`Ledger::contains` agrees).
        d.contact_ledger_record(&ALEX, &entry(OFFER_2, now - 30 * DAY))?;
        d.contact_ledger_record(&ALEX, &entry(OFFER_3, now - 29 * DAY))?;
        Ok(())
    })
    .unwrap();
    assert!(s
        .read(|d| d.contact_ledger_contains(&ALEX, &OFFER_2, now))
        .unwrap());
    assert_eq!(s.tx(|d| d.purge_contact_ledger(now)).unwrap(), 2);
    let kept: Vec<[u8; 16]> = s
        .read(|d| d.contact_ledger_entries(&ALEX))
        .unwrap()
        .iter()
        .map(|e| e.offer_id)
        .collect();
    assert_eq!(kept, [OFFER_2, OFFER_3]);
    assert!(s
        .read(|d| d.contact_ledger_entries(&LEA))
        .unwrap()
        .is_empty());
    assert_eq!(s.tx(|d| d.purge_contact_ledger(now)).unwrap(), 0);
}

#[test]
fn a_request_round_trips_with_its_preview_sealed() {
    let (_d, s) = store();
    let k = lsk();
    let p = preview(&["Facture mars.pdf", "photo.png"]);
    let env = vec![0xEE; 300];
    assert!(s
        .tx(|d| d.put_contact_request(&k, &request(OFFER_1, ALEX, &env, &p, NOW + 7 * DAY)))
        .unwrap());
    // The same offer again is not stored twice.
    let p2 = preview(&["other.txt"]);
    assert!(!s
        .tx(|d| d.put_contact_request(&k, &request(OFFER_1, ALEX, &env, &p2, NOW + 7 * DAY)))
        .unwrap());

    let row = s.read(|d| d.contact_request(&OFFER_1)).unwrap().unwrap();
    assert_eq!(
        row,
        ContactRequestRow {
            offer_id: OFFER_1,
            peer_space: ALEX,
            sender_device: [0x5D; 32],
            sender_confirmed: true,
            created_at_ms: NOW - 1000,
            received_at_ms: NOW,
            expires_at_ms: NOW + 7 * DAY,
            state: RequestState::Pending,
            envelope: Some(env.clone()),
            has_preview: true,
            lease_expires_at_ms: None,
            item_id: None,
            answered_at_ms: None,
            reason: None,
            attributed: true,
        }
    );
    assert_eq!(
        s.read(|d| d.contact_request_preview(&k, &OFFER_1)).unwrap(),
        Some(p)
    );
    assert_eq!(
        s.read(|d| d.contact_request_preview(&k, &OFFER_2)).unwrap(),
        None
    );
    assert_eq!(s.read(|d| d.contact_request(&OFFER_2)).unwrap(), None);
    assert_eq!(s.read(|d| d.contact_requests(None)).unwrap().len(), 1);
    assert!(s
        .read(|d| d.contact_requests(Some(RequestState::Claimed)))
        .unwrap()
        .is_empty());
}

#[test]
fn an_outgoing_offer_round_trips_with_its_blobs_and_a_state_change() {
    let (_d, s) = store();
    let k = lsk();
    let mut row = outgoing(OFFER_1, &["Contrat.pdf", "Plan.png"]);
    s.tx(|d| d.put_outgoing_offer(&k, &row)).unwrap();
    assert_eq!(
        s.read(|d| d.outgoing_offer(&k, &OFFER_1)).unwrap().unwrap(),
        row
    );
    assert_eq!(s.read(|d| d.outgoing_offer(&k, &OFFER_2)).unwrap(), None);

    assert!(s
        .tx(|d| d.set_outgoing_offer_state(&OFFER_1, OfferState::Pending, NOW + 10))
        .unwrap());
    row.state = OfferState::Pending;
    row.at_ms = NOW + 10;
    assert_eq!(
        s.read(|d| d.outgoing_offer(&k, &OFFER_1)).unwrap().unwrap(),
        row
    );
    assert!(!s
        .tx(|d| d.set_outgoing_offer_state(&OFFER_2, OfferState::Failed, 1))
        .unwrap());

    // Replaced in place: fewer blobs, other names.
    let smaller = outgoing(OFFER_1, &["Seul.txt"]);
    s.tx(|d| d.put_outgoing_offer(&k, &smaller)).unwrap();
    assert_eq!(
        s.read(|d| d.outgoing_offer(&k, &OFFER_1)).unwrap().unwrap(),
        smaller
    );
    let mut other = outgoing(OFFER_2, &["Autre.txt"]);
    other.peer_space = LEA;
    other.created_at_ms = NOW + 1;
    s.tx(|d| d.put_outgoing_offer(&k, &other)).unwrap();
    assert_eq!(
        s.read(|d| d.outgoing_offers(&k, None, None)).unwrap().len(),
        2
    );
    assert_eq!(
        s.read(|d| d.outgoing_offers(&k, Some(&LEA), None)).unwrap(),
        vec![other]
    );
    assert!(s.read(|d| d.delete_outgoing_offer(&OFFER_1)).unwrap());
    // Only the blob of the other offer is left (the cascade took the deleted offer's).
    assert_eq!(
        s.row_counts()
            .iter()
            .find(|(n, _)| n == "outgoing_offer_blobs")
            .unwrap()
            .1,
        1
    );
    assert!(!s.read(|d| d.delete_outgoing_offer(&OFFER_1)).unwrap());

    let none = outgoing(OFFER_3, &[]);
    assert_eq!(
        s.read(|d| d.put_outgoing_offer(&k, &none))
            .unwrap_err()
            .code(),
        "invalid_input"
    );
}

#[test]
fn debug_of_a_row_never_prints_a_name() {
    let mut row = link(ALEX, "PetnameZ");
    row.presented_name = "PresentedZ".into();
    let out = outgoing(OFFER_1, &["SecretFileZ.pdf"]);
    for dbg in [
        format!("{row:?}"),
        format!("{row:#?}"),
        format!("{out:?}"),
        format!("{out:#?}"),
    ] {
        assert!(!dbg.contains('Z'), "{dbg}");
    }
}

// ---------------------------------------------------------------------------
// Sealed at rest
// ---------------------------------------------------------------------------

/// The last four bytes of an integer, big endian: how SQLite stores a number of that size.
fn be4(v: u64) -> [u8; 4] {
    (v as u32).to_be_bytes()
}

fn on_disk(dir: &Path, needle: &[u8]) -> bool {
    ["tomi.db", "tomi.db-wal"].iter().any(|f| {
        std::fs::read(dir.join(f)).is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle))
    })
}

#[test]
fn names_never_appear_in_clear_in_the_database_or_its_wal() {
    const FILE: &[u8] = b"Zebra-Quartz-Invoice-7731.pdf";
    const OUT: &[u8] = b"Heron-Outgoing-Plan-4410.zip";
    const PET: &[u8] = b"PetnameQuokka";
    const MARKER: &[u8] = b"UnsealedControlMarkerOtter";
    // Sizes whose four big-endian bytes are as good as a name for the scanner.
    const SIZE_A: u64 = 0x5A3C_7E91;
    const SIZE_B: u64 = 0x6B4D_8FA2;
    const SIZE_CONTROL: u64 = 0x7C5E_9FB3;
    let (dir, s) = store();
    let k = lsk();
    let mut p = preview(&[std::str::from_utf8(FILE).unwrap(), "second-zebra-file.txt"]);
    p.sizes = vec![SIZE_A, SIZE_B];
    p.total_bytes = SIZE_A + SIZE_B;
    let mut sent = outgoing(
        OFFER_2,
        &[std::str::from_utf8(OUT).unwrap(), "second-heron.txt"],
    );
    sent.blobs[0].size = SIZE_A;
    sent.blobs[1].size = SIZE_B;
    sent.total_bytes = SIZE_A + SIZE_B;
    let mut row = link(ALEX, std::str::from_utf8(PET).unwrap());
    row.presented_name = "PresentedQuokka".into();
    row.statement = Some([b"statement carrying ".as_slice(), PET].concat());
    s.tx(|d| {
        d.put_contact_link(&k, &row)?;
        d.put_contact_request(&k, &request(OFFER_1, ALEX, &[0xEE; 64], &p, NOW + DAY))?;
        d.put_outgoing_offer(&k, &sent)?;
        // The positive control: the same scanner must see something deliberately left in clear.
        d.meta_set("control", MARKER)?;
        // The same for a number: an integer left in clear is found by its big-endian bytes.
        d.contact_ledger_record(
            &ALEX,
            &LedgerEntry {
                offer_id: OFFER_3,
                outcome: OutcomeKind::Refused,
                at_ms: SIZE_CONTROL,
            },
        )
        .map(|_| ())
    })
    .unwrap();
    // The sealed records themselves are on disk (the scanner can see a record) ...
    let sealed_preview: Vec<u8> = s
        .read(|d| {
            Ok(d.conn
                .query_row("SELECT preview_sealed FROM contact_requests", [], |r| {
                    r.get(0)
                })?)
        })
        .unwrap();
    // ... and the preview opens with the key, so the names are in there.
    assert_eq!(
        s.read(|d| d.contact_request_preview(&k, &OFFER_1)).unwrap(),
        Some(p.clone())
    );

    let check = |when: &str| {
        let d = dir.path();
        assert!(
            on_disk(d, MARKER),
            "{when}: the scanner sees a clear marker"
        );
        assert!(
            on_disk(d, &sealed_preview),
            "{when}: the scanner sees the sealed record"
        );
        assert!(
            on_disk(d, &be4(SIZE_CONTROL)),
            "{when}: the scanner sees a clear integer"
        );
        for (what, size) in [
            ("size a", SIZE_A),
            ("size b", SIZE_B),
            ("total", SIZE_A + SIZE_B),
        ] {
            assert!(!on_disk(d, &be4(size)), "{when}: {what} in clear");
        }
        for (what, needle) in [
            ("file name", FILE),
            ("second file name", b"second-zebra-file".as_slice()),
            ("outgoing name", OUT),
            ("petname", PET),
            ("presented name", b"PresentedQuokka".as_slice()),
            ("statement", b"statement carrying".as_slice()),
        ] {
            assert!(!on_disk(d, needle), "{when}: {what} in clear");
        }
    };
    // Engine open: the writes are in the write-ahead log.
    assert!(std::fs::metadata(dir.path().join("tomi.db-wal")).map_or(0, |m| m.len()) > 0);
    check("wal, open");
    // Checkpointed into the main file.
    s.truncate_wal_if_due(true);
    check("checkpointed");
    // Closed.
    drop(s);
    check("closed");
}

#[test]
fn a_sealed_record_opens_only_for_its_own_row_use_and_key() {
    let (_d, s) = store();
    let k = lsk();
    let (p1, p2) = (preview(&["one-Quokka.pdf"]), preview(&["two-Quokka.pdf"]));
    s.tx(|d| {
        d.put_contact_request(&k, &request(OFFER_1, ALEX, &[1], &p1, NOW + DAY))?;
        d.put_contact_request(&k, &request(OFFER_2, ALEX, &[2], &p2, NOW + DAY))
    })
    .unwrap();
    let sealed = |offer: [u8; 16]| -> Vec<u8> {
        s.read(|d| {
            Ok(d.conn.query_row(
                "SELECT preview_sealed FROM contact_requests WHERE offer_id = ?1",
                [offer.as_slice()],
                |r| r.get(0),
            )?)
        })
        .unwrap()
    };
    let rec = sealed(OFFER_1);
    // Right id, right use, right key: opens.
    assert!(k.open_for(LocalUse::Request, &OFFER_1, &rec).is_ok());
    // Another offer id (the AAD of another request).
    assert_eq!(
        k.open_for(LocalUse::Request, &OFFER_2, &rec).unwrap_err(),
        CoreError::DecryptionFailed
    );
    // Another use of the same id, another key, a truncated or altered record.
    assert_eq!(
        k.open_for(LocalUse::OutgoingOffer, &OFFER_1, &rec)
            .unwrap_err(),
        CoreError::DecryptionFailed
    );
    assert_eq!(
        k.open_for(LocalUse::Link, &OFFER_1, &rec).unwrap_err(),
        CoreError::DecryptionFailed
    );
    assert_eq!(
        lsk()
            .open_for(LocalUse::Request, &OFFER_1, &rec)
            .unwrap_err(),
        CoreError::DecryptionFailed
    );
    assert_eq!(
        k.open_for(LocalUse::Request, &OFFER_1, &rec[..10])
            .unwrap_err(),
        CoreError::DecryptionFailed
    );
    let mut bent = rec.clone();
    *bent.last_mut().unwrap() ^= 1;
    assert_eq!(
        k.open_for(LocalUse::Request, &OFFER_1, &bent).unwrap_err(),
        CoreError::DecryptionFailed
    );
    // Another key reads nothing through the store either.
    assert_eq!(
        s.read(|d| d.contact_request_preview(&lsk(), &OFFER_1))
            .unwrap_err(),
        CoreError::DecryptionFailed
    );
    // A record moved to another row (swapped previews) does not open there.
    s.exec_for_test(&format!(
        "UPDATE contact_requests SET preview_sealed = x'{}' WHERE offer_id = x'{}'",
        hex::encode(&rec),
        hex::encode(OFFER_2)
    ));
    assert_eq!(
        s.read(|d| d.contact_request_preview(&k, &OFFER_2))
            .unwrap_err(),
        CoreError::DecryptionFailed
    );
    assert!(s
        .read(|d| d.contact_request_preview(&k, &OFFER_1))
        .unwrap()
        .is_some());
    // Same for the names of an offer being sent and the record of a link.
    s.tx(|d| {
        d.put_outgoing_offer(&k, &outgoing(OFFER_1, &["a.txt"]))?;
        d.put_contact_link(&k, &link(ALEX, "Alex"))
    })
    .unwrap();
    assert_eq!(
        s.read(|d| d.outgoing_offer(&lsk(), &OFFER_1)).unwrap_err(),
        CoreError::DecryptionFailed
    );
    assert_eq!(
        s.read(|d| d.contact_link(&lsk(), &ALEX)).unwrap_err(),
        CoreError::DecryptionFailed
    );
}

#[test]
fn wiping_the_device_erases_every_contact_table() {
    let (_d, s) = store();
    let k = lsk();
    let a = DeviceKeys::generate().unwrap();
    let set = device_set(ALEX, 1, &a, &[&a]);
    let p = preview(&["f.txt"]);
    s.tx(|d| {
        d.put_contact_link(&k, &link(ALEX, "Alex"))?;
        d.put_link_trust(&ALEX, &LinkTrust::Active(accepted(&set)))?;
        d.put_contact_request(&k, &request(OFFER_1, ALEX, &[1], &p, NOW + DAY))?;
        d.put_outgoing_offer(&k, &outgoing(OFFER_2, &["a.txt"]))?;
        d.set_own_contact_device_set(&set)?;
        d.contact_ledger_record(
            &ALEX,
            &LedgerEntry {
                offer_id: OFFER_3,
                outcome: OutcomeKind::Refused,
                at_ms: NOW,
            },
        )
        .map(|_| ())
    })
    .unwrap();
    assert!(s
        .row_counts()
        .iter()
        .filter(|(n, _)| n.starts_with("contact") || n.starts_with("outgoing"))
        .all(|(_, c)| *c > 0));
    s.wipe_everything(WipeGuard::Unconditional).unwrap();
    for (name, count) in s.row_counts() {
        if name.starts_with("contact") || name.starts_with("outgoing") {
            assert_eq!(count, 0, "{name}");
        }
    }
    assert_eq!(s.read(|d| d.own_contact_n()).unwrap(), 0);
}

// ---------------------------------------------------------------------------
// States that change together
// ---------------------------------------------------------------------------

fn state_of(s: &Store, offer: &[u8; 16]) -> RequestState {
    s.read(|d| d.contact_request(offer)).unwrap().unwrap().state
}

fn pending_request(s: &Store, k: &LocalKey, offer: [u8; 16], expires: u64) {
    let p = preview(&["f.txt"]);
    s.tx(|d| d.put_contact_request(k, &request(offer, ALEX, &[9; 8], &p, expires)))
        .unwrap();
}

#[test]
fn claim_release_and_answer_follow_the_two_phase_rules() {
    let (_d, s) = store();
    let k = lsk();
    pending_request(&s, &k, OFFER_1, NOW + DAY);

    // Accepted needs a claim first.
    assert_eq!(
        s.tx(|d| d.answer_contact_request(&OFFER_1, RequestAnswer::Accepted, NOW))
            .unwrap_err()
            .code(),
        "invalid_input"
    );
    assert_eq!(
        s.tx(|d| d.claim_contact_request(&OFFER_1, "not-a-uuid", NOW))
            .unwrap_err()
            .code(),
        "invalid_input"
    );
    assert_eq!(
        s.tx(|d| d.claim_contact_request(&OFFER_2, ITEM_ID, NOW))
            .unwrap_err()
            .code(),
        "invalid_input"
    );
    // Claim: the item id is chosen once and kept across a renewal and a release.
    let other = "00000000-0000-4000-8000-0000000000c2";
    assert_eq!(
        s.tx(|d| d.claim_contact_request(&OFFER_1, ITEM_ID, NOW + 900))
            .unwrap(),
        ITEM_ID
    );
    assert_eq!(
        s.tx(|d| d.claim_contact_request(&OFFER_1, other, NOW + 1800))
            .unwrap(),
        ITEM_ID
    );
    let row = s.read(|d| d.contact_request(&OFFER_1)).unwrap().unwrap();
    assert_eq!(
        (row.state, row.lease_expires_at_ms, row.item_id.as_deref()),
        (RequestState::Claimed, Some(NOW + 1800), Some(ITEM_ID))
    );
    s.tx(|d| d.release_contact_request(&OFFER_1)).unwrap();
    let row = s.read(|d| d.contact_request(&OFFER_1)).unwrap().unwrap();
    assert_eq!(
        (row.state, row.lease_expires_at_ms, row.item_id.as_deref()),
        (RequestState::Pending, None, Some(ITEM_ID))
    );
    assert_eq!(
        s.tx(|d| d.release_contact_request(&OFFER_1))
            .unwrap_err()
            .code(),
        "invalid_input"
    );
    assert_eq!(
        s.tx(|d| d.claim_contact_request(&OFFER_1, other, NOW + 900))
            .unwrap(),
        ITEM_ID
    );

    // Commit: the state, the dropped payload and the ledger entry arrive together.
    s.tx(|d| d.answer_contact_request(&OFFER_1, RequestAnswer::Accepted, NOW + 50))
        .unwrap();
    let row = s.read(|d| d.contact_request(&OFFER_1)).unwrap().unwrap();
    assert_eq!(row.state, RequestState::Accepted);
    assert_eq!((row.envelope, row.has_preview), (None, false));
    assert_eq!(
        (row.lease_expires_at_ms, row.answered_at_ms),
        (None, Some(NOW + 50))
    );
    assert_eq!(row.item_id.as_deref(), Some(ITEM_ID));
    assert_eq!(
        s.read(|d| d.contact_request_preview(&k, &OFFER_1)).unwrap(),
        None
    );
    let entry = s
        .read(|d| d.contact_ledger_get(&ALEX, &OFFER_1))
        .unwrap()
        .unwrap();
    assert_eq!(
        (entry.outcome, entry.at_ms),
        (OutcomeKind::Accepted, NOW + 50)
    );
    // Nothing happens to an answered request.
    for answer in [
        RequestAnswer::Refused,
        RequestAnswer::Rejected,
        RequestAnswer::Accepted,
    ] {
        assert_eq!(
            s.tx(|d| d.answer_contact_request(&OFFER_1, answer, NOW + 60))
                .unwrap_err()
                .code(),
            "invalid_input"
        );
    }
    assert_eq!(
        s.tx(|d| d.claim_contact_request(&OFFER_1, other, NOW))
            .unwrap_err()
            .code(),
        "invalid_input"
    );

    // Refused and rejected, each with its ledger outcome.
    pending_request(&s, &k, OFFER_2, NOW + DAY);
    pending_request(&s, &k, OFFER_3, NOW + DAY);
    s.tx(|d| d.answer_contact_request(&OFFER_2, RequestAnswer::Refused, NOW + 1))
        .unwrap();
    s.tx(|d| d.claim_contact_request(&OFFER_3, other, NOW + 900))
        .unwrap();
    s.tx(|d| d.answer_contact_request(&OFFER_3, RequestAnswer::Rejected, NOW + 2))
        .unwrap();
    assert_eq!(state_of(&s, &OFFER_2), RequestState::Refused);
    assert_eq!(state_of(&s, &OFFER_3), RequestState::RejectedLocal);
    let outcome = |o| {
        s.read(|d| d.contact_ledger_get(&ALEX, &o))
            .unwrap()
            .unwrap()
            .outcome
    };
    assert_eq!(outcome(OFFER_2), OutcomeKind::Refused);
    assert_eq!(outcome(OFFER_3), OutcomeKind::Rejected);
}

#[test]
fn a_failure_in_the_second_statement_rolls_back_the_first() {
    let (_d, s) = store();
    let k = lsk();
    let a = DeviceKeys::generate().unwrap();
    let set = device_set(ALEX, 1, &a, &[&a]);

    // A request answered: the ledger write fails, the state change must not stay.
    pending_request(&s, &k, OFFER_1, NOW + DAY);
    s.tx(|d| d.claim_contact_request(&OFFER_1, ITEM_ID, NOW + 900))
        .unwrap();
    s.exec_for_test(
        "CREATE TRIGGER no_ledger BEFORE INSERT ON contact_ledger
         BEGIN SELECT RAISE(ABORT, 'ledger refused'); END;",
    );
    // Inside the caller's own transaction: the failure is caught there, the transaction commits,
    // and the request is as it was (the savepoint undid the first statement).
    s.tx(|d| {
        assert!(d
            .answer_contact_request(&OFFER_1, RequestAnswer::Accepted, NOW + 5)
            .is_err());
        Ok(())
    })
    .unwrap();
    let unchanged = s.read(|d| d.contact_request(&OFFER_1)).unwrap().unwrap();
    assert_eq!(unchanged.state, RequestState::Claimed);
    // ... and outside any transaction.
    assert!(s
        .read(|d| d.answer_contact_request(&OFFER_1, RequestAnswer::Accepted, NOW + 5))
        .is_err());
    let row = s.read(|d| d.contact_request(&OFFER_1)).unwrap().unwrap();
    assert_eq!(row.state, RequestState::Claimed);
    assert!(row.envelope.is_some() && row.has_preview);
    assert_eq!(row.answered_at_ms, None);
    assert!(s
        .read(|d| d.contact_ledger_entries(&ALEX))
        .unwrap()
        .is_empty());

    // Expiry of several requests is all or nothing too.
    pending_request(&s, &k, OFFER_2, NOW + 10);
    pending_request(&s, &k, OFFER_3, NOW + 10);
    assert!(s.tx(|d| d.expire_contact_requests(NOW + 20)).is_err());
    assert_eq!(state_of(&s, &OFFER_2), RequestState::Pending);
    assert_eq!(state_of(&s, &OFFER_3), RequestState::Pending);
    s.exec_for_test("DROP TRIGGER no_ledger");
    // Once the failure is gone, the same calls go through.
    s.tx(|d| d.answer_contact_request(&OFFER_1, RequestAnswer::Accepted, NOW + 5))
        .unwrap();
    assert_eq!(s.tx(|d| d.expire_contact_requests(NOW + 20)).unwrap(), 2);
    assert_eq!(
        s.read(|d| d.contact_ledger_entries(&ALEX)).unwrap().len(),
        3
    );

    // A device set replaced: the second branch fails, the previous trust stays whole.
    s.tx(|d| d.put_contact_link(&k, &link(ALEX, "Alex")))
        .unwrap();
    let active = LinkTrust::Active(accepted(&set));
    s.tx(|d| d.put_link_trust(&ALEX, &active)).unwrap();
    s.exec_for_test(
        "CREATE TRIGGER no_branch_b BEFORE INSERT ON contact_devices WHEN NEW.branch = 'b'
         BEGIN SELECT RAISE(ABORT, 'branch refused'); END;",
    );
    let fork = LinkTrust::Suspended {
        a: accepted(&set),
        b: accepted(&set),
    };
    assert!(s.read(|d| d.put_link_trust(&ALEX, &fork)).is_err());
    assert_eq!(s.read(|d| d.link_trust(&ALEX)).unwrap(), Some(active));

    // An outgoing offer replaced: a blob fails, the old offer and its blobs stay.
    let old = outgoing(OFFER_1, &["old.txt"]);
    s.tx(|d| d.put_outgoing_offer(&k, &old)).unwrap();
    s.exec_for_test(
        "CREATE TRIGGER no_blob BEFORE INSERT ON outgoing_offer_blobs WHEN NEW.idx = 1
         BEGIN SELECT RAISE(ABORT, 'blob refused'); END;",
    );
    let mut new = outgoing(OFFER_1, &["new-a.txt", "new-b.txt"]);
    new.state = OfferState::Pending;
    assert!(s.read(|d| d.put_outgoing_offer(&k, &new)).is_err());
    assert_eq!(
        s.read(|d| d.outgoing_offer(&k, &OFFER_1)).unwrap().unwrap(),
        old
    );
}

#[test]
fn unanswered_requests_expire_but_a_live_lease_waits() {
    let (_d, s) = store();
    let k = lsk();
    pending_request(&s, &k, OFFER_1, NOW + 100);
    pending_request(&s, &k, OFFER_2, NOW + 100);
    pending_request(&s, &k, OFFER_3, NOW + 5000);
    s.tx(|d| d.claim_contact_request(&OFFER_2, ITEM_ID, NOW + 500))
        .unwrap();

    // Not due yet.
    assert_eq!(s.tx(|d| d.expire_contact_requests(NOW + 99)).unwrap(), 0);
    // OFFER_1 is due; OFFER_2 is due but its lease is live; OFFER_3 is not due.
    assert_eq!(s.tx(|d| d.expire_contact_requests(NOW + 200)).unwrap(), 1);
    assert_eq!(state_of(&s, &OFFER_1), RequestState::Expired);
    assert_eq!(state_of(&s, &OFFER_2), RequestState::Claimed);
    assert_eq!(state_of(&s, &OFFER_3), RequestState::Pending);
    let row = s.read(|d| d.contact_request(&OFFER_1)).unwrap().unwrap();
    assert_eq!((row.envelope, row.has_preview), (None, false));
    let e = s
        .read(|d| d.contact_ledger_get(&ALEX, &OFFER_1))
        .unwrap()
        .unwrap();
    assert_eq!((e.outcome, e.at_ms), (OutcomeKind::Expired, NOW + 200));
    // The lease ends: a lapsed claim goes back to pending ...
    assert_eq!(
        s.tx(|d| d.release_stale_contact_claims(NOW + 400)).unwrap(),
        0
    );
    assert_eq!(
        s.tx(|d| d.release_stale_contact_claims(NOW + 600)).unwrap(),
        1
    );
    assert_eq!(state_of(&s, &OFFER_2), RequestState::Pending);
    // ... and then expires.
    assert_eq!(s.tx(|d| d.expire_contact_requests(NOW + 600)).unwrap(), 1);
    assert_eq!(state_of(&s, &OFFER_2), RequestState::Expired);
    assert_eq!(state_of(&s, &OFFER_3), RequestState::Pending);
    // An expired offer re-presented by the relay is a replay.
    assert!(s
        .read(|d| d.contact_ledger_contains(&ALEX, &OFFER_2, NOW + 700))
        .unwrap());
    // Answered requests are forgotten later; pending ones never.
    assert_eq!(s.tx(|d| d.prune_contact_requests(NOW + 300)).unwrap(), 1);
    assert_eq!(s.tx(|d| d.prune_contact_requests(NOW + 10_000)).unwrap(), 1);
    assert_eq!(s.read(|d| d.contact_requests(None)).unwrap().len(), 1);
    assert_eq!(state_of(&s, &OFFER_3), RequestState::Pending);
}

#[test]
fn an_answer_another_device_already_recorded_wins_over_expiry_and_a_local_refusal() {
    let (_d, s) = store();
    let k = lsk();
    let entry = |offer, outcome, at_ms| LedgerEntry {
        offer_id: offer,
        outcome,
        at_ms,
    };
    for offer in [OFFER_1, OFFER_2, OFFER_3] {
        pending_request(&s, &k, offer, NOW + 100);
    }
    // Other devices accepted OFFER_1 and OFFER_3, and refused OFFER_2 (their records arrived).
    s.tx(|d| {
        d.contact_ledger_record(&ALEX, &entry(OFFER_1, OutcomeKind::Accepted, NOW + 1))?;
        d.contact_ledger_record(&ALEX, &entry(OFFER_2, OutcomeKind::Refused, NOW + 2))?;
        d.contact_ledger_record(&ALEX, &entry(OFFER_3, OutcomeKind::Accepted, NOW + 3))
    })
    .unwrap();

    // Expiry: the request closes as accepted, the ledger still reads Accepted.
    assert_eq!(s.tx(|d| d.expire_contact_requests(NOW + 500)).unwrap(), 3);
    let row = s.read(|d| d.contact_request(&OFFER_1)).unwrap().unwrap();
    assert_eq!(row.state, RequestState::Accepted);
    assert_eq!((row.envelope, row.has_preview), (None, false));
    assert_eq!(state_of(&s, &OFFER_2), RequestState::Refused);
    assert_eq!(state_of(&s, &OFFER_3), RequestState::Accepted);
    let ledger = |o| {
        s.read(|d| d.contact_ledger_get(&ALEX, &o))
            .unwrap()
            .unwrap()
    };
    assert_eq!(
        ledger(OFFER_1),
        entry(OFFER_1, OutcomeKind::Accepted, NOW + 1)
    );
    assert_eq!(
        ledger(OFFER_2),
        entry(OFFER_2, OutcomeKind::Refused, NOW + 2)
    );

    // A local refusal or rejection of a request the ledger already settled changes nothing there.
    for (offer, answer, known_outcome, want_state) in [
        (
            OFFER_4,
            RequestAnswer::Refused,
            OutcomeKind::Accepted,
            RequestState::Accepted,
        ),
        (
            OFFER_5,
            RequestAnswer::Rejected,
            OutcomeKind::Refused,
            RequestState::Refused,
        ),
    ] {
        pending_request(&s, &k, offer, NOW + DAY);
        let known = entry(offer, known_outcome, NOW + 10);
        s.tx(|d| d.contact_ledger_record(&ALEX, &known)).unwrap();
        s.tx(|d| d.answer_contact_request(&offer, answer, NOW + 99))
            .unwrap();
        let row = s.read(|d| d.contact_request(&offer)).unwrap().unwrap();
        assert_eq!(row.state, want_state);
        assert_eq!((row.envelope, row.has_preview), (None, false));
        assert_eq!(row.answered_at_ms, Some(NOW + 99));
        assert_eq!(ledger(offer), known);
    }
    // Without a prior entry the local answer is recorded as before.
    pending_request(&s, &k, OFFER_6, NOW + DAY);
    s.tx(|d| d.answer_contact_request(&OFFER_6, RequestAnswer::Refused, NOW + 7))
        .unwrap();
    assert_eq!(
        ledger(OFFER_6),
        entry(OFFER_6, OutcomeKind::Refused, NOW + 7)
    );
}

#[test]
fn a_request_is_accepted_from_pending_once_its_item_id_is_chosen() {
    let (_d, s) = store();
    let k = lsk();
    pending_request(&s, &k, OFFER_1, NOW + DAY);
    s.tx(|d| d.claim_contact_request(&OFFER_1, ITEM_ID, NOW + 900))
        .unwrap();
    // The lease is given back locally, but the relay's commit goes through.
    s.tx(|d| d.release_contact_request(&OFFER_1)).unwrap();
    assert_eq!(state_of(&s, &OFFER_1), RequestState::Pending);
    s.tx(|d| d.answer_contact_request(&OFFER_1, RequestAnswer::Accepted, NOW + 5))
        .unwrap();
    assert_eq!(state_of(&s, &OFFER_1), RequestState::Accepted);
    let e = s
        .read(|d| d.contact_ledger_get(&ALEX, &OFFER_1))
        .unwrap()
        .unwrap();
    assert_eq!(e.outcome, OutcomeKind::Accepted);
    // A request that was never claimed has no item id: not accepted.
    pending_request(&s, &k, OFFER_2, NOW + DAY);
    assert_eq!(
        s.tx(|d| d.answer_contact_request(&OFFER_2, RequestAnswer::Accepted, NOW))
            .unwrap_err()
            .code(),
        "invalid_input"
    );
}

#[test]
fn a_commit_that_fails_leaves_no_transaction_open() {
    let (_d, s) = store();
    let a = DeviceKeys::generate().unwrap();
    let set = device_set(ALEX, 1, &a, &[&a]);
    // The link of the device set does not exist: with the constraint check deferred, the failure
    // comes at the outermost RELEASE, which is the commit.
    s.exec_for_test("PRAGMA defer_foreign_keys = ON");
    assert!(s
        .read(|d| d.put_link_trust(&ALEX, &LinkTrust::Active(accepted(&set))))
        .is_err());
    assert!(
        s.read(|d| Ok(d.conn.is_autocommit())).unwrap(),
        "no transaction left open"
    );
    assert_eq!(s.read(|d| d.link_trust(&ALEX)).unwrap(), None);
    // The connection is still usable.
    s.tx(|d| d.set_own_contact_n(2)).unwrap();
    assert_eq!(s.read(|d| d.own_contact_n()).unwrap(), 2);
}

#[test]
fn a_lone_second_branch_is_corrupt() {
    let (_d, s) = store();
    let k = lsk();
    s.tx(|d| d.put_contact_link(&k, &link(ALEX, "Alex")))
        .unwrap();
    s.exec_for_test(&format!(
        "INSERT INTO contact_devices (peer_space, branch, n, wire, confirmed)
         VALUES (x'{}', 'b', 1, x'00', x'')",
        hex::encode(ALEX)
    ));
    assert_eq!(
        s.read(|d| d.link_trust(&ALEX)).unwrap_err().code(),
        "storage"
    );
}

#[test]
fn the_own_device_set_never_goes_back() {
    let (_d, s) = store();
    let a = DeviceKeys::generate().unwrap();
    let (s3, s2) = (
        device_set([0x0E; 16], 3, &a, &[&a]),
        device_set([0x0E; 16], 2, &a, &[&a]),
    );
    s.tx(|d| d.set_own_contact_device_set(&s3)).unwrap();
    assert_eq!(
        s.tx(|d| d.set_own_contact_device_set(&s2))
            .unwrap_err()
            .code(),
        "invalid_input"
    );
    assert_eq!(s.read(|d| d.own_contact_device_set()).unwrap(), Some(s3));
    assert_eq!(s.read(|d| d.own_contact_n()).unwrap(), 3);
}

#[test]
fn an_outgoing_offer_needs_one_blob_per_file_and_sizes_that_add_up() {
    let (_d, s) = store();
    let k = lsk();
    let code = |row: &OutgoingOfferRow| {
        s.read(|d| d.put_outgoing_offer(&k, row))
            .unwrap_err()
            .code()
    };
    let mut fewer = outgoing(OFFER_1, &["a.txt", "b.txt"]);
    fewer.blobs.pop();
    assert_eq!(code(&fewer), "invalid_input");
    let mut more = outgoing(OFFER_1, &["a.txt"]);
    more.blobs.push(more.blobs[0].clone());
    assert_eq!(code(&more), "invalid_input");
    let mut total = outgoing(OFFER_1, &["a.txt", "b.txt"]);
    total.total_bytes += 1;
    assert_eq!(code(&total), "invalid_input");
    assert!(s
        .read(|d| d.outgoing_offers(&k, None, None))
        .unwrap()
        .is_empty());
}

#[test]
fn ended_outgoing_offers_are_forgotten_after_the_retention_pending_ones_stay() {
    let (_d, s) = store();
    let k = lsk();
    let now = NOW + 40 * DAY;
    let put = |offer, state, at_ms| {
        let mut row = outgoing(offer, &["a.txt"]);
        row.state = state;
        row.at_ms = at_ms;
        s.tx(|d| d.put_outgoing_offer(&k, &row)).unwrap();
    };
    put(OFFER_1, OfferState::Accepted, now - 31 * DAY);
    put(OFFER_2, OfferState::Failed, now - 31 * DAY);
    put(OFFER_3, OfferState::Pending, now - 31 * DAY);
    put(OFFER_4, OfferState::Uploading, now - 31 * DAY);
    put(OFFER_5, OfferState::NotAccepted, now - 29 * DAY);
    assert_eq!(
        s.tx(|d| d.prune_outgoing_offers(now - 30 * DAY)).unwrap(),
        2
    );
    let left: Vec<[u8; 16]> = s
        .read(|d| d.outgoing_offers(&k, None, None))
        .unwrap()
        .iter()
        .map(|r| r.offer_id)
        .collect();
    assert_eq!(left.len(), 3);
    assert!(!left.contains(&OFFER_1) && !left.contains(&OFFER_2));
    // Their blobs went with them.
    assert_eq!(
        s.row_counts()
            .iter()
            .find(|(n, _)| n == "outgoing_offer_blobs")
            .unwrap()
            .1,
        3
    );
}

// ---------------------------------------------------------------------------
// Clearing a finished offer sent (a tombstone, local to this device)
// ---------------------------------------------------------------------------

fn reopen(dir: &tempfile::TempDir) -> Store {
    Store::open(
        &dir.path().join("tomi.db"),
        &dir.path().join("files"),
        &[7u8; 32],
    )
    .unwrap()
}

#[test]
fn a_cleared_offer_keeps_a_tombstone_with_nothing_sensitive_and_survives_a_reopen() {
    const NAME: &[u8] = b"Tombstone-Heron-Invoice-9921.pdf";
    let (dir, s) = store();
    let k = lsk();
    let mut row = outgoing(OFFER_1, &[std::str::from_utf8(NAME).unwrap(), "second.txt"]);
    row.state = OfferState::Failed;
    s.tx(|d| {
        d.put_outgoing_offer_with(
            &k,
            &row,
            Some(&OutgoingStaging {
                keep_secs: Some(60),
                message: None,
                files: vec![
                    StagedKey {
                        key: Zeroizing::new([9; 32]),
                        nonce_prefix: [8; 19],
                    },
                    StagedKey {
                        key: Zeroizing::new([7; 32]),
                        nonce_prefix: [6; 19],
                    },
                ],
                envelope: Some(vec![1, 2, 3]),
            }),
        )?;
        d.set_outgoing_offer_record(
            &k,
            &OFFER_1,
            OfferState::Failed,
            NOW + 5,
            b"wire of a record",
        )
        .map(|_| ())
    })
    .unwrap();
    // A row an earlier build of this schema wrote has no marker: it is not dismissed.
    let live = s.read(|d| d.outgoing_offer(&k, &OFFER_1)).unwrap().unwrap();
    assert!(!live.dismissed);
    assert_eq!(live.names.len(), 2);

    assert!(!s
        .tx(|d| d.dismiss_outgoing_offer(&k, &OFFER_2, NOW + 100))
        .unwrap());
    assert!(s
        .tx(|d| d.dismiss_outgoing_offer(&k, &OFFER_1, NOW + 100))
        .unwrap());
    // Twice, even at an earlier time, changes nothing: the time never goes back.
    assert!(s
        .tx(|d| d.dismiss_outgoing_offer(&k, &OFFER_1, NOW + 50))
        .unwrap());
    drop(s);
    let s = reopen(&dir);
    let t = s.read(|d| d.outgoing_offer(&k, &OFFER_1)).unwrap().unwrap();
    assert!(t.dismissed);
    assert_eq!((t.offer_id, t.peer_space), (OFFER_1, ALEX));
    assert_eq!(t.state, OfferState::Failed);
    // The time is the clearing's, so the 30 days of the prune count from it.
    assert_eq!((t.created_at_ms, t.at_ms), (live.created_at_ms, NOW + 100));
    assert_eq!(t.names, vec![String::new()]);
    assert_eq!(t.total_bytes, 0);
    assert!(t.blobs.is_empty() && t.recipients.is_empty());
    assert_eq!(s.read(|d| d.outgoing_staging(&k, &OFFER_1)).unwrap(), None);
    assert_eq!(
        s.read(|d| d.outgoing_offer_record(&k, &OFFER_1)).unwrap(),
        None
    );
    assert_eq!(
        s.row_counts()
            .iter()
            .find(|(n, _)| n == "outgoing_offer_blobs")
            .unwrap()
            .1,
        0
    );
    assert!(!on_disk(dir.path(), NAME));
    // Later writes of the row (a merged record, a staging change) keep the marker.
    s.tx(|d| {
        d.set_outgoing_offer_record(&k, &OFFER_1, OfferState::Accepted, NOW + 9, b"newer")
            .map(|_| ())
    })
    .unwrap();
    s.tx(|d| d.set_outgoing_staging(&k, &OFFER_1, None).map(|_| ()))
        .unwrap();
    assert!(
        s.read(|d| d.outgoing_offer(&k, &OFFER_1))
            .unwrap()
            .unwrap()
            .dismissed
    );
    // Another row is not touched.
    s.tx(|d| d.put_outgoing_offer(&k, &outgoing(OFFER_2, &["other.txt"])))
        .unwrap();
    assert!(
        !s.read(|d| d.outgoing_offer(&k, &OFFER_2))
            .unwrap()
            .unwrap()
            .dismissed
    );
}

#[test]
fn a_tombstone_is_forgotten_by_the_prune_like_the_offer_it_stands_for() {
    let (_d, s) = store();
    let k = lsk();
    let now = NOW + 40 * DAY;
    // Both ended long ago; one was cleared 31 days ago, the other 29.
    for (offer, cleared_at) in [(OFFER_1, now - 31 * DAY), (OFFER_2, now - 29 * DAY)] {
        let mut row = outgoing(offer, &["a.txt"]);
        row.state = OfferState::Accepted;
        row.at_ms = now - 50 * DAY;
        s.tx(|d| {
            d.put_outgoing_offer(&k, &row)?;
            d.dismiss_outgoing_offer(&k, &offer, cleared_at).map(|_| ())
        })
        .unwrap();
    }
    assert_eq!(
        s.tx(|d| d.prune_outgoing_offers(now - 30 * DAY)).unwrap(),
        1
    );
    let left = s.read(|d| d.outgoing_offers(&k, None, None)).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].offer_id, OFFER_2);
    assert!(left[0].dismissed);
}

#[test]
fn a_summary_made_from_a_record_never_replaces_a_tombstone() {
    let (_d, s) = store();
    let k = lsk();
    let mut row = outgoing(OFFER_1, &["a.txt"]);
    row.state = OfferState::Accepted;
    s.tx(|d| {
        d.put_outgoing_offer(&k, &row)?;
        d.dismiss_outgoing_offer(&k, &OFFER_1, NOW + 1).map(|_| ())
    })
    .unwrap();
    let created = s
        .tx(|d| {
            d.put_outgoing_offer_summary(
                &k,
                &OutgoingSummary {
                    offer_id: OFFER_1,
                    peer_space: ALEX,
                    state: OfferState::Accepted,
                    created_at_ms: NOW,
                    at_ms: NOW + 1,
                    expires_at_ms: NOW + 7 * DAY,
                    n_files: 1,
                    total_bytes: 5,
                    first_name: "again.txt".into(),
                    record: b"wire".to_vec(),
                },
            )
        })
        .unwrap();
    assert!(!created);
    let t = s.read(|d| d.outgoing_offer(&k, &OFFER_1)).unwrap().unwrap();
    assert!(t.dismissed);
    assert_eq!(t.names, vec![String::new()]);
}
