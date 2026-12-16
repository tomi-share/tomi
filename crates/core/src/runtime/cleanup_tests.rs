//! The automatic cleanup of old items (format-v1 §8.8.6): engine tests against the in-memory
//! relay, one per rule. A child of `tests`, so that it shares its `World` and helpers.

use super::*;
use crate::runtime::cleanup::{CleanupPeriod, CLEANUP_NOTICE_MS};

const DAY: i64 = 86_400_000;

fn days(w: &World, n: i64) {
    w.clock.advance(n * DAY);
}

fn sync(w: &World, i: usize) {
    assert!(!w.e(i).sync().unwrap().offline);
}

fn has(w: &World, i: usize, id: &str) -> bool {
    w.e(i).get_item(id).unwrap().is_some()
}

fn pending(w: &World, i: usize) -> Vec<(String, i64)> {
    w.e(i)
        .pending_cleanup()
        .unwrap()
        .into_iter()
        .map(|p| (p.item_id, p.delete_at_ms))
        .collect()
}

fn pending_ids(w: &World, i: usize) -> Vec<String> {
    pending(w, i).into_iter().map(|p| p.0).collect()
}

fn set(w: &World, i: usize, p: CleanupPeriod) {
    w.e(i).set_cleanup_period(p).unwrap();
}

/// Device 0 sends a text item, device 1 receives it now.
fn shared(w: &World, body: &str) -> String {
    let id = send(w, 0, text(body));
    sync(w, 1);
    id
}

#[test]
fn off_by_default_and_nothing_is_announced_or_deleted() {
    let w = World::new(2, 2);
    let id = shared(&w, "vieux");
    assert_eq!(w.e(1).cleanup_period().unwrap(), CleanupPeriod::Never);
    days(&w, 400);
    sync(&w, 1);
    assert!(has(&w, 1, &id));
    assert!(pending(&w, 1).is_empty());
    assert_eq!(w.e(1).preview_cleanup(CleanupPeriod::Never).unwrap(), 0);
    assert_eq!(w.e(1).preview_cleanup(CleanupPeriod::TwoWeeks).unwrap(), 1);
    assert_eq!(w.e(1).keep_pending_cleanup().unwrap(), 0);
}

#[test]
fn an_item_is_announced_a_week_ahead_and_deleted_from_this_device_only() {
    let w = World::new(2, 2);
    let id = shared(&w, "a effacer");
    set(&w, 1, CleanupPeriod::TwoWeeks);
    days(&w, 6);
    sync(&w, 1);
    assert!(pending(&w, 1).is_empty(), "not yet a week from the period");
    days(&w, 1);
    sync(&w, 1);
    assert_eq!(pending(&w, 1), [(id.clone(), T0 + 14 * DAY)]);
    days(&w, 6);
    sync(&w, 1);
    assert!(has(&w, 1, &id), "not before the date");
    days(&w, 1);
    sync(&w, 1);
    assert!(!has(&w, 1, &id));
    assert!(pending(&w, 1).is_empty());
    // Local only: no tombstone for the others, and it does not come back.
    sync(&w, 1);
    sync(&w, 0);
    assert!(has(&w, 0, &id));
    assert_eq!(w.relay.count("delete_item"), 0);
    assert!(w.e(1).store.read(|db| db.is_tombstoned(&id)).unwrap());
    assert!(!has(&w, 1, &id));
}

#[test]
fn enabling_or_shortening_gives_a_week_whatever_the_age() {
    let w = World::new(2, 2);
    let id = shared(&w, "tres vieux");
    days(&w, 40);
    set(&w, 1, CleanupPeriod::ThreeMonths);
    assert!(pending(&w, 1).is_empty());
    set(&w, 1, CleanupPeriod::OneMonth);
    let due = T0 + 40 * DAY + CLEANUP_NOTICE_MS;
    assert_eq!(pending(&w, 1), [(id.clone(), due)]);
    sync(&w, 1);
    assert!(has(&w, 1, &id));
    days(&w, 3);
    // Shortened again: what is already announced keeps its date.
    set(&w, 1, CleanupPeriod::TwoWeeks);
    assert_eq!(pending(&w, 1), [(id.clone(), due)]);
    days(&w, 4);
    sync(&w, 1);
    assert!(!has(&w, 1, &id));
}

#[test]
fn age_counts_from_creation_not_from_reception() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("parti il y a vingt jours"));
    days(&w, 20);
    set(&w, 1, CleanupPeriod::TwoWeeks);
    sync(&w, 1);
    // Received just now, but already past the period: announced, then a week.
    assert_eq!(
        pending(&w, 1),
        [(id.clone(), T0 + 20 * DAY + CLEANUP_NOTICE_MS)]
    );
    assert!(has(&w, 1, &id));
}

#[test]
fn turning_it_off_and_on_or_lengthening_starts_the_week_over() {
    let w = World::new(2, 2);
    let id = shared(&w, "x");
    days(&w, 40);
    set(&w, 1, CleanupPeriod::OneMonth);
    days(&w, 5);
    set(&w, 1, CleanupPeriod::Never);
    assert!(pending(&w, 1).is_empty());
    set(&w, 1, CleanupPeriod::OneMonth);
    assert_eq!(
        pending(&w, 1),
        [(id.clone(), T0 + 45 * DAY + CLEANUP_NOTICE_MS)]
    );
    days(&w, 5);
    set(&w, 1, CleanupPeriod::ThreeMonths);
    set(&w, 1, CleanupPeriod::OneMonth);
    assert_eq!(pending(&w, 1), [(id, T0 + 50 * DAY + CLEANUP_NOTICE_MS)]);
}

#[test]
fn pinned_archived_hidden_expiring_unsent_and_unreadable_items_stay() {
    let w = World::new(2, 2);
    let plain = shared(&w, "ordinaire");
    let pinned = shared(&w, "epingle");
    let archived = shared(&w, "archive");
    let mut d = text("secret");
    d.secret = true;
    let secret = send(&w, 0, d);
    let mut d = text("une lecture");
    d.read_policy = ReadPolicy::AfterFirstRead;
    let once = send(&w, 0, d);
    let mut d = text("expire dans un an");
    d.expires_at_ms = Some(T0 + 365 * DAY);
    let expiring = send(&w, 0, d);
    let queued = shared(&w, "en attente");
    let failed = shared(&w, "echec");
    let too_late = shared(&w, "perime avant envoi");
    let unreadable = shared(&w, "illisible");
    sync(&w, 1);
    w.e(1).pin(&pinned).unwrap();
    w.e(1).archive(&archived).unwrap();
    use crate::runtime::store::SendStatus;
    w.e(1)
        .store
        .tx(|db| {
            db.set_send_status(&queued, SendStatus::Queued)?;
            db.set_send_status(&failed, SendStatus::Failed)?;
            db.set_send_status(&too_late, SendStatus::ExpiredBeforeSend)
        })
        .unwrap();
    w.e(1).store.exec_for_test(&format!(
        "UPDATE items SET state = 'update_required' WHERE item_id = '{unreadable}'"
    ));
    set(&w, 1, CleanupPeriod::TwoWeeks);
    days(&w, 60);
    assert_eq!(pending_ids(&w, 1), std::slice::from_ref(&plain));
    days(&w, 7);
    sync(&w, 1);
    assert!(!has(&w, 1, &plain));
    for id in [
        &pinned,
        &archived,
        &secret,
        &once,
        &expiring,
        &queued,
        &failed,
        &too_late,
        &unreadable,
    ] {
        assert!(has(&w, 1, id), "{id}");
    }
}

#[test]
fn unpinning_or_unarchiving_starts_the_week_over_wherever_it_was_decided() {
    let w = World::new(2, 2);
    let pin_here = shared(&w, "1");
    let archive_here = shared(&w, "2");
    let pin_there = shared(&w, "3");
    days(&w, 40);
    set(&w, 1, CleanupPeriod::OneMonth);
    days(&w, 5);
    // Both decisions happen between two looks of the cleanup at the items.
    w.e(1).pin(&pin_here).unwrap();
    w.e(1).unpin(&pin_here).unwrap();
    w.e(1).archive(&archive_here).unwrap();
    w.e(1).unarchive(&archive_here).unwrap();
    w.e(0).pin(&pin_there).unwrap();
    sync(&w, 0);
    days(&w, 1);
    w.e(0).unpin(&pin_there).unwrap();
    sync(&w, 0);
    days(&w, 1);
    // All three were due at T0+47d; none goes, all have a new week.
    sync(&w, 1);
    let due = T0 + 47 * DAY + CLEANUP_NOTICE_MS;
    let listed = pending(&w, 1);
    assert_eq!(listed.len(), 3, "{listed:?}");
    assert!(listed.iter().all(|(_, at)| *at == due), "{listed:?}");
    for id in [&pin_here, &archive_here, &pin_there] {
        assert!(has(&w, 1, id));
    }
}

#[test]
fn nothing_is_deleted_offline_and_a_pin_made_elsewhere_is_applied_first() {
    let w = World::new(2, 2);
    let kept = shared(&w, "epingle sur l'autre");
    let gone = shared(&w, "pas epingle");
    set(&w, 1, CleanupPeriod::TwoWeeks);
    days(&w, 10);
    sync(&w, 1);
    assert_eq!(pending(&w, 1).len(), 2);
    w.e(0).pin(&kept).unwrap();
    sync(&w, 0);
    days(&w, 30);
    w.relay.set_offline(true);
    assert!(w.e(1).sync().unwrap().offline);
    assert!(has(&w, 1, &kept) && has(&w, 1, &gone));
    w.relay.set_offline(false);
    // The log cannot be read: nothing goes either.
    w.relay
        .fail_next("events", RelayError::api(500, "internal"));
    assert!(w.e(1).sync().is_err());
    assert!(has(&w, 1, &gone));
    sync(&w, 1);
    assert!(has(&w, 1, &kept));
    assert!(!has(&w, 1, &gone));
}

#[test]
fn a_skipped_part_of_the_log_starts_the_week_over() {
    let w = World::new(2, 2);
    let id = shared(&w, "x");
    set(&w, 1, CleanupPeriod::TwoWeeks);
    days(&w, 10);
    sync(&w, 1);
    days(&w, 30);
    w.relay
        .fail_next("events", RelayError::api(410, "cursor_expired"));
    let report = w.e(1).sync().unwrap();
    assert!(report.full_resync);
    assert!(has(&w, 1, &id));
    assert_eq!(pending(&w, 1), [(id, T0 + 40 * DAY + CLEANUP_NOTICE_MS)]);
}

#[test]
fn a_device_clock_set_forward_deletes_nothing() {
    let w = World::new(2, 2);
    let id = shared(&w, "x");
    set(&w, 1, CleanupPeriod::TwoWeeks);
    days(&w, 10);
    sync(&w, 1);
    // Same database, the clock of the device one year ahead of the relay's.
    let ahead = TestClock::new(T0 + 375 * DAY);
    let e = w.nodes[1].reopen(&w.relay, ahead);
    assert!(!e.sync().unwrap().offline);
    assert!(e.get_item(&id).unwrap().is_some());
}

#[test]
fn an_unreadable_decision_holds_the_deletion() {
    let w = World::new(2, 2);
    let id = shared(&w, "x");
    set(&w, 1, CleanupPeriod::TwoWeeks);
    days(&w, 10);
    sync(&w, 1);
    days(&w, 10);
    // An item state in a format this build cannot read: it may be a pin.
    let mut envelope = vec![0u8; 320];
    envelope[..4].copy_from_slice(&(crate::FORMAT_MAX + 1).to_be_bytes());
    let event = crate::new_item_id().unwrap();
    w.e(1)
        .store
        .tx(|db| db.put_pending_state(&event, 1, 1, &envelope))
        .unwrap();
    sync(&w, 1);
    assert!(has(&w, 1, &id));
    w.e(1)
        .store
        .tx(|db| db.delete_pending_state(&event))
        .unwrap();
    sync(&w, 1);
    assert!(!has(&w, 1, &id));
}

#[test]
fn keep_all_pins_what_is_announced_on_every_device() {
    let w = World::new(2, 2);
    let a = shared(&w, "a");
    let b = shared(&w, "b");
    days(&w, 8);
    let recent = shared(&w, "recent");
    days(&w, 2);
    assert_eq!(w.e(1).preview_cleanup(CleanupPeriod::TwoWeeks).unwrap(), 2);
    assert_eq!(w.e(1).preview_cleanup(CleanupPeriod::OneMonth).unwrap(), 0);
    assert!(pending(&w, 1).is_empty(), "a preview announces nothing");
    set(&w, 1, CleanupPeriod::TwoWeeks);
    assert_eq!(pending(&w, 1).len(), 2);
    assert_eq!(w.e(1).keep_pending_cleanup().unwrap(), 2);
    assert!(pending(&w, 1).is_empty());
    sync(&w, 1);
    sync(&w, 0);
    for id in [&a, &b] {
        assert!(w.e(0).get_item(id).unwrap().unwrap().pinned);
        assert!(w.e(1).get_item(id).unwrap().unwrap().pinned);
    }
    assert!(!w.e(1).get_item(&recent).unwrap().unwrap().pinned);
}

#[test]
fn the_setting_and_the_announcements_survive_a_restart() {
    let w = World::new(2, 2);
    let id = shared(&w, "x");
    set(&w, 1, CleanupPeriod::TwoWeeks);
    days(&w, 10);
    let before = pending(&w, 1);
    let e = w.nodes[1].reopen(&w.relay, w.clock.clone());
    assert_eq!(e.cleanup_period().unwrap(), CleanupPeriod::TwoWeeks);
    assert_eq!(e.pending_cleanup().unwrap()[0].delete_at_ms, before[0].1);
    assert_eq!(before[0].0, id);
}
