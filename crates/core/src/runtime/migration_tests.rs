//! Migration of a space to another relay (`docs/relay-migration.md`), with two in-memory relays
//! on the same network.

use super::*;
use crate::pin::seal_item_state;
use crate::CoreError;

const OLD: &str = "https://relay.example.org";
const NEW: &str = "https://relay2.example.org";
const INVITATION: &str = "invitation-of-the-new-relay";

fn new_relay(w: &World) -> MockRelay {
    let relay = MockRelay::uninitialized(w.clock.clone(), INVITATION);
    relay.with(|s| s.authority = "relay2.example.org".into());
    w.relay.link(&relay);
    relay
}

/// Two devices that have synced once, and an empty relay next to theirs.
fn two_devices() -> (World, MockRelay) {
    let w = World::new(2, 2);
    for i in 0..2 {
        w.e(i).sync().unwrap();
    }
    let relay = new_relay(&w);
    (w, relay)
}

fn url_of(e: &Engine) -> String {
    e.relay_url().unwrap().trim_end_matches('/').to_owned()
}

fn read_on(w: &World, reader: usize, item_id: &str) -> String {
    w.e(reader).sync().unwrap();
    plain_of(&w.e(reader).get_item(item_id).unwrap().unwrap())
}

fn exchange(w: &World, a: &str, b: &str) {
    let id = send(w, 0, text(a));
    assert_eq!(read_on(w, 1, &id), a);
    let id = send(w, 1, text(b));
    assert_eq!(read_on(w, 0, &id), b);
}

/// A declaration signed with `signer`, posted by device 0 on the relay it uses.
fn post_declaration(w: &World, signer: &DeviceKeys, epoch: u32, url: &str) {
    let e = w.e(0);
    let statement = signer
        .sign_relay_migration(&w.space_id, epoch, url, T0 as u64)
        .unwrap();
    let event_id = crate::crypto::new_uuid().unwrap();
    let (key_epoch, envelope) = e
        .read_crypto(|c, _| {
            let key = c.ring.current()?;
            Ok((key.epoch(), seal_item_state(&statement, &event_id, key)?))
        })
        .unwrap();
    e.ensure_session().unwrap();
    e.transport
        .post_item_state(&event_id, key_epoch, &envelope)
        .unwrap();
}

#[test]
fn a_space_moves_to_another_relay_without_pairing_again() {
    let (w, relay) = two_devices();
    let before = send(&w, 0, text("avant"));
    assert_eq!(read_on(&w, 1, &before), "avant");

    w.e(0).start_relay_migration(NEW, INVITATION).unwrap();
    assert_eq!(url_of(w.e(0)), NEW);
    assert_eq!(relay.count("adopt_space"), 1);
    assert_eq!(w.e(0).pending_relay_migration().unwrap(), None);

    // The other device is told, and nothing moves by itself.
    w.e(1).sync().unwrap();
    w.e(1).sync().unwrap();
    assert_eq!(url_of(w.e(1)), OLD);
    let pending = w.e(1).pending_relay_migration().unwrap().unwrap();
    assert_eq!(pending.new_relay_url, NEW);
    assert_eq!(pending.issued_by_device_id, w.nodes[0].id);
    assert!(!pending.issued_by_name.is_empty());

    // Sent on the new relay before the other device followed.
    let meanwhile = send(&w, 0, text("pendant"));

    w.e(1)
        .confirm_relay_migration(&pending.new_relay_url, pending.migration_epoch)
        .unwrap();
    assert_eq!(url_of(w.e(1)), NEW);
    assert_eq!(w.e(1).pending_relay_migration().unwrap(), None);
    assert_eq!(read_on(&w, 1, &meanwhile), "pendant");
    exchange(&w, "apres", "reponse");
    // What was there stays.
    assert_eq!(
        plain_of(&w.e(1).get_item(&before).unwrap().unwrap()),
        "avant"
    );

    // The move survives a restart.
    let reopened = w.nodes[1].reopen(&w.relay, w.clock.clone());
    assert_eq!(url_of(&reopened), NEW);
    let again = send(&w, 0, text("encore"));
    reopened.sync().unwrap();
    assert_eq!(
        plain_of(&reopened.get_item(&again).unwrap().unwrap()),
        "encore"
    );
}

#[test]
fn only_what_was_shown_is_confirmed_and_dismissing_stays() {
    let (w, _relay) = two_devices();
    w.e(0).start_relay_migration(NEW, INVITATION).unwrap();
    w.e(1).sync().unwrap();

    let pending = w.e(1).pending_relay_migration().unwrap().unwrap();
    // Mismatched URL or epoch is refused (even if `pending_relay_migration` was called).
    assert!(matches!(
        w.e(1)
            .confirm_relay_migration("https://other.example.org", pending.migration_epoch),
        Err(CoreError::InvalidInput { .. })
    ));
    assert!(matches!(
        w.e(1)
            .confirm_relay_migration(&pending.new_relay_url, pending.migration_epoch + 1),
        Err(CoreError::InvalidInput { .. })
    ));
    assert_eq!(url_of(w.e(1)), OLD);

    w.e(1).dismiss_relay_migration().unwrap();
    assert_eq!(w.e(1).pending_relay_migration().unwrap(), None);
    assert!(w
        .e(1)
        .confirm_relay_migration(&pending.new_relay_url, pending.migration_epoch)
        .is_err());
    w.e(1).sync().unwrap();
    assert_eq!(url_of(w.e(1)), OLD);
    assert_eq!(w.e(1).pending_relay_migration().unwrap(), None);

    // Dismissed is not for ever: the user can still move by hand.
    w.e(1).switch_relay_emergency(NEW, None).unwrap();
    exchange(&w, "un", "deux");
}

#[test]
fn each_device_moves_by_hand_when_the_old_relay_is_gone() {
    let (w, relay) = two_devices();
    w.relay.set_offline(true);

    for url in ["http://relay2.example.org", "not a url", ""] {
        assert!(w
            .e(0)
            .switch_relay_emergency(url, Some(INVITATION))
            .is_err());
    }
    // A wrong invitation changes nothing.
    assert!(w.e(0).switch_relay_emergency(NEW, Some("wrong")).is_err());
    assert_eq!(url_of(w.e(0)), OLD);
    assert!(matches!(
        w.e(0).switch_relay_emergency(OLD, None),
        Err(CoreError::InvalidInput { .. })
    ));

    w.e(0)
        .switch_relay_emergency(NEW, Some(INVITATION))
        .unwrap();
    assert_eq!(url_of(w.e(0)), NEW);
    assert_eq!(relay.count("post_item_state"), 0);
    w.e(1).switch_relay_emergency(NEW, None).unwrap();
    assert_eq!(url_of(w.e(1)), NEW);
    exchange(&w, "un", "deux");
    // `set_relay` still refuses to move a paired device.
    assert!(w.e(1).set_relay(OLD).is_err());
}

#[test]
fn an_old_declaration_never_moves_a_device_back() {
    let (w, relay) = two_devices();
    w.e(0).start_relay_migration(NEW, INVITATION).unwrap();
    w.e(1).sync().unwrap();
    let first = w.e(1).pending_relay_migration().unwrap().unwrap();
    w.e(1)
        .confirm_relay_migration(&first.new_relay_url, first.migration_epoch)
        .unwrap();
    w.e(1).sync().unwrap();
    let signer = w.nodes[0].keys();

    // An epoch already applied, a signer nobody knows, an epoch too far ahead, the relay in use.
    post_declaration(&w, &signer, 1, OLD);
    post_declaration(
        &w,
        &DeviceKeys::generate().unwrap(),
        first.migration_epoch + 1,
        OLD,
    );
    post_declaration(&w, &signer, u32::MAX, OLD);
    post_declaration(&w, &signer, first.migration_epoch + 2, NEW);
    w.e(1).sync().unwrap();
    assert_eq!(w.e(1).pending_relay_migration().unwrap(), None);
    assert_eq!(url_of(w.e(1)), NEW);

    // A later one within the 7-day future window is shown; still nothing moves.
    post_declaration(&w, &signer, first.migration_epoch + 10, OLD);
    w.e(1).sync().unwrap();
    let pending = w.e(1).pending_relay_migration().unwrap().unwrap();
    assert_eq!(pending.new_relay_url, OLD);
    assert_eq!(url_of(w.e(1)), NEW);
    assert!(relay.count("post_item_state") >= 4);
}

#[test]
fn a_lost_answer_is_finished_by_calling_again() {
    let (w, relay) = two_devices();
    relay.lose_next_response("adopt_space");
    assert!(w.e(0).start_relay_migration(NEW, INVITATION).is_err());
    assert_eq!(url_of(w.e(0)), OLD);
    assert!(w.e(0).sync().is_ok());

    w.e(0).start_relay_migration(NEW, INVITATION).unwrap();
    assert_eq!(url_of(w.e(0)), NEW);
    w.e(1).sync().unwrap();
    let p = w.e(1).pending_relay_migration().unwrap().unwrap();
    w.e(1)
        .confirm_relay_migration(&p.new_relay_url, p.migration_epoch)
        .unwrap();
    exchange(&w, "un", "deux");
}

#[test]
fn a_device_that_missed_rotations_follows_them_on_the_new_relay() {
    let (w, relay) = two_devices();
    for _ in 0..3 {
        assert!(w.e(0).rotate_for_test());
        w.e(0).sync().unwrap();
    }
    // Device 1 has seen none of the three.
    assert_eq!(w.relay.with(|s| s.key_epoch), 4);
    w.relay.set_offline(true);

    w.e(0)
        .switch_relay_emergency(NEW, Some(INVITATION))
        .unwrap();
    // The three rotations, then one more, as after a restore.
    assert_eq!(relay.with(|s| s.key_epoch), 5);
    w.e(1).switch_relay_emergency(NEW, None).unwrap();
    w.e(1).sync().unwrap();
    exchange(&w, "un", "deux");
}

#[test]
fn no_monthly_rotation_on_a_relay_that_is_about_to_be_left() {
    let (w, _relay) = two_devices();
    w.e(0).start_relay_migration(NEW, INVITATION).unwrap();
    w.e(1).sync().unwrap();
    // The key of the other device is old enough to be replaced, jitter of one day included.
    w.clock
        .advance(crate::keyring::SPACE_KEY_MAX_AGE_MS + 86_400_000 + 1);
    w.e(1).sync().unwrap();
    assert_eq!(w.relay.with(|s| s.key_epoch), 1);
    // Staying is a choice too: the key is replaced as usual.
    w.e(1).dismiss_relay_migration().unwrap();
    w.e(1).sync().unwrap();
    assert_eq!(w.relay.with(|s| s.key_epoch), 2);
}

#[test]
fn a_migration_needs_a_relay_that_differs_and_is_secure() {
    let (w, relay) = two_devices();
    for url in [
        OLD,
        "http://relay2.example.org",
        "https://a@relay2.example.org",
    ] {
        assert!(matches!(
            w.e(0).start_relay_migration(url, INVITATION),
            Err(CoreError::InvalidInput { .. })
        ));
    }
    assert!(w.e(0).start_relay_migration(NEW, "  ").is_err());
    assert_eq!(relay.count("adopt_space"), 0);
    assert_eq!(url_of(w.e(0)), OLD);
}
