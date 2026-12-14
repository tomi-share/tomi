//! The read state shared by the devices (format-v1 §8.11, `spec/read-contract.md`): engine
//! tests against the in-memory relay. A child of `tests`, so that it shares its `World` and
//! helpers.

use super::*;
use crate::runtime::store::{NewOp, OpKind};
use crate::{ReadState, READ_MAX_ITEMS};

fn read_of(w: &World, i: usize, id: &str) -> bool {
    w.e(i).get_item(id).unwrap().unwrap().read
}

fn read_state_of(w: &World, i: usize, id: &str) -> Option<ReadState> {
    w.e(i).store.read(|db| db.read_book()).unwrap().state(id)
}

/// A sealed read decision of `signer` for `ids`, as the relay would list it from node `from`.
fn read_event_by(
    w: &World,
    from: usize,
    signer: &DeviceKeys,
    ids: &[&str],
    at_ms: u64,
    read: bool,
) -> EventData {
    let ids: Vec<String> = ids.iter().map(|s| (*s).to_owned()).collect();
    let st = signer.sign_read(&w.space_id, &ids, at_ms, read).unwrap();
    let key = w
        .e(from)
        .read_crypto(|c, _| Ok(c.ring.current()?.clone()))
        .unwrap();
    let eid = crate::new_item_id().unwrap();
    EventData::ItemState {
        envelope: crate::seal_item_state(&st, &eid, &key).unwrap(),
        event_id: eid,
        device_id: w.nodes[from].id.clone(),
        key_epoch: key.epoch(),
    }
}

fn read_event(w: &World, from: usize, ids: &[&str], at_ms: u64, read: bool) -> EventData {
    read_event_by(w, from, &w.nodes[from].keys(), ids, at_ms, read)
}

fn read_once(s: &str) -> OutgoingDraft {
    let mut d = text(s);
    d.read_policy = ReadPolicy::AfterFirstRead;
    d.secret = true;
    d
}

#[test]
fn read_on_one_device_is_read_on_all_of_them() {
    let w = World::new(3, 3);
    let id = send(&w, 0, text("lu une fois, lu partout"));
    w.e(1).sync().unwrap();
    w.e(2).sync().unwrap();
    // Before any decision: read where it was sent, unread where it was received.
    assert!(read_of(&w, 0, &id));
    assert!(!read_of(&w, 1, &id) && !read_of(&w, 2, &id));
    assert_eq!(read_state_of(&w, 0, &id), None);

    w.e(1).mark_read(&id).unwrap();
    assert!(read_of(&w, 1, &id), "immediate local effect");
    assert_eq!(w.relay.count("post_item_state"), 0, "through the outbox");
    w.e(1).sync().unwrap();
    assert_eq!(w.relay.count("post_item_state"), 1);
    // The relay is never told who read what: the per-device receipt is no longer sent.
    assert_eq!(w.relay.count("read_item"), 0);

    w.e(2).sync().unwrap();
    w.e(0).sync().unwrap();
    assert!(read_of(&w, 2, &id), "read on the third device too");
    let state = read_state_of(&w, 1, &id);
    assert!(state.is_some_and(|s| s.read));
    assert_eq!(read_state_of(&w, 2, &id), state);
    assert_eq!(read_state_of(&w, 0, &id), state);

    // Idempotent everywhere: nothing more is sent.
    for i in 0..3 {
        w.e(i).mark_read(&id).unwrap();
        w.e(i).sync().unwrap();
    }
    assert_eq!(w.relay.count("post_item_state"), 1);
    // A read decision is nothing else: no download, no tombstone.
    assert_eq!(w.relay.count("get_blob_range"), 0);
    assert_eq!(w.relay.count("post_tombstone"), 0);
}

#[test]
fn an_item_can_be_marked_unread_again_also_where_it_was_sent() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("a relire"));
    w.e(1).sync().unwrap();
    // Unread on an item that shows unread: nothing to decide.
    w.e(1).mark_unread(&id).unwrap();
    w.e(1).sync().unwrap();
    assert_eq!(w.relay.count("post_item_state"), 0);

    // The device that sent it marks it unread: it is unread on both.
    w.e(0).mark_unread(&id).unwrap();
    assert!(!read_of(&w, 0, &id));
    w.e(0).sync().unwrap();
    w.e(1).sync().unwrap();
    assert!(!read_of(&w, 1, &id));

    w.e(1).mark_read(&id).unwrap();
    w.e(1).sync().unwrap();
    w.e(0).sync().unwrap();
    assert!(read_of(&w, 0, &id) && read_of(&w, 1, &id));
    w.clock.advance(5_000);
    w.e(1).mark_unread(&id).unwrap();
    w.e(1).sync().unwrap();
    w.e(0).sync().unwrap();
    assert!(!read_of(&w, 0, &id) && !read_of(&w, 1, &id));
    assert_eq!(read_state_of(&w, 0, &id), read_state_of(&w, 1, &id));
    assert_eq!(w.relay.count("post_item_state"), 3);
}

#[test]
fn an_item_marked_unread_is_not_read_again_by_being_seen() {
    let w = World::new(2, 2);
    let fresh = send(&w, 0, text("fresh"));
    let kept = send(&w, 0, text("kept"));
    w.e(1).sync().unwrap();
    w.e(1).mark_read(&kept).unwrap();
    w.e(1).mark_unread(&kept).unwrap();
    for _ in 0..2 {
        w.e(0).sync().unwrap();
        w.e(1).sync().unwrap();
    }

    // On screen for a moment, here and on the device that sent it: only the item nobody
    // decided about is read.
    let seen = [fresh.clone(), kept.clone()];
    w.e(1).mark_seen(&seen).unwrap();
    w.e(0).mark_seen(&seen).unwrap();
    for _ in 0..2 {
        w.e(0).sync().unwrap();
        w.e(1).sync().unwrap();
    }
    for i in 0..2 {
        assert!(read_of(&w, i, &fresh));
        assert!(!read_of(&w, i, &kept));
    }

    // A deliberate act reads it.
    w.e(0).mark_read(&kept).unwrap();
    for _ in 0..2 {
        w.e(0).sync().unwrap();
        w.e(1).sync().unwrap();
    }
    assert!(read_of(&w, 1, &kept));
}

#[test]
fn several_items_are_one_decision_and_a_long_list_is_split() {
    let w = World::new(2, 2);
    let ids: Vec<String> = (0..READ_MAX_ITEMS + 1)
        .map(|i| send(&w, 0, text(&format!("n{i}"))))
        .collect();
    w.e(1).sync().unwrap();

    // Three of them, one twice, and an id nobody knows: one event.
    let mut some = ids[..3].to_vec();
    some.push(ids[0].clone());
    some.push(UNKNOWN_ITEM.to_owned());
    w.e(1).mark_read_many(&some).unwrap();
    w.e(1).sync().unwrap();
    assert_eq!(w.relay.count("post_item_state"), 1);
    assert_eq!(read_state_of(&w, 1, UNKNOWN_ITEM), None);
    assert!(ids[..3].iter().all(|id| read_of(&w, 1, id)));
    assert!(!read_of(&w, 1, &ids[3]));

    // All of them: the three already read are left out, the 98 others fit one statement.
    w.e(1).mark_read_many(&ids).unwrap();
    w.e(1).sync().unwrap();
    assert_eq!(w.relay.count("post_item_state"), 2);
    // Marking every one unread again is more than one statement can carry.
    w.clock.advance(1_000);
    for id in &ids {
        w.e(1).mark_unread(id).unwrap();
    }
    w.e(1).sync().unwrap();
    w.e(1).mark_read_many(&ids).unwrap();
    assert_eq!(
        w.e(1).store.read(|db| db.pending_ops()).unwrap().len(),
        2,
        "101 items: a statement of 100 and one of 1"
    );
    w.e(1).sync().unwrap();
    w.e(0).sync().unwrap();
    assert!(ids
        .iter()
        .all(|id| read_state_of(&w, 0, id) == read_state_of(&w, 1, id)));
    assert!(ids
        .iter()
        .all(|id| read_of(&w, 0, id) && read_of(&w, 1, id)));
}

#[test]
fn marking_read_never_consumes_a_read_once_item_and_consume_does() {
    let w = World::new(2, 2);
    let id = send(&w, 0, read_once("code a usage unique"));
    w.e(1).sync().unwrap();
    assert!(w.e(1).store.read(|db| db.pending_ops()).unwrap().is_empty());

    // Seen on screen, "mark all as read": it stays, untouched and unread, and nothing leaves.
    w.e(1).mark_read(&id).unwrap();
    w.e(1).mark_read_many(std::slice::from_ref(&id)).unwrap();
    w.e(1).mark_unread(&id).unwrap();
    let v = w.e(1).get_item(&id).unwrap().expect("still there");
    assert!(!v.read);
    assert_eq!(read_state_of(&w, 1, &id), None);
    assert!(w.e(1).store.read(|db| db.pending_ops()).unwrap().is_empty());
    assert_eq!(w.relay.count("post_tombstone"), 0);

    // Its author looking at it is not the reading it waits for.
    w.e(0).consume(&id).unwrap();
    assert!(w.e(0).get_item(&id).unwrap().is_some());

    // Revealed on the device that received it: erased everywhere.
    w.e(1).consume(&id).unwrap();
    assert!(w.e(1).get_item(&id).unwrap().is_none());
    w.e(1).sync().unwrap();
    w.e(0).sync().unwrap();
    assert!(w.e(0).get_item(&id).unwrap().is_none());
    assert_eq!(w.relay.count("post_tombstone"), 1);
}

#[test]
fn consume_marks_an_ordinary_item_read() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("ouvert"));
    w.e(1).sync().unwrap();
    w.e(1).consume(&id).unwrap();
    assert!(read_of(&w, 1, &id));
    w.e(1).consume(UNKNOWN_ITEM).unwrap();
    w.e(1).sync().unwrap();
    assert_eq!(w.relay.count("post_item_state"), 1);
    assert_eq!(w.relay.count("post_tombstone"), 0);
}

#[test]
fn an_unreadable_item_is_not_marked_by_this_device_but_follows_the_others() {
    let w = World::new(2, 2);
    let id = crate::new_item_id().unwrap();
    let mut garbage = vec![0, 0, 0, 1, 0, 0, 0, 1];
    garbage.extend_from_slice(&uuid_bytes(&id));
    garbage.extend_from_slice(&[0x55; 200]);
    w.relay.with(|s| {
        s.push(
            EventData::Item {
                item_id: id.clone(),
                sender_device_id: w.nodes[0].id.clone(),
                created_at_ms: T0,
                expires_at_ms: T0 + 100_000,
                key_epoch: 1,
                envelope: garbage,
                blobs: vec![],
                ring: false,
            },
            None,
        )
    });
    w.e(1).sync().unwrap();
    let ops = w.e(1).store.read(|db| db.pending_ops()).unwrap().len();
    // Nothing was read here: no decision is made for it.
    w.e(1).mark_read(&id).unwrap();
    w.e(1).consume(&id).unwrap();
    assert!(!read_of(&w, 1, &id));
    assert_eq!(read_state_of(&w, 1, &id), None);
    assert_eq!(w.e(1).store.read(|db| db.pending_ops()).unwrap().len(), ops);
    // Another device could read it and says so: the state is kept all the same.
    w.relay
        .with(|s| s.push(read_event(&w, 0, &[&id], T0 as u64 + 10, true), None));
    w.e(1).sync().unwrap();
    assert!(read_of(&w, 1, &id));
}

#[test]
fn a_decision_that_arrives_before_its_item_is_applied_when_the_item_comes() {
    let w = World::new(2, 2);
    let id = crate::new_item_id().unwrap();
    w.relay
        .with(|s| s.push(read_event(&w, 0, &[&id], T0 as u64 + 10, true), None));
    w.e(1).sync().unwrap();
    assert!(w.e(1).get_item(&id).unwrap().is_none());
    assert!(read_state_of(&w, 1, &id).is_some_and(|s| s.read));
    let mut d = text("arrive apres sa lecture");
    d.id = Some(id.clone());
    send(&w, 0, d);
    w.e(1).sync().unwrap();
    assert!(read_of(&w, 1, &id), "born read");
}

#[test]
fn older_and_replayed_decisions_change_nothing_and_a_tie_reads() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("convergence"));
    w.e(1).sync().unwrap();
    let at = T0 as u64 + 50_000;
    let push = |data: EventData| {
        w.relay.with(|s| s.push(data, None));
        w.e(1).sync().unwrap();
    };
    let newer = read_event(&w, 0, &[&id], at, true);
    push(newer.clone());
    assert!(read_of(&w, 1, &id));
    // An older "unread" loses, whatever the order of arrival.
    push(read_event(&w, 0, &[&id], at - 1, false));
    assert!(read_of(&w, 1, &id));
    // Same time: read wins.
    push(read_event(&w, 0, &[&id], at, false));
    assert_eq!(
        read_state_of(&w, 1, &id),
        Some(ReadState {
            read: true,
            at_ms: at
        })
    );
    // A later one wins.
    push(read_event(&w, 0, &[&id], at + 1, false));
    assert!(!read_of(&w, 1, &id));
    // The same event listed again (another seq) changes nothing.
    push(newer);
    assert!(!read_of(&w, 1, &id));
    assert!(w.e(1).store.read(|db| db.diagnostics()).unwrap().is_empty());
}

#[test]
fn a_forged_decision_is_refused_as_a_whole_and_logged_without_content() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("x"));
    w.e(1).sync().unwrap();
    // Signed by a device that is not a member of the space.
    let stranger = DeviceKeys::generate().unwrap();
    w.relay.with(|s| {
        s.push(
            read_event_by(&w, 0, &stranger, &[&id], T0 as u64 + 10, true),
            None,
        )
    });
    w.e(1).sync().unwrap();
    assert!(!read_of(&w, 1, &id));
    assert_eq!(read_state_of(&w, 1, &id), None);
    let diag = w.e(1).store.read(|db| db.diagnostics()).unwrap();
    assert!(diag
        .iter()
        .any(|(_, k, d)| k == "read_refused" && d == "untrusted_signer"));
}

#[test]
fn deleting_an_item_forgets_its_state_and_a_decision_skips_what_is_deleted() {
    let w = World::new(2, 2);
    let gone = send(&w, 0, text("a supprimer"));
    let kept = send(&w, 0, text("a garder"));
    w.e(1).sync().unwrap();
    w.e(1).mark_read(&gone).unwrap();
    assert!(read_state_of(&w, 1, &gone).is_some());
    w.e(1).delete_local(&gone).unwrap();
    assert_eq!(read_state_of(&w, 1, &gone), None);
    // Marking a deleted item does nothing.
    w.e(1).mark_read(&gone).unwrap();
    assert_eq!(read_state_of(&w, 1, &gone), None);

    // Deleted everywhere by A: both forget.
    w.e(1).sync().unwrap();
    w.e(0).sync().unwrap();
    assert!(read_state_of(&w, 0, &gone).is_some());
    w.e(0).delete_everywhere(&gone).unwrap();
    assert_eq!(read_state_of(&w, 0, &gone), None);
    w.e(0).sync().unwrap();
    w.e(1).sync().unwrap();

    // A decision about both: the deleted one is skipped, the other one is applied.
    w.relay.with(|s| {
        s.push(
            read_event(&w, 0, &[&gone, &kept], T0 as u64 + 999_999, true),
            None,
        )
    });
    w.e(1).sync().unwrap();
    assert_eq!(read_state_of(&w, 1, &gone), None);
    assert!(read_of(&w, 1, &kept));
}

#[test]
fn the_read_state_survives_a_restart() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("persiste"));
    w.e(1).sync().unwrap();
    w.e(1).mark_read(&id).unwrap();
    let state = read_state_of(&w, 1, &id);
    let again = w.nodes[1].reopen(&w.relay, w.clock.clone());
    assert!(again.get_item(&id).unwrap().unwrap().read);
    assert_eq!(
        again.store.read(|db| db.read_book()).unwrap().state(&id),
        state
    );
    // The decision made before the restart still leaves.
    again.sync().unwrap();
    assert_eq!(w.relay.count("post_item_state"), 1);
}

#[test]
fn offline_the_decision_is_applied_locally_and_sent_later() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("hors ligne"));
    w.e(1).sync().unwrap();
    w.relay.set_offline(true);
    w.e(1).mark_read(&id).unwrap();
    assert!(read_of(&w, 1, &id));
    assert!(w.e(1).sync().unwrap().offline);
    w.relay.set_offline(false);
    w.e(1).sync().unwrap();
    w.e(0).sync().unwrap();
    assert!(read_state_of(&w, 0, &id).is_some_and(|s| s.read));
}

#[test]
fn the_read_state_is_transferred_with_the_history_and_an_imported_item_reads_everywhere() {
    let (w, ids, _) = world_with_history();
    // A decided about the first one (unread again); nobody decided about the others, which A
    // shows read because it sent them.
    w.e(0).mark_unread(&ids[0]).unwrap();
    let decided = read_state_of(&w, 0, &ids[0]);
    w.e(0).start_export(&w.nodes[1].id).unwrap();
    w.e(1).sync().unwrap();
    assert_eq!(w.e(1).transfers().unwrap()[0].state, "done");
    let first = w.e(1).get_item(&ids[0]).unwrap().unwrap();
    assert_eq!(first.origin, ItemOrigin::Imported);
    assert!(!first.read);
    assert_eq!(read_state_of(&w, 1, &ids[0]), decided);
    assert!(read_of(&w, 1, &ids[2]), "as the sender showed it");
    assert_eq!(read_state_of(&w, 1, &ids[2]), None);

    // Read on the new device: read on the old one, without an ack, a release or a receipt.
    let acks = w.relay.count("ack_item");
    w.e(1).mark_read(&ids[0]).unwrap();
    w.e(1).sync().unwrap();
    w.e(0).sync().unwrap();
    assert!(read_of(&w, 0, &ids[0]));
    assert_eq!(w.relay.count("ack_item"), acks);
    assert_eq!(w.relay.count("read_item"), 0);
}

#[test]
fn a_newer_local_decision_is_not_overwritten_by_an_older_import() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("lu puis non lu"));
    w.e(1).sync().unwrap();
    w.e(1).mark_read(&id).unwrap();
    w.e(1).sync().unwrap();
    w.e(0).sync().unwrap();
    // B marks it unread; A has not seen it when it exports its (older) state to B.
    w.clock.advance(10_000);
    w.e(1).mark_unread(&id).unwrap();
    w.e(0).start_export(&w.nodes[1].id).unwrap();
    w.e(1).sync().unwrap();
    assert_eq!(w.e(1).transfers().unwrap()[0].state, "done");
    assert!(!read_of(&w, 1, &id));
    w.e(0).sync().unwrap();
    assert!(!read_of(&w, 0, &id));
}

#[test]
fn a_read_left_in_the_outbox_by_an_earlier_build_becomes_a_shared_decision() {
    let w = World::new(3, 3);
    let id = send(&w, 0, text("lu avant la mise a jour"));
    let other = send(&w, 0, text("supprime entre-temps"));
    w.e(1).sync().unwrap();
    w.e(2).sync().unwrap();
    // What the earlier build left: the item read locally and a `read` receipt to send.
    w.e(1)
        .store
        .tx(|db| {
            db.set_item_read(&id, true)?;
            for item in [&id, &other, &UNKNOWN_ITEM.to_owned()] {
                let mut op = NewOp::new(OpKind::Read);
                op.item_id = Some(item.clone());
                db.enqueue_op(&op, T0)?;
            }
            Ok(())
        })
        .unwrap();
    w.e(1).sync().unwrap();
    assert_eq!(w.relay.count("read_item"), 0, "the receipt is never sent");
    assert_eq!(
        w.relay.count("post_item_state"),
        1,
        "only the item still read"
    );
    assert!(w.e(1).store.read(|db| db.pending_ops()).unwrap().is_empty());
    w.e(2).sync().unwrap();
    assert!(read_of(&w, 2, &id));
    assert!(!read_of(&w, 2, &other));
}

#[test]
fn the_receipt_of_an_earlier_build_is_accepted_and_shows_nothing() {
    let w = World::new(3, 3);
    let id = send(&w, 0, text("recu"));
    w.e(1).sync().unwrap();
    // A device that still runs an earlier build tells the relay it read the item.
    w.relay.with(|s| {
        s.push(
            EventData::Read {
                item_id: id.clone(),
                device_id: w.nodes[2].id.clone(),
                read_at_ms: T0 + 5,
            },
            None,
        )
    });
    w.e(1).sync().unwrap();
    assert!(
        !read_of(&w, 1, &id),
        "a receipt of one device is no decision"
    );
    assert_eq!(read_state_of(&w, 1, &id), None);
    assert!(w.e(1).store.read(|db| db.diagnostics()).unwrap().is_empty());
}
