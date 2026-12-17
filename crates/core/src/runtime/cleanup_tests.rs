//! The automatic cleanup of old items (format-v1 §8.8.6): engine tests against the in-memory
//! relay, one per rule. A child of `tests`, so that it shares its `World` and helpers.

use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::runtime::cleanup::{CleanupPeriod, CLEANUP_MAX_PER_RUN, CLEANUP_NOTICE_MS};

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

fn listed(e: &Engine) -> Vec<(String, Option<i64>)> {
    e.pending_cleanup()
        .unwrap()
        .into_iter()
        .map(|p| (p.item_id, p.delete_at_ms))
        .collect()
}

fn pending(w: &World, i: usize) -> Vec<(String, Option<i64>)> {
    listed(w.e(i))
}

fn pending_ids(w: &World, i: usize) -> Vec<String> {
    pending(w, i).into_iter().map(|p| p.0).collect()
}

fn set(w: &World, i: usize, p: CleanupPeriod) {
    w.e(i).set_cleanup_period(p).unwrap();
}

/// What an app does once the notice is on screen.
fn show(e: &Engine) {
    let ids: Vec<String> = listed(e).into_iter().map(|p| p.0).collect();
    e.mark_cleanup_shown(&ids).unwrap();
}

/// The notice is shown, then a sync starts its week.
fn notice(w: &World, i: usize) {
    show(w.e(i));
    sync(w, i);
}

/// Device 0 sends a text item, device 1 receives it now.
fn shared(w: &World, body: &str) -> String {
    let id = send(w, 0, text(body));
    sync(w, 1);
    id
}

fn with_file(w: &World, body: &str) -> String {
    let src = w.nodes[0].dir.path().join("cleanup.bin");
    std::fs::write(&src, vec![7u8; 4096]).unwrap();
    let mut d = text(body);
    d.attachments.push(DraftAttachment {
        path: src.to_string_lossy().into_owned(),
        name: "cleanup.bin".into(),
        mime: "application/octet-stream".into(),
        thumbnail: None,
    });
    let id = send(w, 0, d);
    sync(w, 1);
    id
}

#[test]
fn off_by_default_and_nothing_is_listed_or_deleted() {
    let w = World::new(2, 2);
    let id = shared(&w, "vieux");
    assert_eq!(w.e(1).cleanup_period().unwrap(), CleanupPeriod::Never);
    days(&w, 400);
    w.e(1)
        .mark_cleanup_shown(std::slice::from_ref(&id))
        .unwrap();
    sync(&w, 1);
    assert!(has(&w, 1, &id));
    assert!(pending(&w, 1).is_empty());
    assert_eq!(w.e(1).preview_cleanup(CleanupPeriod::Never).unwrap(), 0);
    assert_eq!(w.e(1).preview_cleanup(CleanupPeriod::TwoWeeks).unwrap(), 1);
    assert_eq!(w.e(1).keep_pending_cleanup().unwrap(), 0);
}

#[test]
fn an_item_is_listed_a_week_ahead_and_deleted_from_this_device_only() {
    let w = World::new(2, 2);
    let id = shared(&w, "a effacer");
    set(&w, 1, CleanupPeriod::TwoWeeks);
    days(&w, 6);
    sync(&w, 1);
    assert!(pending(&w, 1).is_empty(), "not yet a week from the period");
    days(&w, 1);
    assert_eq!(pending(&w, 1), [(id.clone(), None)]);
    notice(&w, 1);
    assert_eq!(pending(&w, 1), [(id.clone(), Some(T0 + 14 * DAY))]);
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
fn listing_and_background_syncs_start_nothing() {
    let w = World::new(2, 2);
    let id = shared(&w, "x");
    set(&w, 1, CleanupPeriod::TwoWeeks);
    for _ in 0..4 {
        days(&w, 30);
        assert_eq!(pending(&w, 1), [(id.clone(), None)]);
        sync(&w, 1);
    }
    assert!(has(&w, 1, &id));
    // Shown, but no sync since: still not started, however long it takes.
    show(w.e(1));
    days(&w, 30);
    assert_eq!(pending(&w, 1), [(id.clone(), None)]);
    sync(&w, 1);
    assert!(has(&w, 1, &id));
    let due = T0 + 150 * DAY + CLEANUP_NOTICE_MS;
    assert_eq!(pending(&w, 1), [(id.clone(), Some(due))]);
    // Shown again: the week does not start over.
    days(&w, 3);
    notice(&w, 1);
    assert_eq!(pending(&w, 1), [(id.clone(), Some(due))]);
    days(&w, 4);
    sync(&w, 1);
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
    notice(&w, 1);
    let due = T0 + 40 * DAY + CLEANUP_NOTICE_MS;
    assert_eq!(pending(&w, 1), [(id.clone(), Some(due))]);
    assert!(has(&w, 1, &id));
    days(&w, 3);
    // Shortened again: a week already started keeps its date.
    set(&w, 1, CleanupPeriod::TwoWeeks);
    assert_eq!(pending(&w, 1), [(id.clone(), Some(due))]);
    days(&w, 4);
    sync(&w, 1);
    assert!(!has(&w, 1, &id));
}

#[test]
fn age_counts_from_reception_when_it_is_later_than_creation() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("parti il y a vingt jours"));
    days(&w, 20);
    set(&w, 1, CleanupPeriod::TwoWeeks);
    sync(&w, 1);
    assert!(pending(&w, 1).is_empty(), "received just now");
    days(&w, 7);
    assert_eq!(pending_ids(&w, 1), std::slice::from_ref(&id));
}

#[test]
fn the_date_given_by_the_relay_cannot_make_an_item_older() {
    let w = World::new(2, 2);
    let id = shared(&w, "x");
    w.e(1).store.exec_for_test(&format!(
        "UPDATE items SET created_at_ms = 0 WHERE item_id = '{id}'"
    ));
    set(&w, 1, CleanupPeriod::TwoWeeks);
    assert!(pending(&w, 1).is_empty());
    assert_eq!(w.e(1).preview_cleanup(CleanupPeriod::TwoWeeks).unwrap(), 0);
}

#[test]
fn an_imported_item_ages_from_the_date_the_sender_received_it() {
    let (w, ids, _) = world_with_history();
    days(&w, 20);
    w.e(0).start_export(&w.nodes[1].id).unwrap();
    sync(&w, 1);
    set(&w, 1, CleanupPeriod::TwoWeeks);
    // The secret is exempt; the two others are 20 days old on the device that sent them.
    let mut listed = pending_ids(&w, 1);
    listed.sort();
    let mut expected = vec![ids[0].clone(), ids[2].clone()];
    expected.sort();
    assert_eq!(listed, expected);
}

#[test]
fn turning_it_off_and_on_or_lengthening_starts_over() {
    let w = World::new(2, 2);
    let id = shared(&w, "x");
    days(&w, 40);
    set(&w, 1, CleanupPeriod::OneMonth);
    notice(&w, 1);
    days(&w, 5);
    set(&w, 1, CleanupPeriod::Never);
    assert!(pending(&w, 1).is_empty());
    set(&w, 1, CleanupPeriod::OneMonth);
    sync(&w, 1);
    assert_eq!(pending(&w, 1), [(id.clone(), None)]);
    notice(&w, 1);
    let due = |d: i64| Some(T0 + d * DAY + CLEANUP_NOTICE_MS);
    assert_eq!(pending(&w, 1), [(id.clone(), due(45))]);
    days(&w, 5);
    set(&w, 1, CleanupPeriod::ThreeMonths);
    set(&w, 1, CleanupPeriod::OneMonth);
    assert_eq!(pending(&w, 1), [(id.clone(), None)]);
    notice(&w, 1);
    assert_eq!(pending(&w, 1), [(id, due(50))]);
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
    notice(&w, 1);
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
fn unpinning_or_unarchiving_starts_over_wherever_it_was_decided() {
    let w = World::new(2, 2);
    let pin_here = shared(&w, "1");
    let archive_here = shared(&w, "2");
    let pin_there = shared(&w, "3");
    days(&w, 40);
    set(&w, 1, CleanupPeriod::OneMonth);
    notice(&w, 1);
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
    // All three were due at T0+47d; none goes, all need their notice again.
    sync(&w, 1);
    let now_listed = pending(&w, 1);
    assert_eq!(now_listed.len(), 3, "{now_listed:?}");
    assert!(
        now_listed.iter().all(|(_, at)| at.is_none()),
        "{now_listed:?}"
    );
    notice(&w, 1);
    let due = Some(T0 + 47 * DAY + CLEANUP_NOTICE_MS);
    assert!(pending(&w, 1).iter().all(|(_, at)| *at == due));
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
    notice(&w, 1);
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
fn a_pin_that_reaches_the_relay_after_the_log_was_read_is_applied_first() {
    let w = World::new(2, 2);
    let kept = shared(&w, "epingle au dernier moment");
    let gone = shared(&w, "pas epingle");
    set(&w, 1, CleanupPeriod::TwoWeeks);
    days(&w, 10);
    notice(&w, 1);
    days(&w, 10);
    let (other, id) = (w.nodes[0].engine.clone(), kept.clone());
    // Run once the page of the log is served: before the relay state is read.
    w.relay.during_next("events", move || {
        other.pin(&id).unwrap();
        assert!(!other.sync().unwrap().offline);
    });
    sync(&w, 1);
    assert!(has(&w, 1, &kept) && has(&w, 1, &gone), "the log moved");
    sync(&w, 1);
    assert!(has(&w, 1, &kept));
    assert!(!has(&w, 1, &gone));
}

#[test]
fn a_history_exported_by_a_device_behind_does_not_end_a_hold() {
    let w = World::new(3, 3);
    let pinned = shared(&w, "epingle pendant l'absence");
    let plain = shared(&w, "pas epingle");
    // Device 0 has read the log this far, and will not go further for a while.
    sync(&w, 0);
    sync(&w, 2);
    set(&w, 1, CleanupPeriod::TwoWeeks);
    days(&w, 30);
    // Device 2 pins, device 1 skips that part of the log, device 0 has not read it yet.
    w.e(2).pin(&pinned).unwrap();
    sync(&w, 2);
    w.relay
        .fail_next("events", RelayError::api(410, "cursor_expired"));
    assert!(w.e(1).sync().unwrap().full_resync);
    // Its sync cannot go past the page it is on: the history is taken behind the resync.
    w.relay.with(|s| s.stall_events = true);
    w.e(0).start_export(&w.nodes[1].id).unwrap();
    w.relay.with(|s| s.stall_events = false);
    sync(&w, 1);
    assert_eq!(w.e(1).transfers().unwrap()[0].state, "done");
    assert!(pending(&w, 1).is_empty(), "still held");
    // A history at least as recent as the resync ends the hold, with the pin.
    w.e(0).start_export(&w.nodes[1].id).unwrap();
    sync(&w, 1);
    assert_eq!(pending(&w, 1), [(plain, None)]);
    assert!(w.e(1).get_item(&pinned).unwrap().unwrap().pinned);
}

#[test]
fn a_history_is_not_exported_while_a_sync_runs() {
    let w = World::new(2, 2);
    let (e, to) = (w.nodes[0].engine.clone(), w.nodes[1].id.clone());
    let tried = Arc::new(AtomicBool::new(false));
    let ran = tried.clone();
    w.relay.during_next("events", move || {
        assert!(matches!(
            e.start_export(&to),
            Err(crate::CoreError::InvalidInput { .. })
        ));
        ran.store(true, Ordering::SeqCst);
    });
    sync(&w, 0);
    assert!(tried.load(Ordering::SeqCst));
    assert!(w.e(0).transfers().unwrap().is_empty());
    w.e(0).start_export(&w.nodes[1].id).unwrap();
}

#[test]
fn a_cleanup_that_fails_does_not_fail_the_sync() {
    let w = World::new(2, 2);
    let id = shared(&w, "x");
    set(&w, 1, CleanupPeriod::TwoWeeks);
    days(&w, 10);
    notice(&w, 1);
    days(&w, 10);
    // The relay time cannot be read.
    w.relay.fail_next("space", RelayError::api(500, "internal"));
    sync(&w, 1);
    assert!(has(&w, 1, &id));
    sync(&w, 1);
    assert!(!has(&w, 1, &id));
}

/// Makes every pass of the sync in progress find that another one was asked for meanwhile.
fn keep_sync_dirty(relay: MockRelay, e: Arc<Engine>, stop: Arc<AtomicBool>) {
    relay.clone().during_next("events", move || {
        if !stop.load(Ordering::SeqCst) {
            assert!(e.sync().unwrap().already_running);
            keep_sync_dirty(relay, e, stop);
        }
    });
}

#[test]
fn nothing_is_deleted_while_the_rounds_leave_work_behind() {
    let w = World::new(2, 2);
    let id = shared(&w, "x");
    set(&w, 1, CleanupPeriod::TwoWeeks);
    days(&w, 10);
    notice(&w, 1);
    days(&w, 10);
    let stop = Arc::new(AtomicBool::new(false));
    keep_sync_dirty(w.relay.clone(), w.nodes[1].engine.clone(), stop.clone());
    sync(&w, 1);
    assert!(has(&w, 1, &id));
    stop.store(true, Ordering::SeqCst);
    sync(&w, 1);
    assert!(!has(&w, 1, &id));
}

#[test]
fn what_was_there_at_a_full_resync_stays_until_a_history_transfer() {
    let w = World::new(2, 2);
    let before = shared(&w, "avant");
    set(&w, 1, CleanupPeriod::TwoWeeks);
    days(&w, 10);
    notice(&w, 1);
    days(&w, 30);
    w.relay
        .fail_next("events", RelayError::api(410, "cursor_expired"));
    assert!(w.e(1).sync().unwrap().full_resync);
    assert!(has(&w, 1, &before));
    assert!(pending(&w, 1).is_empty());
    let after = shared(&w, "apres");
    days(&w, 30);
    notice(&w, 1);
    days(&w, 7);
    sync(&w, 1);
    assert!(!has(&w, 1, &after), "what came later is not held");
    assert!(has(&w, 1, &before));
    assert!(pending(&w, 1).is_empty());
    // The history brings the states of that item: the hold ends, with a new notice.
    w.e(0).start_export(&w.nodes[1].id).unwrap();
    sync(&w, 1);
    assert_eq!(pending(&w, 1), [(before, None)]);
}

#[test]
fn a_device_clock_set_forward_deletes_nothing() {
    let w = World::new(2, 2);
    let id = shared(&w, "x");
    set(&w, 1, CleanupPeriod::TwoWeeks);
    days(&w, 10);
    notice(&w, 1);
    // Same database, the clock of the device one year ahead of the relay's.
    let ahead = TestClock::new(T0 + 375 * DAY);
    let e = w.nodes[1].reopen(&w.relay, ahead);
    assert!(!e.sync().unwrap().offline);
    assert!(e.get_item(&id).unwrap().is_some());
}

#[test]
fn a_week_dated_with_a_clock_ahead_starts_again_once_it_is_corrected() {
    let w = World::new(2, 2);
    let id = shared(&w, "x");
    set(&w, 1, CleanupPeriod::TwoWeeks);
    days(&w, 10);
    let clock = TestClock::new(T0 + 375 * DAY);
    let e = w.nodes[1].reopen(&w.relay, clock.clone());
    show(&e);
    assert!(!e.sync().unwrap().offline);
    // Corrected, and a new session: the week starts again, it does not wait for a year.
    clock.advance(-365 * DAY);
    let e = w.nodes[1].reopen(&w.relay, clock.clone());
    assert!(!e.sync().unwrap().offline);
    let due = T0 + 10 * DAY + CLEANUP_NOTICE_MS;
    assert_eq!(listed(&e), [(id.clone(), Some(due))]);
    days(&w, 6);
    clock.advance(6 * DAY);
    assert!(!e.sync().unwrap().offline);
    assert!(e.get_item(&id).unwrap().is_some(), "not before seven days");
    days(&w, 1);
    clock.advance(DAY);
    assert!(!e.sync().unwrap().offline);
    assert!(e.get_item(&id).unwrap().is_none());
}

#[test]
fn a_clock_behind_before_the_first_session_does_not_shorten_the_week() {
    let w = World::new(2, 2);
    let id = shared(&w, "x");
    days(&w, 60);
    // Thirty days behind, and no session: nothing tells the time of the relay yet.
    let clock = TestClock::new(T0 + 30 * DAY);
    let e = w.nodes[1].reopen(&w.relay, clock.clone());
    e.set_cleanup_period(CleanupPeriod::TwoWeeks).unwrap();
    show(&e);
    assert_eq!(listed(&e), [(id.clone(), None)]);
    // The clock is corrected, then the first sync.
    clock.advance(30 * DAY);
    assert!(!e.sync().unwrap().offline);
    assert!(e.get_item(&id).unwrap().is_some());
    let due = T0 + 60 * DAY + CLEANUP_NOTICE_MS;
    assert_eq!(listed(&e), [(id.clone(), Some(due))]);
    days(&w, 7);
    clock.advance(7 * DAY);
    assert!(!e.sync().unwrap().offline);
    assert!(e.get_item(&id).unwrap().is_none());
}

#[test]
fn a_clock_behind_during_the_first_sync_does_not_shorten_the_week() {
    let w = World::new(2, 2);
    let id = shared(&w, "x");
    days(&w, 60);
    let clock = TestClock::new(T0 + 30 * DAY);
    let e = w.nodes[1].reopen(&w.relay, clock.clone());
    e.set_cleanup_period(CleanupPeriod::TwoWeeks).unwrap();
    show(&e);
    assert!(!e.sync().unwrap().offline);
    // Corrected after the week was started.
    clock.advance(30 * DAY);
    assert!(!e.sync().unwrap().offline);
    assert!(e.get_item(&id).unwrap().is_some());
}

#[test]
fn a_clock_set_back_during_a_session_does_not_shorten_the_week() {
    let w = World::new(2, 2);
    let id = shared(&w, "x");
    days(&w, 60);
    let clock = TestClock::new(T0 + 60 * DAY);
    let e = w.nodes[1].reopen(&w.relay, clock.clone());
    assert!(!e.sync().unwrap().offline);
    e.set_cleanup_period(CleanupPeriod::TwoWeeks).unwrap();
    clock.advance(-30 * DAY);
    show(&e);
    assert!(!e.sync().unwrap().offline);
    clock.advance(30 * DAY);
    assert!(!e.sync().unwrap().offline);
    assert!(e.get_item(&id).unwrap().is_some());
    days(&w, 6);
    clock.advance(6 * DAY);
    assert!(!e.sync().unwrap().offline);
    assert!(e.get_item(&id).unwrap().is_some(), "not before seven days");
    days(&w, 1);
    clock.advance(DAY);
    assert!(!e.sync().unwrap().offline);
    assert!(e.get_item(&id).unwrap().is_none());
}

#[test]
fn an_unreadable_decision_holds_the_deletion() {
    let w = World::new(2, 2);
    let id = shared(&w, "x");
    set(&w, 1, CleanupPeriod::TwoWeeks);
    days(&w, 10);
    notice(&w, 1);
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
fn a_release_is_sent_only_for_a_file_the_relay_still_holds() {
    for (wait, releases) in [(7, 1), (40, 0)] {
        let w = World::new(2, 2);
        let plain = shared(&w, "sans fichier");
        let file = with_file(&w, "avec fichier");
        set(&w, 1, CleanupPeriod::TwoWeeks);
        days(&w, wait);
        notice(&w, 1);
        days(&w, 7);
        let before = w.relay.count("ack_item");
        sync(&w, 1);
        assert!(!has(&w, 1, &plain) && !has(&w, 1, &file));
        sync(&w, 1);
        assert_eq!(w.relay.count("ack_item") - before, releases, "{wait} days");
    }
}

#[test]
fn a_run_deletes_a_bounded_number_of_items() {
    let w = World::new(2, 2);
    for i in 0..=CLEANUP_MAX_PER_RUN {
        send(&w, 0, text(&format!("{i}")));
    }
    sync(&w, 1);
    set(&w, 1, CleanupPeriod::TwoWeeks);
    days(&w, 7);
    notice(&w, 1);
    days(&w, 7);
    sync(&w, 1);
    assert_eq!(w.e(1).list_items().unwrap().len(), 1);
    sync(&w, 1);
    assert!(w.e(1).list_items().unwrap().is_empty());
}

#[test]
fn keep_all_pins_what_is_listed_on_every_device() {
    let w = World::new(2, 2);
    let a = shared(&w, "a");
    let b = shared(&w, "b");
    days(&w, 8);
    let recent = shared(&w, "recent");
    days(&w, 2);
    assert_eq!(w.e(1).preview_cleanup(CleanupPeriod::TwoWeeks).unwrap(), 2);
    assert_eq!(w.e(1).preview_cleanup(CleanupPeriod::OneMonth).unwrap(), 0);
    assert!(pending(&w, 1).is_empty(), "a preview changes nothing");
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
fn the_setting_and_the_notices_survive_a_restart() {
    let w = World::new(2, 2);
    let id = shared(&w, "x");
    set(&w, 1, CleanupPeriod::TwoWeeks);
    days(&w, 10);
    show(w.e(1));
    // Shown before the restart, dated after it.
    let e = w.nodes[1].reopen(&w.relay, w.clock.clone());
    assert_eq!(e.cleanup_period().unwrap(), CleanupPeriod::TwoWeeks);
    assert!(!e.sync().unwrap().offline);
    let before = listed(&e);
    assert_eq!(before, [(id, Some(T0 + 10 * DAY + CLEANUP_NOTICE_MS))]);
    let e = w.nodes[1].reopen(&w.relay, w.clock.clone());
    assert_eq!(listed(&e), before);
}

#[test]
fn clocks_that_both_go_back_for_a_while_do_not_shorten_the_week() {
    let w = World::new(2, 2);
    let id = shared(&w, "x");
    days(&w, 60);
    set(&w, 1, CleanupPeriod::TwoWeeks);
    notice(&w, 1);
    days(&w, 1);
    // Device and relay both thirty days behind for one sync, then right again.
    days(&w, -30);
    sync(&w, 1);
    days(&w, 30);
    sync(&w, 1);
    assert!(has(&w, 1, &id), "not before seven days");
}
