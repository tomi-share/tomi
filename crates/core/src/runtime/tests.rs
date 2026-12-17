//! Engine tests against the in-memory relay double and temporary SQLite files.
//!
//! Nothing here talks to a real relay: the double implements `RelayTransport`.

use std::sync::Arc;

use super::lan_transfer::testing::{faulty_server, Fault};
use super::mock::{MockRelay, TestClock};
use super::transport::*;
use super::*;
use crate::{
    new_space_id, DeviceKeys, Item, ReadPolicy, SourceFormat, SpaceKey, TrustStore,
    UnreadableReason,
};

const T0: i64 = 1_793_836_800_000;

pub(crate) struct Node {
    pub(crate) engine: Arc<Engine>,
    id: String,
    seed: Vec<u8>,
    x: Vec<u8>,
    dir: tempfile::TempDir,
    cert: Vec<u8>,
    public: crate::DevicePublic,
}

impl Node {
    fn keys(&self) -> DeviceKeys {
        DeviceKeys::from_secrets(&self.seed, &self.x).unwrap()
    }
    fn db_path(&self) -> std::path::PathBuf {
        self.dir.path().join("tomi.db")
    }
    fn reopen(&self, relay: &MockRelay, clock: Arc<TestClock>) -> Engine {
        let store =
            Store::open(&self.db_path(), &self.dir.path().join("files"), &[9u8; 32]).unwrap();
        Engine::open(EngineConfig::default(), store, relay.transport(), clock).unwrap()
    }
}

pub(crate) struct World {
    pub(crate) relay: MockRelay,
    clock: Arc<TestClock>,
    space_id: String,
    pub(crate) nodes: Vec<Node>,
}

impl World {
    /// `n` provisioned devices that all know each other; the first `registered` are
    /// registered on the relay now, the others with [`join`](Self::join).
    pub(crate) fn new(n: usize, registered: usize) -> Self {
        let clock = TestClock::new(T0);
        let space_id = new_space_id().unwrap();
        let relay = MockRelay::new(&space_id, clock.clone());
        let space_key = SpaceKey::generate(1).unwrap();
        let all: Vec<DeviceKeys> = (0..n).map(|_| DeviceKeys::generate().unwrap()).collect();
        let founder =
            DeviceKeys::from_secrets(&all[0].ed25519_seed(), &all[0].x25519_secret()).unwrap();
        let mut nodes = Vec::new();
        for (i, k) in all.iter().enumerate() {
            let mut trust = TrustStore::new(&space_id, &k.public(), 1).unwrap();
            for (j, other) in all.iter().enumerate() {
                if i != j {
                    trust.add_verified_peer(&other.public()).unwrap();
                }
            }
            let cert = founder
                .sign_device_cert(&space_id, &k.public(), T0 as u64)
                .unwrap()
                .to_bytes()
                .unwrap();
            let dir = tempfile::tempdir().unwrap();
            let store = Store::open(
                &dir.path().join("tomi.db"),
                &dir.path().join("files"),
                &[9u8; 32],
            )
            .unwrap();
            let transport = relay.transport();
            let engine = Engine::open(
                EngineConfig {
                    platform: "android".into(),
                    ..EngineConfig::default()
                },
                store,
                transport.clone(),
                clock.clone(),
            )
            .unwrap();
            let public = k.public();
            let (seed, x) = (k.ed25519_seed(), k.x25519_secret());
            engine
                .provision(Provision {
                    keys: DeviceKeys::from_secrets(&seed, &x).unwrap(),
                    trust,
                    space_key: SpaceKey::from_bytes(1, &space_key.to_bytes()).unwrap(),
                    device_name: format!("Appareil {i}"),
                })
                .unwrap();
            nodes.push(Node {
                id: k.device_id(),
                engine: Arc::new(engine),
                seed,
                x,
                dir,
                cert,
                public,
            });
        }
        let w = Self {
            relay,
            clock,
            space_id,
            nodes,
        };
        for i in 0..registered {
            w.join(i);
        }
        w
    }

    fn join(&self, i: usize) {
        self.join_with(i, self.nodes[i].cert.clone(), 0);
    }

    fn join_with(&self, i: usize, certificate: Vec<u8>, issuer: usize) {
        let n = &self.nodes[i];
        self.relay.add_device(DeviceRecord {
            device_id: n.id.clone(),
            name: format!("Appareil {i}"),
            platform: "android".into(),
            sign_pk: n.public.ed25519.clone(),
            kx_pk: n.public.x25519.clone(),
            certificate,
            issuer_device_id: self.nodes[issuer].id.clone(),
            joined_seq: 0,
            registered_at_ms: T0,
            last_seen_at_ms: None,
            active: Some(false),
        });
    }

    fn e(&self, i: usize) -> &Engine {
        &self.nodes[i].engine
    }
}

fn text(s: &str) -> OutgoingDraft {
    OutgoingDraft {
        id: None,
        title: Some("Titre".into()),
        text: Some(DraftText {
            plain: s.into(),
            html: None,
            markdown: None,
            source_format: SourceFormat::Plain,
        }),
        url: None,
        attachments: vec![],
        secret: false,
        expires_at_ms: None,
        read_policy: ReadPolicy::UntilExpiry,
    }
}

fn plain_of(v: &ItemView) -> String {
    match &v.content {
        ItemContentView::Readable { text: Some(t), .. } => t.plain.clone(),
        other => panic!("not readable text: {other:?}"),
    }
}

fn send(w: &World, from: usize, d: OutgoingDraft) -> String {
    let id = w.e(from).enqueue(d).unwrap();
    assert_eq!(w.e(from).dispatch(&id).unwrap(), DispatchOutcome::Sent);
    id
}

// ---------------------------------------------------------------------------
// Authentication
// ---------------------------------------------------------------------------

#[test]
fn session_is_opened_with_a_valid_challenge_signature_and_renewed() {
    let w = World::new(2, 2);
    let r = w.e(0).sync().unwrap();
    assert!(!r.offline);
    assert_eq!(w.relay.count("auth_challenge"), 1);
    assert_eq!(w.relay.count("auth_session"), 1);
    // A second sync reuses the session.
    w.e(0).sync().unwrap();
    assert_eq!(w.relay.count("auth_session"), 1);
    // The relay forgets sessions (or one expires): a new challenge/response is done.
    w.relay.expire_sessions();
    w.e(0).sync().unwrap();
    assert_eq!(w.relay.count("auth_session"), 2);
    // Close to expiry (< 5 min left): renewed before it fails.
    w.clock.advance(3_600_000 - 4 * 60_000);
    w.e(0).sync().unwrap();
    assert_eq!(w.relay.count("auth_session"), 3);
}

#[test]
fn expired_session_mid_call_is_renewed_transparently() {
    let w = World::new(2, 2);
    w.e(0).sync().unwrap();
    assert_eq!(w.relay.count("auth_session"), 1);
    // The relay answers session_expired once: the engine opens a new session and retries.
    w.relay
        .fail_next("events", RelayError::api(401, "session_expired"));
    let id = send(&w, 1, text("apres expiration"));
    let r = w.e(0).sync().unwrap();
    assert_eq!(
        w.relay.count("auth_session"),
        3,
        "B opened one, A renewed one"
    );
    assert_eq!(r.new_items, 1);
    assert!(w.e(0).get_item(&id).unwrap().is_some());
}

#[test]
fn unknown_device_is_not_found_after_one_retry_and_asked_again_a_minute_later() {
    let w = World::new(2, 1); // device 1 never registered
    let err = w.e(1).sync().unwrap_err();
    assert!(matches!(err, crate::CoreError::Blocked { .. }));
    assert_eq!(w.e(1).blocked(), Some(Blocked::NotFound));
    assert_eq!(
        w.relay.count("auth_session"),
        2,
        "exactly one retry with a new challenge"
    );
    assert_eq!(w.e(1).space_status(), SpaceStatus::NotFound);
    // Never written on disk.
    assert_eq!(
        w.e(1).store.read(|db| db.meta_get("blocked")).unwrap(),
        None
    );
    // Within the minute: no network.
    assert!(w.e(1).sync().is_err());
    assert_eq!(w.relay.count("auth_session"), 2);
    // Once registered, a minute later, the relay is asked again and the state clears.
    w.join(1);
    w.clock.advance(61_000);
    w.e(1).sync().unwrap();
    assert_eq!(w.e(1).blocked(), None);
    assert_eq!(w.e(1).space_status(), SpaceStatus::Active);
}

#[test]
fn update_required_blocks_the_device() {
    let w = World::new(1, 1);
    w.relay.with(|s| s.min_client_format = 2);
    assert!(w.e(0).sync().is_err());
    assert!(matches!(
        w.e(0).blocked(),
        Some(Blocked::UpdateRequired {
            update_url: Some(_)
        })
    ));
    assert_eq!(w.e(0).space_status(), SpaceStatus::UpdateRequired);
}

#[test]
fn offline_sync_reports_offline_and_changes_nothing() {
    let w = World::new(2, 2);
    w.relay.set_offline(true);
    let r = w.e(0).sync().unwrap();
    assert!(r.offline);
    assert_eq!(r.cursor, 0);
}

// ---------------------------------------------------------------------------
// Send, receive, acknowledge
// ---------------------------------------------------------------------------

#[test]
fn send_then_ack_then_delivery_state() {
    let w = World::new(2, 2);
    w.e(0).sync().unwrap();
    w.e(1).sync().unwrap();

    let id = w.e(0).enqueue(text("bonjour")).unwrap();
    let queued = w.e(0).get_item(&id).unwrap().unwrap();
    assert_eq!(queued.send_status, Some(SendStatus::Queued));
    assert!(queued
        .deliveries
        .iter()
        .all(|d| d.state == DeliveryState::Queued));
    assert_eq!(w.relay.count("post_item"), 0, "nothing is sent by enqueue");

    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::Sent);
    assert_eq!(w.relay.count("post_item"), 1);
    // Idempotent: dispatching again does not post again.
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::Sent);
    assert_eq!(w.relay.count("post_item"), 1);
    assert_eq!(
        w.e(0)
            .dispatch("00000000-0000-4000-8000-000000000000")
            .unwrap(),
        DispatchOutcome::NotFound
    );

    // B receives, decrypts and acknowledges within the same sync (outbox drained).
    let r = w.e(1).sync().unwrap();
    assert_eq!(r.new_items, 1);
    let got = w.e(1).get_item(&id).unwrap().unwrap();
    assert_eq!(plain_of(&got), "bonjour");
    assert_eq!(got.origin, ItemOrigin::Received);
    assert_eq!(got.source_device_id, w.nodes[0].id);
    assert_eq!(w.relay.count("ack_item"), 1);
    assert!(w.e(1).store.read(|db| db.pending_ops()).unwrap().is_empty());

    // A learns the delivery from the log.
    w.e(0).sync().unwrap();
    let sent = w.e(0).get_item(&id).unwrap().unwrap();
    assert_eq!(sent.send_status, Some(SendStatus::Sent));
    let d = sent
        .deliveries
        .iter()
        .find(|d| d.device_id == w.nodes[1].id)
        .unwrap();
    assert_eq!(d.state, DeliveryState::Delivered);
    // Its own item comes back through the log without a second copy.
    assert_eq!(w.e(0).list_items().unwrap().len(), 1);
}

#[test]
fn text_with_all_representations_and_secret_flag_round_trips() {
    let w = World::new(2, 2);
    let mut d = text("clair");
    d.text.as_mut().unwrap().html = Some("<b>clair</b>".into());
    d.text.as_mut().unwrap().markdown = Some("**clair**".into());
    d.text.as_mut().unwrap().source_format = SourceFormat::Markdown;
    d.secret = true;
    d.url = Some("https://example.org/x".into());
    let id = send(&w, 0, d);
    w.e(1).sync().unwrap();
    let v = w.e(1).get_item(&id).unwrap().unwrap();
    let ItemContentView::Readable {
        title,
        text,
        url,
        secret,
        ..
    } = v.content
    else {
        panic!()
    };
    assert_eq!(title.as_deref(), Some("Titre"));
    assert_eq!(url.as_deref(), Some("https://example.org/x"));
    assert!(secret);
    let t = text.unwrap();
    assert_eq!(t.html.as_deref(), Some("<b>clair</b>"));
    assert_eq!(t.source_format, SourceFormat::Markdown);
}

#[test]
fn local_database_never_holds_item_text_in_clear() {
    let w = World::new(2, 2);
    send(&w, 0, text("zorglub-secret-marker"));
    w.e(1).sync().unwrap();
    for i in 0..2 {
        let dir = w.nodes[i].dir.path();
        for f in ["tomi.db", "tomi.db-wal"] {
            let bytes = std::fs::read(dir.join(f)).unwrap_or_default();
            assert!(
                !bytes.windows(14).any(|x| x == b"zorglub-secret"),
                "plaintext found in {f} of node {i}"
            );
        }
    }
}

#[test]
fn attachment_is_encrypted_uploaded_downloaded_and_released() {
    let w = World::new(2, 2);
    let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let src = w.nodes[0].dir.path().join("photo.bin");
    std::fs::write(&src, &data).unwrap();
    let mut d = text("avec fichier");
    d.attachments.push(DraftAttachment {
        path: src.to_string_lossy().into_owned(),
        name: "photo.bin".into(),
        mime: "application/octet-stream".into(),
        thumbnail: None,
    });
    let id = w.e(0).enqueue(d).unwrap();
    // The caller may delete its file once enqueue returned.
    std::fs::remove_file(&src).unwrap();
    // The sender can already open its own file.
    let own = w.e(0).attachment_path(&id, 0).unwrap().unwrap();
    assert_eq!(std::fs::read(own).unwrap(), data);
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::Sent);
    assert!(w.relay.count("put_blob_part") >= 1);
    // The relay only holds ciphertext.
    let stored = w.relay.with(|s| s.events.len());
    assert!(stored >= 1);

    w.e(1).sync().unwrap();
    // Not downloaded yet, and the ack does not release the blob.
    let v = w.e(1).get_item(&id).unwrap().unwrap();
    let ItemContentView::Readable { attachments, .. } = &v.content else {
        panic!()
    };
    assert_eq!(attachments[0].local_path, None);
    assert_eq!(attachments[0].size, data.len() as u64);
    let p = w.e(1).attachment_path(&id, 0).unwrap().unwrap();
    assert_eq!(std::fs::read(p).unwrap(), data);
    // A "release" ack is now queued and goes out at the next sync.
    let before = w.relay.count("ack_item");
    w.e(1).sync().unwrap();
    assert_eq!(w.relay.count("ack_item"), before + 1);
}

#[test]
fn blob_upload_resumes_from_the_relay_offset() {
    let w = World::new(2, 2);
    let data = vec![7u8; 2_500_000]; // 3 parts of at most 1 MiB
    let src = w.nodes[0].dir.path().join("big.bin");
    std::fs::write(&src, &data).unwrap();
    let mut d = text("gros");
    d.attachments.push(DraftAttachment {
        path: src.to_string_lossy().into_owned(),
        name: "big.bin".into(),
        mime: "application/octet-stream".into(),
        thumbnail: None,
    });
    let id = w.e(0).enqueue(d).unwrap();
    // The connection is cut after the first part: it stays on the relay.
    w.relay
        .fail_next_after("put_blob_part", 1, RelayError::Network("cut".into()));
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::RetryLater);
    assert_eq!(
        w.e(0).get_item(&id).unwrap().unwrap().send_status,
        Some(SendStatus::Queued)
    );
    assert_eq!(w.relay.count("put_blob_part"), 2);
    w.relay.with(|s| s.calls.clear());
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::Sent);
    assert_eq!(
        w.relay.count("put_blob_part"),
        2,
        "resumed: parts 2 and 3 only"
    );
    w.e(1).sync().unwrap();
    let p = w.e(1).attachment_path(&id, 0).unwrap().unwrap();
    assert_eq!(std::fs::read(p).unwrap(), data);
}

/// A queued item with one staged attachment: its blob row and its `files/{item}_{idx}.enc` file.
fn queued_with_staged_file(
    w: &World,
    expires_at_ms: Option<i64>,
) -> (String, Vec<super::store::BlobUpload>) {
    let src = w.nodes[0].dir.path().join("joint.bin");
    std::fs::write(&src, vec![3u8; 2_000]).unwrap();
    let mut d = text("en attente");
    d.expires_at_ms = expires_at_ms;
    d.attachments.push(DraftAttachment {
        path: src.to_string_lossy().into_owned(),
        name: "joint.bin".into(),
        mime: "application/octet-stream".into(),
        thumbnail: None,
    });
    let id = w.e(0).enqueue(d).unwrap();
    let staged: Vec<super::store::BlobUpload> = w
        .e(0)
        .store
        .read(|db| {
            let mut all = Vec::new();
            for op in db.ops_for_item(&id)? {
                all.extend(db.blob_uploads("op", &op.op_id.to_string())?);
            }
            Ok(all)
        })
        .unwrap();
    assert_eq!(staged.len(), 1, "one staged blob");
    assert!(
        w.e(0).store.file_path(&staged[0].path).exists(),
        "its encrypted copy is on disk"
    );
    (id, staged)
}

fn staged_rows(w: &World) -> usize {
    w.e(0)
        .store
        .read(|db| {
            let mut n = 0;
            for op in db.pending_ops()? {
                n += db.blob_uploads("op", &op.op_id.to_string())?.len();
            }
            Ok(n)
        })
        .unwrap()
}

#[test]
fn expiry_maintenance_removes_the_staged_blobs_of_a_queued_item() {
    let w = World::new(2, 2);
    let (id, staged) = queued_with_staged_file(&w, Some(T0 + 60_000));
    w.clock.advance(61_000);
    w.e(0).maintenance().unwrap();
    assert!(w.e(0).get_item(&id).unwrap().is_none(), "erased on time");
    assert!(w.e(0).store.read(|db| db.pending_ops()).unwrap().is_empty());
    assert_eq!(staged_rows(&w), 0);
    assert!(
        !w.e(0).store.file_path(&staged[0].path).exists(),
        "the staged file is deleted with the rows"
    );
}

#[test]
fn erasing_everywhere_removes_the_staged_blobs_of_a_queued_item() {
    let w = World::new(2, 2);
    let (id, staged) = queued_with_staged_file(&w, None);
    let now = T0 + 5;
    let paths = w
        .e(0)
        .with_crypto(|c, db, _a| Engine::erase_item_everywhere(c, db, &id, now))
        .unwrap();
    assert!(
        paths.contains(&staged[0].path),
        "the staged file is handed back to be removed after the commit"
    );
    assert!(w.e(0).store.read(|db| db.pending_ops()).unwrap().is_empty());
    assert_eq!(staged_rows(&w), 0);
    for p in paths {
        let _ = std::fs::remove_file(w.e(0).store.file_path(&p));
    }
    assert!(!w.e(0).store.file_path(&staged[0].path).exists());
}

#[test]
fn offline_send_is_kept_and_cancel_is_atomic() {
    let w = World::new(2, 2);
    w.e(0).sync().unwrap();
    w.relay.set_offline(true);
    let id = w.e(0).enqueue(text("hors ligne")).unwrap();
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::RetryLater);
    assert_eq!(w.e(0).list_items().unwrap().len(), 1);
    assert_eq!(w.e(0).store.read(|db| db.pending_ops()).unwrap().len(), 1);

    // Back online: the sync drains the outbox.
    w.relay.set_offline(false);
    let r = w.e(0).sync().unwrap();
    assert_eq!(r.outbox_pending, 0);
    assert_eq!(
        w.e(0).get_item(&id).unwrap().unwrap().send_status,
        Some(SendStatus::Sent)
    );
    // Too late to cancel.
    assert!(!w.e(0).cancel_if_queued(&id).unwrap());
    assert!(w.e(0).get_item(&id).unwrap().is_some());

    // Still queued: cancel erases it and nothing is ever sent.
    w.relay.set_offline(true);
    let id2 = w.e(0).enqueue(text("annule")).unwrap();
    assert!(w.e(0).cancel_if_queued(&id2).unwrap());
    assert!(w.e(0).get_item(&id2).unwrap().is_none());
    w.relay.set_offline(false);
    w.e(0).sync().unwrap();
    let posted = w
        .relay
        .events()
        .iter()
        .filter(|e| matches!(e.data, EventData::Item { .. }))
        .count();
    assert_eq!(posted, 1, "the cancelled item never reached the relay");
    assert_eq!(w.e(0).dispatch(&id2).unwrap(), DispatchOutcome::NotFound);
}

#[test]
fn enqueue_is_idempotent_for_a_given_id() {
    let w = World::new(1, 1);
    let mut d = text("une fois");
    d.id = Some(crate::new_item_id().unwrap());
    let a = w.e(0).enqueue(d.clone()).unwrap();
    let b = w.e(0).enqueue(d).unwrap();
    assert_eq!(a, b);
    assert_eq!(w.e(0).list_items().unwrap().len(), 1);
    assert_eq!(w.e(0).store.read(|db| db.pending_ops()).unwrap().len(), 1);
}

#[test]
fn item_that_expired_before_sending_is_not_posted() {
    let w = World::new(2, 2);
    w.e(0).sync().unwrap();
    let mut d = text("trop tard");
    d.expires_at_ms = Some(T0 + 1000);
    let id = w.e(0).enqueue(d).unwrap();
    w.clock.advance(5000);
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::Failed);
    assert_eq!(w.relay.count("post_item"), 0);
}

#[test]
fn relay_refusals_are_classified() {
    let w = World::new(2, 2);
    w.e(0).sync().unwrap();
    let id = w.e(0).enqueue(text("x")).unwrap();
    // relay_full: kept, retried later (not before 5 minutes).
    w.relay
        .fail_next("post_item", RelayError::api(507, "relay_full"));
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::RetryLater);
    let op = w.e(0).store.read(|db| db.pending_ops()).unwrap().remove(0);
    assert!(op.next_attempt_at_ms >= T0 + 300_000);
    // Not due yet: a sync leaves it, then it goes after the delay.
    w.e(0).sync().unwrap();
    assert_eq!(w.relay.count("post_item"), 1);
    w.clock.advance(300_001);
    w.e(0).sync().unwrap();
    assert_eq!(
        w.e(0).get_item(&id).unwrap().unwrap().send_status,
        Some(SendStatus::Sent)
    );
    // A permanent refusal marks the item failed and removes the operation.
    let id2 = w.e(0).enqueue(text("y")).unwrap();
    w.relay
        .fail_next("post_item", RelayError::api(413, "payload_too_large"));
    assert_eq!(w.e(0).dispatch(&id2).unwrap(), DispatchOutcome::Failed);
    assert!(w.e(0).store.read(|db| db.pending_ops()).unwrap().is_empty());
    // 429 honours Retry-After.
    let id3 = w.e(0).enqueue(text("z")).unwrap();
    w.relay.fail_next(
        "post_item",
        RelayError::problem(ApiProblem {
            status: 429,
            code: "rate_limited".into(),
            retry_after_secs: Some(42),
            ..ApiProblem::default()
        }),
    );
    assert_eq!(w.e(0).dispatch(&id3).unwrap(), DispatchOutcome::RetryLater);
    let op = w.e(0).store.read(|db| db.pending_ops()).unwrap().remove(0);
    assert_eq!(op.next_attempt_at_ms, w.clock_now() + 42_000);
}

#[test]
fn a_held_item_leaves_with_its_dispatch_or_after_its_delay() {
    let w = World::new(2, 2);
    w.e(0).sync().unwrap();
    // Inside the undo window a sync leaves it on the device, and the undo still finds it.
    let id = w.e(0).enqueue_held(text("held"), 3_000).unwrap();
    w.e(0).sync().unwrap();
    assert_eq!(w.relay.count("post_item"), 0);
    assert!(w.e(0).cancel_if_queued(&id).unwrap());
    // The dispatch of the app does not wait for the delay.
    let id = w.e(0).enqueue_held(text("dispatched"), 3_000).unwrap();
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::Sent);
    assert_eq!(w.relay.count("post_item"), 1);
    // Without it (the app died), the first sync after the delay sends the item.
    let id = w.e(0).enqueue_held(text("left alone"), 3_000).unwrap();
    w.clock.advance(3_001);
    w.e(0).sync().unwrap();
    assert_eq!(
        w.e(0).get_item(&id).unwrap().unwrap().send_status,
        Some(SendStatus::Sent)
    );
    // A wrong value cannot keep an item on the device for long.
    w.e(0).enqueue_held(text("bounded"), u32::MAX).unwrap();
    let op = w.e(0).store.read(|db| db.pending_ops()).unwrap().remove(0);
    assert_eq!(
        op.next_attempt_at_ms,
        w.clock_now() + i64::from(crate::runtime::actions::MAX_SEND_HOLD_MS)
    );
}

#[test]
fn a_relay_that_hosts_no_space_right_now_does_not_fail_what_waits() {
    let w = World::new(2, 2);
    w.e(0).sync().unwrap();
    // A relay started on an unmounted volume answers `409 space_not_initialized` everywhere:
    // that says nothing about the item, which must wait instead of being marked failed.
    let id = w.e(0).enqueue(text("x")).unwrap();
    w.relay
        .fail_next("post_item", problem(409, "space_not_initialized"));
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::RetryLater);
    assert_eq!(w.e(0).store.read(|db| db.pending_ops()).unwrap().len(), 1);
    assert_ne!(
        w.e(0).get_item(&id).unwrap().unwrap().send_status,
        Some(SendStatus::Failed)
    );
    // The relay is back: the item goes.
    w.clock.advance(120_000);
    w.e(0).sync().unwrap();
    assert_eq!(
        w.e(0).get_item(&id).unwrap().unwrap().send_status,
        Some(SendStatus::Sent)
    );
}

impl World {
    fn clock_now(&self) -> i64 {
        use crate::runtime::Clock;
        self.clock.now_ms()
    }
}

// ---------------------------------------------------------------------------
// Tombstones
// ---------------------------------------------------------------------------

#[test]
fn tombstone_deletes_everywhere_and_is_not_resurrected() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("ephemere"));
    w.e(1).sync().unwrap();
    assert!(w.e(1).get_item(&id).unwrap().is_some());

    w.e(0).delete_everywhere(&id).unwrap();
    assert!(
        w.e(0).get_item(&id).unwrap().is_none(),
        "local effect is immediate"
    );
    w.e(0).sync().unwrap();
    assert_eq!(w.relay.count("post_tombstone"), 1);

    w.e(1).sync().unwrap();
    assert!(w.e(1).get_item(&id).unwrap().is_none());
    assert!(w.e(1).store.read(|db| db.is_tombstoned(&id)).unwrap());
    // Replaying the whole log (cursor reset) does not bring the item back.
    w.e(1).store.tx(|db| db.set_cursor(0)).unwrap();
    w.e(1).sync().unwrap();
    assert!(w.e(1).get_item(&id).unwrap().is_none());
}

#[test]
fn tombstone_of_an_unknown_signer_is_ignored() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("reste"));
    w.e(1).sync().unwrap();
    let stranger = DeviceKeys::generate().unwrap();
    let forged = stranger
        .sign_tombstone(
            &w.space_id,
            &id,
            T0 as u64,
            crate::DeletionScope::Everywhere,
        )
        .unwrap();
    w.relay.with(|s| {
        s.push(
            EventData::Tombstone {
                item_id: id.clone(),
                device_id: "ffffffffffffffffffffffffffffffff".into(),
                deleted_at_ms: T0,
                tombstone: forged.to_bytes().unwrap(),
            },
            None,
        )
    });
    w.e(1).sync().unwrap();
    assert!(
        w.e(1).get_item(&id).unwrap().is_some(),
        "forged tombstone must not delete"
    );
    let diag = w.e(1).store.read(|db| db.diagnostics()).unwrap();
    assert!(diag
        .iter()
        .any(|(_, k, d)| k == "tombstone_refused" && d == "untrusted_signer"));
}

#[test]
fn a_tombstone_whose_transaction_fails_keeps_the_files_and_the_retry_removes_them() {
    let w = World::new(2, 2);
    let src = w.nodes[0].dir.path().join("joint.bin");
    std::fs::write(&src, vec![5u8; 3_000]).unwrap();
    let mut d = text("avec fichier");
    d.attachments.push(DraftAttachment {
        path: src.to_string_lossy().into_owned(),
        name: "joint.bin".into(),
        mime: "application/octet-stream".into(),
        thumbnail: None,
    });
    let id = w.e(0).enqueue(d).unwrap();
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::Sent);
    w.e(1).sync().unwrap();
    // Downloaded: the encrypted copy and the decrypted cache are on disk on device 1.
    w.e(1).attachment_path(&id, 0).unwrap().unwrap();
    let on_disk = || -> Vec<std::path::PathBuf> {
        w.e(1)
            .store
            .read(|db| {
                let mut all = Vec::new();
                for f in db.files(&id)? {
                    all.push(super::store::cache_file_name(&id, f.idx));
                    all.extend(f.path);
                }
                Ok(all)
            })
            .unwrap()
            .iter()
            .map(|p| w.e(1).store.file_path(p))
            .filter(|p| p.exists())
            .collect()
    };
    let before = on_disk();
    assert!(!before.is_empty(), "files are on disk before the tombstone");

    w.e(0).delete_everywhere(&id).unwrap();
    w.e(0).sync().unwrap();
    // The cursor update fails: the whole transaction (rows included) is rolled back.
    w.e(1).store.exec_for_test(
        "CREATE TRIGGER no_cursor BEFORE UPDATE ON sync_state BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    );
    assert!(w.e(1).sync().is_err());
    assert!(w.e(1).get_item(&id).unwrap().is_some(), "rows are kept");
    assert_eq!(on_disk(), before, "and so are the files");

    w.e(1).store.exec_for_test("DROP TRIGGER no_cursor;");
    w.e(1).sync().unwrap();
    assert!(w.e(1).get_item(&id).unwrap().is_none());
    for p in before {
        assert!(!p.exists(), "removed after the commit: {p:?}");
    }
}

#[test]
fn after_first_read_consumes_the_item_for_everyone() {
    let w = World::new(2, 2);
    let mut d = text("code a usage unique");
    d.read_policy = ReadPolicy::AfterFirstRead;
    d.secret = true;
    let id = send(&w, 0, d);
    w.e(1).sync().unwrap();
    assert!(w.e(1).get_item(&id).unwrap().is_some());
    w.e(1).consume(&id).unwrap();
    assert!(w.e(1).get_item(&id).unwrap().is_none());
    w.e(1).sync().unwrap();
    w.e(0).sync().unwrap();
    assert!(
        w.e(0).get_item(&id).unwrap().is_none(),
        "sender erases its copy too"
    );
}

// ---------------------------------------------------------------------------
// Pin (spec/pin-contract.md)
// ---------------------------------------------------------------------------

#[test]
fn pin_state_event_reaches_the_other_device() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("important"));
    w.e(1).sync().unwrap();

    w.e(0).pin(&id).unwrap();
    let mine = w.e(0).get_item(&id).unwrap().unwrap();
    assert!(mine.pinned, "immediate local effect");
    assert!(mine.pinned_at_ms.is_some());
    assert_eq!(
        w.relay.count("post_item_state"),
        0,
        "the decision leaves through the outbox"
    );
    w.e(0).sync().unwrap();
    assert_eq!(w.relay.count("post_item_state"), 1);

    w.e(1).sync().unwrap();
    let theirs = w.e(1).get_item(&id).unwrap().unwrap();
    assert!(theirs.pinned);
    assert_eq!(theirs.pinned_at_ms, mine.pinned_at_ms);
    // No download, no release, no read triggered by the pin.
    assert_eq!(w.relay.count("get_blob_range"), 0);

    // Idempotent: pinning again sends nothing.
    w.e(0).pin(&id).unwrap();
    w.e(0).sync().unwrap();
    assert_eq!(w.relay.count("post_item_state"), 1);

    // Unpin converges too.
    w.clock.advance(1000);
    w.e(1).unpin(&id).unwrap();
    w.e(1).sync().unwrap();
    w.e(0).sync().unwrap();
    assert!(!w.e(0).get_item(&id).unwrap().unwrap().pinned);
    // Unknown id: no effect, no error.
    w.e(0).pin("00000000-0000-4000-8000-000000000000").unwrap();
}

#[test]
fn offline_pin_is_applied_locally_and_sent_later() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("a epingler"));
    w.e(1).sync().unwrap();
    w.relay.set_offline(true);
    w.e(1).pin(&id).unwrap();
    assert!(w.e(1).get_item(&id).unwrap().unwrap().pinned);
    assert!(w.e(1).sync().unwrap().offline);
    w.relay.set_offline(false);
    w.e(1).sync().unwrap();
    w.e(0).sync().unwrap();
    assert!(w.e(0).get_item(&id).unwrap().unwrap().pinned);
}

#[test]
fn pin_event_id_conflict_is_reissued_once() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("conflit"));
    w.e(1).sync().unwrap();
    w.e(1).pin(&id).unwrap();
    w.relay
        .fail_next("post_item_state", RelayError::api(409, "event_id_conflict"));
    w.e(1).sync().unwrap();
    // Same declaration under a new event id: it eventually reaches the relay.
    assert!(w.relay.count("post_item_state") >= 2);
    w.e(0).sync().unwrap();
    assert!(w.e(0).get_item(&id).unwrap().unwrap().pinned);
    assert!(w.e(1).store.read(|db| db.pending_ops()).unwrap().is_empty());
}

#[test]
fn pin_of_an_unreadable_epoch_is_kept_and_applied_when_readable() {
    // An item_state announcing a key we do not have is kept raw in pending_states.
    let w = World::new(2, 2);
    let id = send(&w, 0, text("x"));
    w.e(1).sync().unwrap();
    let key9 = SpaceKey::generate(9).unwrap();
    let st = w.nodes[0]
        .keys()
        .sign_pin(&w.space_id, &id, T0 as u64 + 5, true)
        .unwrap();
    let eid = crate::new_item_id().unwrap();
    let env = crate::seal_item_state(&st, &eid, &key9).unwrap();
    w.relay.with(|s| {
        s.push(
            EventData::ItemState {
                event_id: eid.clone(),
                device_id: w.nodes[0].id.clone(),
                key_epoch: 9,
                envelope: env,
            },
            None,
        )
    });
    w.e(1).sync().unwrap();
    assert!(!w.e(1).get_item(&id).unwrap().unwrap().pinned);
    assert_eq!(
        w.e(1).store.read(|db| db.pending_states()).unwrap().len(),
        1
    );
}

// ---------------------------------------------------------------------------
// Archive (spec/archive-contract.md)
// ---------------------------------------------------------------------------

const UNKNOWN_ITEM: &str = "00000000-0000-4000-8000-000000000000";

/// A sealed archive decision of node `from` for `item_id`, as the relay would list it.
fn archive_event(w: &World, from: usize, item_id: &str, at_ms: u64, archived: bool) -> EventData {
    let st = w.nodes[from]
        .keys()
        .sign_archive(&w.space_id, item_id, at_ms, archived)
        .unwrap();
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

fn archived_of(w: &World, i: usize, id: &str) -> bool {
    w.e(i).get_item(id).unwrap().unwrap().archived
}

fn archive_state_of(w: &World, i: usize, id: &str) -> Option<crate::ArchiveState> {
    w.e(i).store.read(|db| db.archive_book()).unwrap().state(id)
}

#[test]
fn archive_state_event_reaches_the_other_device() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("a ranger"));
    w.e(1).sync().unwrap();
    // The device is told of every change.
    let changes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let c = changes.clone();
    w.e(0).subscribe(Arc::new(move || {
        c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }));

    w.e(0).archive(&id).unwrap();
    let mine = w.e(0).get_item(&id).unwrap().unwrap();
    assert!(mine.archived, "immediate local effect");
    assert!(mine.archived_at_ms.is_some());
    assert!(!mine.pinned);
    assert!(changes.load(std::sync::atomic::Ordering::SeqCst) > 0);
    assert_eq!(w.relay.count("post_item_state"), 0, "through the outbox");
    w.e(0).sync().unwrap();
    assert_eq!(w.relay.count("post_item_state"), 1);

    let blobs = w.relay.count("get_blob_range");
    w.e(1).sync().unwrap();
    let theirs = w.e(1).get_item(&id).unwrap().unwrap();
    assert!(theirs.archived);
    assert_eq!(theirs.archived_at_ms, mine.archived_at_ms);
    // Still in the feed list (the filter is the UI's), and not read.
    assert!(w.e(1).list_items().unwrap().iter().any(|v| v.id == id));
    assert!(!theirs.read);
    assert_eq!(w.relay.count("get_blob_range"), blobs);

    // Idempotent: archiving again sends nothing.
    w.e(0).archive(&id).unwrap();
    w.e(0).sync().unwrap();
    assert_eq!(w.relay.count("post_item_state"), 1);

    // Unarchive converges too.
    w.clock.advance(1000);
    w.e(1).unarchive(&id).unwrap();
    assert!(!archived_of(&w, 1, &id));
    assert_eq!(w.e(1).get_item(&id).unwrap().unwrap().archived_at_ms, None);
    w.e(1).sync().unwrap();
    w.e(0).sync().unwrap();
    assert!(!archived_of(&w, 0, &id));
    // Unarchiving again, or an unknown id: no effect, no error.
    w.e(0).unarchive(&id).unwrap();
    w.e(0).archive(UNKNOWN_ITEM).unwrap();
    w.e(0).unarchive(UNKNOWN_ITEM).unwrap();
    assert_eq!(archive_state_of(&w, 0, UNKNOWN_ITEM), None);
}

#[test]
fn archiving_never_reads_consumes_or_releases() {
    let w = World::new(2, 2);
    let mut d = text("code a usage unique");
    d.read_policy = ReadPolicy::AfterFirstRead;
    d.secret = true;
    let id = send(&w, 0, d);
    w.e(1).sync().unwrap();
    let (acks, blobs, tombs) = (
        w.relay.count("ack_item"),
        w.relay.count("get_blob_range"),
        w.relay.count("post_tombstone"),
    );
    w.e(1).archive(&id).unwrap();
    w.e(1).sync().unwrap();
    w.e(0).sync().unwrap();
    // The secret survives on both devices, unread, still a secret.
    for i in [0, 1] {
        let v = w.e(i).get_item(&id).unwrap().expect("still there");
        if i == 1 {
            assert!(!v.read, "archiving never marks read");
        }
        assert_eq!(v.read_policy, ReadPolicy::AfterFirstRead);
        assert!(matches!(
            v.content,
            ItemContentView::Readable { secret: true, .. }
        ));
    }
    assert!(archived_of(&w, 0, &id) && archived_of(&w, 1, &id));
    assert_eq!(w.relay.count("ack_item"), acks);
    assert_eq!(w.relay.count("get_blob_range"), blobs);
    assert_eq!(w.relay.count("post_tombstone"), tombs);
    // The archive never queues anything but its own state event.
    assert!(w.e(1).store.read(|db| db.pending_ops()).unwrap().is_empty());
    // Opening it afterwards still consumes it, archived or not.
    w.e(1).consume(&id).unwrap();
    assert!(w.e(1).get_item(&id).unwrap().is_none());
}

#[test]
fn archiving_leaves_explicit_expiration_unchanged() {
    let w = World::new(2, 2);
    let mut d = text("expire quand meme");
    d.expires_at_ms = Some(T0 + 60_000);
    let id = send(&w, 0, d);
    w.e(1).sync().unwrap();
    w.e(1).archive(&id).unwrap();
    w.clock.advance(61_000);
    assert!(w.e(1).list_items().unwrap().is_empty());
    w.e(1).sync().unwrap();
    assert!(w.e(1).get_item(&id).unwrap().is_none(), "erased on time");
    assert_eq!(
        archive_state_of(&w, 1, &id),
        None,
        "its archive state is forgotten with it"
    );
}

#[test]
fn offline_archive_is_applied_locally_and_sent_later() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("hors ligne"));
    w.e(1).sync().unwrap();
    w.relay.set_offline(true);
    w.e(1).archive(&id).unwrap();
    assert!(archived_of(&w, 1, &id));
    assert!(w.e(1).sync().unwrap().offline);
    w.relay.set_offline(false);
    w.e(1).sync().unwrap();
    w.e(0).sync().unwrap();
    assert!(archived_of(&w, 0, &id));
}

#[test]
fn archive_survives_a_restart() {
    let w = World::new(1, 1);
    let id = send(&w, 0, text("persiste"));
    w.e(0).archive(&id).unwrap();
    let at = w.e(0).get_item(&id).unwrap().unwrap().archived_at_ms;
    let again = w.nodes[0].reopen(&w.relay, w.clock.clone());
    let v = again.get_item(&id).unwrap().unwrap();
    assert!(v.archived);
    assert_eq!(v.archived_at_ms, at);
}

#[test]
fn archive_event_id_conflict_is_reissued_once() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("conflit"));
    w.e(1).sync().unwrap();
    w.e(1).archive(&id).unwrap();
    w.relay
        .fail_next("post_item_state", RelayError::api(409, "event_id_conflict"));
    w.e(1).sync().unwrap();
    assert!(w.relay.count("post_item_state") >= 2);
    w.e(0).sync().unwrap();
    assert!(archived_of(&w, 0, &id));
    assert!(w.e(1).store.read(|db| db.pending_ops()).unwrap().is_empty());
}

#[test]
fn archive_of_an_unreadable_epoch_is_kept_and_applied_when_readable() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("x"));
    w.e(1).sync().unwrap();
    let key9 = SpaceKey::generate(9).unwrap();
    let st = w.nodes[0]
        .keys()
        .sign_archive(&w.space_id, &id, T0 as u64 + 5, true)
        .unwrap();
    let eid = crate::new_item_id().unwrap();
    let env = crate::seal_item_state(&st, &eid, &key9).unwrap();
    w.relay.with(|s| {
        s.push(
            EventData::ItemState {
                event_id: eid.clone(),
                device_id: w.nodes[0].id.clone(),
                key_epoch: 9,
                envelope: env,
            },
            None,
        )
    });
    w.e(1).sync().unwrap();
    assert!(!archived_of(&w, 1, &id));
    assert_eq!(
        w.e(1).store.read(|db| db.pending_states()).unwrap().len(),
        1
    );
}

#[test]
fn replayed_and_older_archive_events_change_nothing() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("lww"));
    w.e(1).sync().unwrap();
    let t = T0 as u64;
    // Newest first: archived at t+100, then older decisions arrive late.
    let newest = archive_event(&w, 0, &id, t + 100, true);
    let older_unarchive = archive_event(&w, 0, &id, t + 50, false);
    w.relay.with(|s| {
        s.push(newest.clone(), None);
        s.push(older_unarchive, None);
        // Replay of the very same event (same event id, new seq).
        s.push(newest, None);
    });
    w.e(1).sync().unwrap();
    let v = w.e(1).get_item(&id).unwrap().unwrap();
    assert!(v.archived, "the older unarchive loses");
    assert_eq!(v.archived_at_ms, Some(t as i64 + 100));
    // A tie goes to "archived"; a later decision wins.
    w.relay.with(|s| {
        s.push(archive_event(&w, 0, &id, t + 100, false), None);
    });
    w.e(1).sync().unwrap();
    assert!(archived_of(&w, 1, &id), "tie: archived wins");
    w.relay.with(|s| {
        s.push(archive_event(&w, 0, &id, t + 101, false), None);
    });
    w.e(1).sync().unwrap();
    assert!(!archived_of(&w, 1, &id));
    // A user decision made after the newest state supersedes it even if the clock is behind.
    w.e(1).archive(&id).unwrap();
    let again = w.e(1).get_item(&id).unwrap().unwrap();
    assert_eq!(again.archived_at_ms, Some(t as i64 + 102));
}

#[test]
fn a_state_of_an_unknown_kind_is_kept_raw_without_error_or_effect() {
    // What a device without archive support sees: the same envelope shape and a kind it does
    // not know. It changes nothing and logs nothing, but the raw envelope is kept in
    // `pending_states` so that a later version can replay it (spec §8.8.2 step 6).
    let w = World::new(2, 2);
    let id = send(&w, 0, text("x"));
    w.e(1).sync().unwrap();
    let key = w
        .e(1)
        .read_crypto(|c, _| Ok(c.ring.current()?.clone()))
        .unwrap();
    let eid = crate::new_item_id().unwrap();
    let env = crate::pin::seal_item_state_raw(
        b"tomi/v1/sig/future\0whatever",
        &uuid_bytes(&eid),
        &key,
        &[7; 24],
    )
    .unwrap();
    w.relay.with(|s| {
        s.push(
            EventData::ItemState {
                event_id: eid.clone(),
                device_id: w.nodes[0].id.clone(),
                key_epoch: key.epoch(),
                envelope: env.clone(),
            },
            None,
        )
    });
    w.e(1).sync().unwrap();
    assert!(!archived_of(&w, 1, &id));
    assert!(!w.e(1).get_item(&id).unwrap().unwrap().pinned);
    let kept = w.e(1).store.read(|db| db.pending_states()).unwrap();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].0, eid);
    assert_eq!(kept[0].3, env, "the raw envelope, untouched");
    assert!(w.e(1).store.read(|db| db.diagnostics()).unwrap().is_empty());

    // Another sync and the retry after an update with the same version: still kept, once.
    w.e(1).retry_update_required().unwrap();
    w.e(1).sync().unwrap();
    assert_eq!(
        w.e(1).store.read(|db| db.pending_states()).unwrap().len(),
        1
    );
    assert!(w.e(1).store.read(|db| db.diagnostics()).unwrap().is_empty());
}

#[test]
fn kept_item_states_are_replayed_by_the_retry_after_an_update() {
    // A device that kept an archive decision raw (as a version without archive would) applies
    // it once it can read it; a decision of a type still unknown stays kept.
    let w = World::new(2, 2);
    let id = send(&w, 0, text("rattrape"));
    w.e(1).sync().unwrap();
    let t = T0 as u64;
    let EventData::ItemState {
        event_id, envelope, ..
    } = archive_event(&w, 0, &id, t + 10, true)
    else {
        unreachable!()
    };
    let key = w
        .e(1)
        .read_crypto(|c, _| Ok(c.ring.current()?.clone()))
        .unwrap();
    let future_id = crate::new_item_id().unwrap();
    let future = crate::pin::seal_item_state_raw(
        b"tomi/v1/sig/future\0whatever",
        &uuid_bytes(&future_id),
        &key,
        &[7; 24],
    )
    .unwrap();
    w.e(1)
        .store
        .tx(|db| {
            db.put_pending_state(&event_id, 5, key.epoch(), &envelope)?;
            db.put_pending_state(&future_id, 6, key.epoch(), &future)
        })
        .unwrap();
    assert!(!archived_of(&w, 1, &id));

    w.e(1).retry_update_required().unwrap();
    assert!(archived_of(&w, 1, &id), "the kept archive is applied");
    let left = w.e(1).store.read(|db| db.pending_states()).unwrap();
    assert_eq!(left.len(), 1, "only the still-unknown type remains");
    assert_eq!(left[0].0, future_id);
    // The retry is idempotent.
    w.e(1).retry_update_required().unwrap();
    assert!(archived_of(&w, 1, &id));
    assert_eq!(
        w.e(1).store.read(|db| db.pending_states()).unwrap().len(),
        1
    );
}

#[test]
fn a_sync_replays_kept_states_only_when_the_decoder_changed() {
    use super::engine::REPLAYED_VERSION_KEY;
    let w = World::new(2, 2);
    let id = send(&w, 0, text("rattrape"));
    w.e(1).sync().unwrap();
    assert_eq!(
        w.e(1)
            .store
            .read(|db| db.meta_get_string(REPLAYED_VERSION_KEY))
            .unwrap(),
        Some(Engine::decoder_version()),
        "the first sync records the version"
    );
    assert!(!w
        .e(1)
        .store
        .read(|db| db.has_update_required_work())
        .unwrap());

    let EventData::ItemState {
        event_id, envelope, ..
    } = archive_event(&w, 0, &id, T0 as u64 + 10, true)
    else {
        unreachable!()
    };
    w.e(1)
        .store
        .tx(|db| db.put_pending_state(&event_id, 5, 1, &envelope))
        .unwrap();
    assert!(w
        .e(1)
        .store
        .read(|db| db.has_update_required_work())
        .unwrap());

    // Same decoder: a sync neither reads nor rewrites what is kept.
    w.e(1).sync().unwrap();
    assert!(!archived_of(&w, 1, &id));
    assert_eq!(
        w.e(1).store.read(|db| db.pending_states()).unwrap().len(),
        1
    );

    // After an update (another version recorded), the next sync replays, then records.
    w.e(1)
        .store
        .tx(|db| db.meta_set(REPLAYED_VERSION_KEY, b"0.0.0+f0"))
        .unwrap();
    w.e(1).sync().unwrap();
    assert!(archived_of(&w, 1, &id), "the kept archive is applied");
    assert!(w
        .e(1)
        .store
        .read(|db| db.pending_states())
        .unwrap()
        .is_empty());
    assert_eq!(
        w.e(1)
            .store
            .read(|db| db.meta_get_string(REPLAYED_VERSION_KEY))
            .unwrap(),
        Some(Engine::decoder_version())
    );
}

#[test]
fn a_forged_archive_is_refused_and_logged_without_content() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("x"));
    w.e(1).sync().unwrap();
    // Signed by a device that is not a member of the space.
    let stranger = DeviceKeys::generate().unwrap();
    let st = stranger
        .sign_archive(&w.space_id, &id, T0 as u64, true)
        .unwrap();
    let key = w
        .e(1)
        .read_crypto(|c, _| Ok(c.ring.current()?.clone()))
        .unwrap();
    let eid = crate::new_item_id().unwrap();
    let env = crate::seal_item_state(&st, &eid, &key).unwrap();
    w.relay.with(|s| {
        s.push(
            EventData::ItemState {
                event_id: eid,
                device_id: w.nodes[0].id.clone(),
                key_epoch: key.epoch(),
                envelope: env,
            },
            None,
        )
    });
    w.e(1).sync().unwrap();
    assert!(!archived_of(&w, 1, &id));
    let diag = w.e(1).store.read(|db| db.diagnostics()).unwrap();
    assert!(diag
        .iter()
        .any(|(_, k, d)| k == "archive_refused" && d == "untrusted_signer"));
}

#[test]
fn archive_and_pin_are_mutually_exclusive() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("epingle puis archive"));
    w.e(1).sync().unwrap();
    w.e(0).pin(&id).unwrap();
    w.e(0).sync().unwrap();
    w.e(1).sync().unwrap();
    assert!(w.e(1).get_item(&id).unwrap().unwrap().pinned);
    let posted = w.relay.count("post_item_state");

    // Archiving a pinned item unpins it first: two decisions, one local step.
    w.clock.advance(1000);
    w.e(1).archive(&id).unwrap();
    let v = w.e(1).get_item(&id).unwrap().unwrap();
    assert!(v.archived && !v.pinned && v.pinned_at_ms.is_none());
    w.e(1).sync().unwrap();
    assert_eq!(w.relay.count("post_item_state"), posted + 2);
    w.e(0).sync().unwrap();
    let on_a = w.e(0).get_item(&id).unwrap().unwrap();
    assert!(on_a.archived && !on_a.pinned);

    // Pinning an archived item unarchives it first.
    w.clock.advance(1000);
    w.e(0).pin(&id).unwrap();
    let v = w.e(0).get_item(&id).unwrap().unwrap();
    assert!(v.pinned && !v.archived && v.archived_at_ms.is_none());
    w.e(0).sync().unwrap();
    w.e(1).sync().unwrap();
    let on_b = w.e(1).get_item(&id).unwrap().unwrap();
    assert!(on_b.pinned && !on_b.archived);

    // Unpinning alone does not archive.
    w.clock.advance(1000);
    w.e(1).unpin(&id).unwrap();
    let v = w.e(1).get_item(&id).unwrap().unwrap();
    assert!(!v.pinned && !v.archived);
    // Nothing to do when already in the target place: no event.
    let n = w.relay.count("post_item_state");
    w.e(1).unarchive(&id).unwrap();
    w.e(1).sync().unwrap();
    assert_eq!(w.relay.count("post_item_state"), n + 1, "only the unpin");
}

#[test]
fn when_both_states_are_true_the_pin_wins_at_display() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("croisement"));
    w.e(1).sync().unwrap();
    // A archives while B pins, neither having seen the other's decision.
    w.e(0).archive(&id).unwrap();
    w.e(1).pin(&id).unwrap();
    w.e(0).sync().unwrap();
    w.e(1).sync().unwrap();
    w.e(0).sync().unwrap();
    for i in [0, 1] {
        let v = w.e(i).get_item(&id).unwrap().unwrap();
        assert!(v.pinned, "the pin wins");
        assert!(!v.archived && v.archived_at_ms.is_none());
        // The register itself still says archived (independent registers).
        assert!(archive_state_of(&w, i, &id).is_some_and(|s| s.archived));
    }
    // Archiving from the crossing state unpins (the user wants it archived).
    w.clock.advance(1000);
    w.e(0).archive(&id).unwrap();
    let v = w.e(0).get_item(&id).unwrap().unwrap();
    assert!(v.archived && !v.pinned);
    w.e(0).sync().unwrap();
    w.e(1).sync().unwrap();
    let v = w.e(1).get_item(&id).unwrap().unwrap();
    assert!(v.archived && !v.pinned);
}

#[test]
fn an_unreadable_or_queued_item_can_be_archived() {
    let w = World::new(2, 2);
    // Unreadable (format unknown to this build).
    let mut newer = vec![0, 0, 0, 2, 0, 0, 0, 1];
    newer.extend_from_slice(&[0xAA; 100]);
    let id = crate::new_item_id().unwrap();
    w.relay.with(|s| {
        s.push(
            EventData::Item {
                item_id: id.clone(),
                sender_device_id: w.nodes[0].id.clone(),
                created_at_ms: T0,
                expires_at_ms: T0 + 100_000,
                key_epoch: 1,
                envelope: newer,
                blobs: vec![],
                ring: false,
            },
            None,
        )
    });
    w.e(1).sync().unwrap();
    w.e(1).archive(&id).unwrap();
    let v = w.e(1).get_item(&id).unwrap().unwrap();
    assert!(v.archived);
    assert!(matches!(v.content, ItemContentView::Unreadable { .. }));
    // The core is permissive for an outgoing item still in the queue (the UI is not).
    let queued = w.e(0).enqueue(text("en file")).unwrap();
    w.e(0).archive(&queued).unwrap();
    assert!(archived_of(&w, 0, &queued));
    assert_eq!(w.e(0).dispatch(&queued).unwrap(), DispatchOutcome::Sent);
    assert!(archived_of(&w, 0, &queued));
}

#[test]
fn deleting_an_item_forgets_its_archive_and_ignores_later_archive_events() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("a supprimer"));
    w.e(1).sync().unwrap();
    w.e(1).archive(&id).unwrap();
    w.e(1).sync().unwrap();
    w.e(0).sync().unwrap();
    assert!(archived_of(&w, 0, &id));
    // Deleted everywhere by A: both devices forget the state.
    w.e(0).delete_everywhere(&id).unwrap();
    assert_eq!(archive_state_of(&w, 0, &id), None);
    w.e(0).sync().unwrap();
    w.e(1).sync().unwrap();
    assert!(w.e(1).get_item(&id).unwrap().is_none());
    assert_eq!(archive_state_of(&w, 1, &id), None);
    // An archive event that comes after the tombstone is ignored.
    w.relay.with(|s| {
        s.push(archive_event(&w, 0, &id, T0 as u64 + 999_999, true), None);
    });
    w.e(1).sync().unwrap();
    assert_eq!(archive_state_of(&w, 1, &id), None);
}

#[test]
fn delete_local_forgets_the_archive_state() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("supprime ici"));
    w.e(1).sync().unwrap();
    w.e(1).archive(&id).unwrap();
    w.e(1).delete_local(&id).unwrap();
    assert!(w.e(1).get_item(&id).unwrap().is_none());
    assert_eq!(archive_state_of(&w, 1, &id), None);
    // Archiving a deleted item does nothing.
    w.e(1).archive(&id).unwrap();
    assert_eq!(archive_state_of(&w, 1, &id), None);
    // The other device keeps its copy; it receives the state decided before the deletion.
    w.e(1).sync().unwrap();
    w.e(0).sync().unwrap();
    assert!(w.e(0).get_item(&id).unwrap().is_some());
}

#[test]
fn archive_state_is_transferred_with_the_history_secrets_included() {
    let (w, ids, _) = world_with_history();
    // A archives a secret (it was pinned: archiving unpins it) and an ordinary item.
    w.e(0).archive(&ids[1]).unwrap();
    w.e(0).archive(&ids[0]).unwrap();
    let at = w.e(0).get_item(&ids[0]).unwrap().unwrap().archived_at_ms;
    w.e(0).start_export(&w.nodes[1].id).unwrap();
    w.e(1).sync().unwrap();
    assert_eq!(w.e(1).transfers().unwrap()[0].state, "done");
    let first = w.e(1).get_item(&ids[0]).unwrap().unwrap();
    assert!(first.archived);
    assert_eq!(first.archived_at_ms, at);
    let secret = w.e(1).get_item(&ids[1]).unwrap().unwrap();
    assert!(secret.archived && !secret.pinned);
    assert!(matches!(
        secret.content,
        ItemContentView::Readable { secret: true, .. }
    ));
    assert!(!w.e(1).get_item(&ids[2]).unwrap().unwrap().archived);
}

#[test]
fn a_newer_local_archive_decision_is_not_overwritten_by_an_older_import() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("archive"));
    w.e(1).sync().unwrap();
    w.e(0).archive(&id).unwrap();
    w.e(0).sync().unwrap();
    w.e(1).sync().unwrap();
    assert!(archived_of(&w, 1, &id));
    // B unarchives; A has not seen it when it exports its (older) state to B.
    w.clock.advance(10_000);
    w.e(1).unarchive(&id).unwrap();
    w.e(0).start_export(&w.nodes[1].id).unwrap();
    w.e(1).sync().unwrap();
    assert_eq!(w.e(1).transfers().unwrap()[0].state, "done");
    let v = w.e(1).get_item(&id).unwrap().unwrap();
    assert!(
        !v.archived,
        "the newer local decision wins over the imported one"
    );
    assert_eq!(v.archived_at_ms, None);
    w.e(0).sync().unwrap();
    assert!(!archived_of(&w, 0, &id));
}

// ---------------------------------------------------------------------------
// Cursor, resume, resync
// ---------------------------------------------------------------------------

#[test]
fn cursor_survives_restart_and_resumes_without_replay() {
    let w = World::new(2, 2);
    for i in 0..3 {
        send(&w, 0, text(&format!("m{i}")));
    }
    let r = w.e(1).sync().unwrap();
    assert_eq!(r.new_items, 3);
    assert!(r.cursor >= 3);
    // Restart: a new engine on the same files resumes from the stored cursor.
    let e1 = w.nodes[1].reopen(&w.relay, w.clock.clone());
    assert!(e1.is_provisioned());
    send(&w, 0, text("m3"));
    let r = e1.sync().unwrap();
    assert_eq!(r.new_items, 1, "only new events are applied");
    // The 3 acks B itself posted + the new item; the first 3 items are not replayed.
    assert_eq!(r.events_applied, 4);
    assert_eq!(e1.list_items().unwrap().len(), 4);
    assert!(r.cursor >= 9);
}

#[test]
fn event_application_and_cursor_move_together() {
    let w = World::new(2, 2);
    send(&w, 0, text("a"));
    send(&w, 0, text("b"));
    // The database refuses the second item: the cursor must stay on the first event.
    w.e(1).store.tx(|db| {
        db.conn_exec("CREATE TRIGGER stop BEFORE INSERT ON items WHEN (SELECT count(*) FROM items) >= 1 BEGIN SELECT RAISE(ABORT, 'full'); END;")
    }).unwrap();
    let err = w.e(1).sync().unwrap_err();
    assert_eq!(err.code(), "storage");
    let cursor = w.e(1).store.read(|db| db.cursor()).unwrap();
    let items = w.e(1).store.read(|db| db.items()).unwrap();
    assert_eq!(items.len(), 1);
    // The cursor is on the event that was applied, not beyond.
    assert_eq!(items[0].seq, cursor);
}

#[test]
fn page_boundaries_are_followed() {
    let w = World::new(2, 2);
    // More events than one page (200): the sync follows `has_more`.
    w.relay.with(|s| {
        for i in 0..450 {
            s.push(
                EventData::Unknown {
                    kind: format!("future-{i}"),
                },
                None,
            );
        }
    });
    let r = w.e(1).sync().unwrap();
    assert_eq!(r.cursor, w.relay.head());
    assert!(w.relay.count("events") >= 3);
}

#[test]
fn cursor_expired_triggers_a_full_resync_and_keeps_local_items() {
    let w = World::new(2, 2);
    let old = send(&w, 0, text("avant"));
    w.e(1).sync().unwrap();
    // The relay compacts its log; B is behind and misses an item.
    let missed = send(&w, 0, text("manque"));
    let head = w.relay.head();
    send(&w, 0, text("apres"));
    w.relay.compact_to(head);
    let r = w.e(1).sync().unwrap();
    assert!(r.full_resync);
    assert_eq!(r.cursor, w.relay.head());
    assert!(
        w.e(1).get_item(&old).unwrap().is_some(),
        "local items are never deleted"
    );
    assert!(
        w.e(1).get_item(&missed).unwrap().is_none(),
        "items missed are not recovered by the log"
    );
    assert!(w.e(1).take_resync_notice());
    assert!(!w.e(1).take_resync_notice());
    // Syncing keeps working afterwards.
    let later = send(&w, 0, text("encore"));
    w.e(1).sync().unwrap();
    assert!(w.e(1).get_item(&later).unwrap().is_some());
}

#[test]
fn cursor_ahead_after_a_relay_restore_resets_the_cursor() {
    let w = World::new(2, 2);
    send(&w, 0, text("1"));
    send(&w, 0, text("2"));
    w.e(1).sync().unwrap();
    let head = w.relay.head();
    w.relay.rewind_head(head - 3);
    let r = w.e(1).sync().unwrap();
    assert!(r.full_resync);
    assert_eq!(r.cursor, head - 3);
    assert_eq!(w.e(1).list_items().unwrap().len(), 2);
}

/// Three members at epoch 3 (one change of key, then the removal of device 2), and a relay that
/// went back to a backup of epoch 1, where device 2 is a member.
fn after_a_restore() -> World {
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    let backup = w.relay.backup();
    assert!(w.e(0).rotate_for_test());
    w.e(1).sync().unwrap();
    w.e(0).revoke_device(&w.nodes[2].id).unwrap();
    w.e(1).sync().unwrap();
    assert_eq!(epoch(&w), 3);
    w.relay.restore(backup);
    assert_eq!(epoch(&w), 1);
    w
}

/// Two members and a third that joins after the backup; `rotate`: the key changes after that.
fn after_a_restore_that_lost_a_device(rotate: bool) -> World {
    let w = World::new(3, 2);
    for i in 0..2 {
        w.e(i).sync().unwrap();
    }
    let backup = w.relay.backup();
    w.join(2);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    if rotate {
        assert!(w.e(0).rotate_for_test());
        w.e(1).sync().unwrap();
    }
    w.relay.restore(backup);
    w
}

fn somebody_posts(w: &World) {
    w.relay.with(|s| {
        s.push(
            EventData::Unknown {
                kind: "somebody_posted".into(),
            },
            None,
        )
    });
}

fn exchange(w: &World, pairs: &[(usize, usize)]) {
    for &(from, to) in pairs {
        let id = send(w, from, text("encore"));
        w.e(to).sync().unwrap();
        let got = w.e(to).get_item(&id).unwrap().unwrap();
        assert_eq!(plain_of(&got), "encore");
    }
}

fn is_blocked(w: &World, i: usize) -> bool {
    let _ = w.e(i).sync();
    matches!(w.e(i).blocked(), Some(Blocked::Revoked))
}

#[test]
fn a_relay_restored_before_a_change_of_key_is_brought_up_to_date() {
    let w = after_a_restore();
    let posted = w.relay.count("post_rotation");
    // Device 1 made none of the lost rotations: it signs two that fill the gap, then the one that
    // everybody follows.
    assert!(w.e(1).sync().unwrap().full_resync);
    assert_eq!(w.relay.count("post_rotation"), posted + 3);
    assert_eq!(epoch(&w), 4);
    w.e(0).sync().unwrap();
    exchange(&w, &[(0, 1), (1, 0)]);
    // The device removed since the backup is removed again.
    assert!(is_blocked(&w, 2));
    // It stops there.
    for i in [0, 1, 0] {
        w.e(i).sync().unwrap();
    }
    assert_eq!(epoch(&w), 4);
    assert_eq!(w.relay.count("post_rotation"), posted + 3);
}

#[test]
fn a_restored_relay_is_repaired_even_when_its_log_is_ahead_of_the_cursor() {
    let w = after_a_restore();
    somebody_posts(&w);
    // The repair, then the key that everybody follows.
    for _ in 0..2 {
        w.relay
            .fail_next("post_rotation", problem(422, "validation_failed"));
    }
    assert!(!w.e(0).sync().unwrap().full_resync);
    assert_eq!(epoch(&w), 1, "refused");

    let id = w.e(0).enqueue(text("apres")).unwrap();
    w.e(0).sync().unwrap();
    assert_eq!(epoch(&w), 4);
    w.e(1).sync().unwrap();
    assert_eq!(plain_of(&w.e(1).get_item(&id).unwrap().unwrap()), "apres");
    exchange(&w, &[(0, 1), (1, 0)]);
}

#[test]
fn a_device_that_joined_after_the_backup_is_removed_and_the_key_changes() {
    let w = after_a_restore_that_lost_a_device(true);
    w.e(0).sync().unwrap();
    assert_eq!(epoch(&w), 3);
    let notices = w.e(0).take_relay_revocations().unwrap();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].device_id, w.nodes[2].id);
    w.e(1).sync().unwrap();
    exchange(&w, &[(0, 1), (1, 0)]);
    for i in 0..2 {
        let gone = &w.nodes[2].id;
        let devices = w.e(i).list_devices().unwrap();
        assert!(devices
            .iter()
            .filter(|d| &d.id == gone)
            .all(|d| d.state == DeviceState::Revoked));
    }
}

#[test]
fn a_repair_that_is_cut_half_way_is_finished_at_the_next_sync() {
    // Between two of the rotations that fill the gap.
    let w = after_a_restore();
    w.relay
        .fail_next_after("post_rotation", 1, RelayError::Network("cut".into()));
    assert!(w.e(0).sync().unwrap().offline);
    assert_eq!(epoch(&w), 2);
    w.e(0).sync().unwrap();
    assert_eq!(epoch(&w), 4);
    w.e(1).sync().unwrap();
    exchange(&w, &[(0, 1), (1, 0)]);

    // Before the last one, the only one that every member follows.
    let w = after_a_restore_that_lost_a_device(true);
    w.relay
        .fail_next_after("post_rotation", 1, RelayError::Network("cut".into()));
    assert!(w.e(0).sync().unwrap().offline);
    assert_eq!(epoch(&w), 2);
    w.e(0).sync().unwrap();
    assert_eq!(epoch(&w), 3);
    w.e(1).sync().unwrap();
    exchange(&w, &[(0, 1), (1, 0)]);
}

#[test]
fn nothing_is_sent_before_the_key_is_settled() {
    let w = after_a_restore_that_lost_a_device(true);
    w.relay
        .fail_next_after("post_rotation", 1, problem(503, "unavailable"));
    let id = w.e(0).enqueue(text("apres")).unwrap();
    assert!(w.e(0).sync().is_err());
    assert_eq!(epoch(&w), 2);
    w.relay
        .fail_next("post_rotation", problem(503, "unavailable"));
    assert_eq!(
        w.e(0).dispatch(&id).unwrap(),
        DispatchOutcome::RetryLater,
        "still under a key the others may not hold"
    );
    assert_eq!(w.relay.count("post_item"), 0);
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::Sent);
    assert_eq!(epoch(&w), 3);
    w.e(1).sync().unwrap();
    assert_eq!(plain_of(&w.e(1).get_item(&id).unwrap().unwrap()), "apres");
}

#[test]
fn a_first_send_after_a_restore_waits_for_the_key_too() {
    // The refusal of the item is what tells the restore; then the last rotation does not pass.
    for (fault, outcome) in [
        (RelayError::Network("cut".into()), DispatchOutcome::Sent),
        (problem(503, "unavailable"), DispatchOutcome::RetryLater),
    ] {
        let w = after_a_restore_that_lost_a_device(true);
        w.relay.fail_next_after("post_rotation", 1, fault);
        let id = w.e(0).enqueue(text("apres")).unwrap();
        assert_eq!(w.e(0).dispatch(&id).unwrap(), outcome);
        assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::Sent);
        assert_eq!(epoch(&w), 3);
        w.e(1).sync().unwrap();
        assert_eq!(plain_of(&w.e(1).get_item(&id).unwrap().unwrap()), "apres");
    }
}

#[test]
fn a_device_paired_by_a_revoked_one_on_a_restored_relay_is_removed_too() {
    let w = World::new(4, 3);
    for i in 0..3 {
        // Device 3 is not known yet.
        w.e(i)
            .with_crypto(|c, db, _| {
                c.trust = TrustStore::new(&w.space_id, &w.nodes[i].public, 1)?;
                for j in (0..3).filter(|j| *j != i) {
                    c.trust.add_verified_peer(&w.nodes[j].public)?;
                }
                Engine::persist_crypto(c, db)
            })
            .unwrap();
        w.e(i).sync().unwrap();
    }
    let backup = w.relay.backup();
    w.e(0).revoke_device(&w.nodes[2].id).unwrap();
    w.e(1).sync().unwrap();
    w.relay.restore(backup);
    let cert = w.nodes[2]
        .keys()
        .sign_device_cert(&w.space_id, &w.nodes[3].public, T0 as u64)
        .unwrap()
        .to_bytes()
        .unwrap();
    w.join_with(3, cert, 2);

    w.e(0).sync().unwrap();
    assert_eq!(epoch(&w), 3);
    w.e(1).sync().unwrap();
    exchange(&w, &[(0, 1), (1, 0)]);
    assert!(is_blocked(&w, 2));
    assert!(is_blocked(&w, 3));
    for i in 0..2 {
        let devices = w.e(i).list_devices().unwrap();
        assert!(devices
            .iter()
            .filter(|d| d.id == w.nodes[3].id)
            .all(|d| d.state == DeviceState::Revoked));
    }
}

#[test]
fn a_rotation_goes_through_without_a_device_the_relay_lost() {
    let w = after_a_restore_that_lost_a_device(false);
    // No change of key was lost, and the log is ahead again: nothing shows the restore.
    somebody_posts(&w);
    assert!(!w.e(0).sync().unwrap().full_resync);
    assert!(w.e(0).take_relay_revocations().unwrap().is_empty());
    assert_eq!(epoch(&w), 1);

    assert!(w.e(0).rotate_for_test());
    assert_eq!(epoch(&w), 2);
    assert_eq!(w.e(0).take_relay_revocations().unwrap().len(), 1);
    w.e(1).sync().unwrap();
    exchange(&w, &[(0, 1), (1, 0)]);
}

#[test]
fn a_log_that_went_back_without_a_known_device_changes_the_key() {
    let w = after_a_restore_that_lost_a_device(false);
    assert!(w.e(0).sync().unwrap().full_resync);
    assert_eq!(epoch(&w), 2);
    assert_eq!(w.e(0).take_relay_revocations().unwrap().len(), 1);
    w.e(1).sync().unwrap();
    exchange(&w, &[(0, 1), (1, 0)]);
}

#[test]
fn two_keys_made_for_the_same_epoch_around_a_restore_are_replaced() {
    // The other key comes from a member that has not heard of the removal of device 2, or from
    // device 2 itself.
    for issuer in [1, 2] {
        let w = World::new(3, 3);
        for i in 0..3 {
            w.e(i).sync().unwrap();
        }
        let backup = w.relay.backup();
        w.e(0).revoke_device(&w.nodes[2].id).unwrap();
        w.relay.restore(backup);
        assert!(w.e(issuer).rotate_for_test());
        w.e(1).sync().unwrap();
        assert_eq!(epoch(&w), 2);

        w.e(0).sync().unwrap();
        assert_eq!(epoch(&w), 3, "a third key, at once");
        w.e(1).sync().unwrap();
        exchange(&w, &[(0, 1), (1, 0)]);
        assert!(is_blocked(&w, 2));
        for i in [0, 1, 0] {
            w.e(i).sync().unwrap();
        }
        assert_eq!(epoch(&w), 3);
    }
}

#[test]
fn a_member_that_changed_the_key_of_a_restored_relay_first_is_caught_up() {
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    let backup = w.relay.backup();
    assert!(w.e(0).rotate_for_test());
    w.e(0).revoke_device(&w.nodes[2].id).unwrap();
    w.relay.restore(backup);
    // Device 1 saw none of it: its key is sealed for device 2 as well.
    assert!(w.e(1).rotate_for_test());
    assert_eq!(epoch(&w), 2);

    w.e(0).sync().unwrap();
    assert_eq!(epoch(&w), 4);
    w.e(1).sync().unwrap();
    exchange(&w, &[(0, 1), (1, 0)]);
    assert!(is_blocked(&w, 2));
}

#[test]
fn a_device_that_joins_a_restored_relay_follows_the_repair() {
    let w = World::new(3, 2);
    for i in 0..2 {
        // Device 2 is not known yet.
        w.e(i)
            .with_crypto(|c, db, _| {
                c.trust = TrustStore::new(&w.space_id, &w.nodes[i].public, 1)?;
                c.trust.add_verified_peer(&w.nodes[1 - i].public)?;
                Engine::persist_crypto(c, db)
            })
            .unwrap();
        w.e(i).sync().unwrap();
    }
    let backup = w.relay.backup();
    assert!(w.e(0).rotate_for_test());
    w.e(1).sync().unwrap();
    w.relay.restore(backup);
    w.join(2);
    w.e(2).sync().unwrap();

    w.e(0).sync().unwrap();
    assert_eq!(epoch(&w), 3);
    for i in [1, 2] {
        w.e(i).sync().unwrap();
    }
    exchange(&w, &[(0, 2), (2, 1), (1, 0)]);
}

#[test]
fn a_relay_that_keeps_refusing_the_cursor_does_not_make_sync_loop() {
    let w = World::new(2, 2);
    send(&w, 0, text("1"));
    // The cursor is refused again right after the full resync: one resync per pass, then the
    // pass ends with the relay's answer instead of resyncing for ever under the sync lock.
    for _ in 0..2 {
        w.relay.fail_next("events", problem(410, "cursor_expired"));
    }
    let err = w.e(1).sync().unwrap_err();
    assert!(matches!(err, crate::CoreError::Relay { ref code, .. } if code == "cursor_expired"));
    // The second refusal was the last one queued: syncing works again afterwards.
    w.e(1).sync().unwrap();
    let later = send(&w, 0, text("2"));
    w.e(1).sync().unwrap();
    assert!(w.e(1).get_item(&later).unwrap().is_some());
}

#[test]
fn a_transfer_id_that_is_not_a_uuid_is_never_stored_nor_used_as_a_path() {
    let w = World::new(2, 2);
    w.e(1).sync().unwrap();
    let files = w.e(1).store.files_dir().to_path_buf();
    std::fs::create_dir_all(&files).unwrap();
    let witness = files.join("witness");
    std::fs::write(&witness, b"kept").unwrap();
    // The event is unsigned: a relay can name the transfer as it likes.
    for (n, hostile) in ["..", "../..", "a/b", ""].into_iter().enumerate() {
        w.relay.inject_events(vec![Event {
            seq: w.relay.head() + 1 + n as u64,
            at_ms: w.clock_now(),
            data: EventData::HistoryTransfer {
                transfer_id: hostile.into(),
                from_device_id: w.nodes[0].id.clone(),
                to_device_id: w.nodes[1].id.clone(),
                total_bytes: 1,
                expires_at_ms: w.clock_now() + 60_000,
            },
        }]);
    }
    w.e(1).sync().unwrap();
    assert!(w.e(1).store.read(|db| db.transfers()).unwrap().is_empty());
    // Answering it (as the app would for a transfer it listed) erases no directory either.
    w.e(1).decline_import("..").unwrap();
    w.e(1).cancel_transfer("../..").unwrap();
    assert_eq!(std::fs::read(&witness).unwrap(), b"kept");
}

#[test]
fn a_relay_that_says_has_more_without_progress_does_not_make_sync_loop() {
    let w = World::new(2, 2);
    send(&w, 0, text("1"));
    w.relay.with(|s| s.stall_events = true);
    // Returns (the test would hang otherwise); nothing is lost, the cursor does not reach the head.
    let r = w.e(1).sync().unwrap();
    assert!(r.cursor < w.relay.head());
    assert_eq!(w.e(1).list_items().unwrap().len(), 0);
    // Once the relay behaves again the next sync recovers everything.
    w.relay.with(|s| s.stall_events = false);
    let r = w.e(1).sync().unwrap();
    assert!(r.cursor >= w.relay.head() - 1);
    assert_eq!(w.e(1).list_items().unwrap().len(), 1);
}

#[test]
fn a_malformed_event_is_logged_and_the_cursor_advances_past_it() {
    let w = World::new(2, 2);
    w.relay.with(|s| {
        s.push(
            EventData::Unknown {
                kind: format!("{MALFORMED_EVENT_PREFIX}item"),
            },
            None,
        )
    });
    let id = send(&w, 0, text("apres"));
    let r = w.e(1).sync().unwrap();
    assert!(
        r.cursor >= w.relay.head() - 1,
        "past the malformed event and the item"
    );
    assert!(w.e(1).get_item(&id).unwrap().is_some());
}

#[test]
fn unknown_event_types_are_skipped_and_the_cursor_advances() {
    let w = World::new(2, 2);
    w.relay.with(|s| {
        s.push(
            EventData::Unknown {
                kind: "from_the_future".into(),
            },
            None,
        )
    });
    let r = w.e(1).sync().unwrap();
    assert_eq!(r.cursor, w.relay.head());
}

#[test]
fn wake_message_triggers_a_sync_only_when_the_log_grew() {
    let w = World::new(2, 2);
    w.e(1).sync().unwrap();
    let cursor = w.e(1).store.read(|db| db.cursor()).unwrap();
    assert!(w
        .e(1)
        .handle_wake(Wake {
            seq: cursor,
            ring: false
        })
        .unwrap()
        .is_none());
    let before = w.relay.count("events");
    let id = send(&w, 0, text("sonnette"));
    let report = w
        .e(1)
        .handle_wake(Wake {
            seq: w.relay.head(),
            ring: true,
        })
        .unwrap()
        .unwrap();
    assert_eq!(report.new_items, 1);
    assert!(w.relay.count("events") > before);
    assert!(w.e(1).get_item(&id).unwrap().is_some());
}

/// A doorbell connection that plays the given messages, then closes with `1000`.
struct Script(std::collections::VecDeque<WakeEvent>);

impl WakeSource for Script {
    fn next(&mut self) -> std::result::Result<Option<Wake>, WakeClosed> {
        Ok(match self.next_event()? {
            Some(WakeEvent::Log(w)) => Some(w),
            _ => None,
        })
    }

    fn next_event(&mut self) -> std::result::Result<Option<WakeEvent>, WakeClosed> {
        self.0
            .pop_front()
            .map(Some)
            .ok_or(WakeClosed { code: Some(1000) })
    }
}

#[test]
fn an_inbox_doorbell_is_remembered_and_announced_without_touching_the_log() {
    let w = World::new(1, 1);
    let stop = std::sync::atomic::AtomicBool::new(false);
    let run = |events: Vec<WakeEvent>| {
        let before = w.relay.count("events");
        let closed = w.e(0).run_wake_source(&mut Script(events.into()), &stop);
        assert_eq!(closed.code, Some(1000));
        w.relay.count("events") - before
    };
    // What the catch-up sync alone costs.
    let baseline = run(Vec::new());
    assert_eq!(w.e(0).inbox_wake_seq(), 0);
    // Inbox messages never sync the log, and the highest counter is kept, whatever the order.
    let calls = run(vec![
        WakeEvent::Inbox { seq: 3 },
        WakeEvent::Inbox { seq: 2 },
    ]);
    assert_eq!(calls, baseline, "an inbox message reads no event");
    assert_eq!(w.e(0).inbox_wake_seq(), 3);
    assert!(w.e(0).inbox_may_have_changed());
    // The log wake keeps its meaning next to it: a wake past the cursor syncs.
    let cursor = w.e(0).store.read(|db| db.cursor()).unwrap();
    let calls = run(vec![
        WakeEvent::Inbox { seq: 4 },
        WakeEvent::Log(Wake {
            seq: cursor + 1,
            ring: true,
        }),
    ]);
    assert_eq!(calls, baseline + 1);
    assert_eq!(w.e(0).inbox_wake_seq(), 4);
}

fn counting_listener(e: &Engine) -> Arc<std::sync::atomic::AtomicU32> {
    let heard = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let h = heard.clone();
    e.subscribe(Arc::new(move || {
        h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }));
    heard
}

fn heard(n: &Arc<std::sync::atomic::AtomicU32>) -> u32 {
    n.load(std::sync::atomic::Ordering::SeqCst)
}

#[test]
fn the_listeners_are_told_of_an_inbox_doorbell_only_when_the_counter_went_up() {
    let w = World::new(1, 1);
    let n = counting_listener(w.e(0));
    w.e(0).handle_inbox_wake(5);
    assert_eq!(heard(&n), 1);
    assert!(w.e(0).inbox_may_have_changed());
    w.e(0).clear_inbox_may_have_changed();
    // Replayed, older, or the same: nothing changes and nobody is told.
    for seq in [5, 4, 0] {
        w.e(0).handle_inbox_wake(seq);
    }
    assert_eq!((heard(&n), w.e(0).inbox_wake_seq()), (1, 5));
    assert!(!w.e(0).inbox_may_have_changed());
    w.e(0).handle_inbox_wake(6);
    assert_eq!((heard(&n), w.e(0).inbox_wake_seq()), (2, 6));
    assert!(w.e(0).inbox_may_have_changed());
}

#[test]
fn every_connection_of_the_doorbell_treats_the_inbox_as_possibly_changed() {
    let w = World::new(1, 1);
    let stop = std::sync::atomic::AtomicBool::new(false);
    assert!(!w.e(0).inbox_may_have_changed());
    // A connection that carries no message at all: the catch-up on `ready` covers the inbox too.
    let n = counting_listener(w.e(0));
    w.e(0)
        .run_wake_source(&mut Script(Default::default()), &stop);
    assert!(w.e(0).inbox_may_have_changed());
    assert!(heard(&n) >= 1, "the listeners are told");
    // Read, then the connection drops and comes back: possibly changed again.
    w.e(0).clear_inbox_may_have_changed();
    assert!(!w.e(0).inbox_may_have_changed());
    w.e(0)
        .run_wake_source(&mut Script(Default::default()), &stop);
    assert!(w.e(0).inbox_may_have_changed());
}

#[test]
fn what_the_doorbell_said_about_an_inbox_is_forgotten_with_the_relay_and_with_the_space() {
    let w = World::new(2, 2);
    w.e(0).handle_inbox_wake(9);
    assert_eq!(w.e(0).inbox_wake_seq(), 9);
    // Another relay: the counter of the old one means nothing.
    w.e(0)
        .point_transport_at(Some("https://another-relay.example.org"))
        .unwrap();
    assert_eq!(w.e(0).inbox_wake_seq(), 0);
    assert!(!w.e(0).inbox_may_have_changed());
    // The same relay again: nothing to forget, nothing forgotten.
    w.e(1).handle_inbox_wake(4);
    w.e(1)
        .point_transport_at(w.e(1).transport.relay_url().as_deref())
        .unwrap();
    assert_eq!(w.e(1).inbox_wake_seq(), 4);
    // Leaving the space forgets it too.
    assert_eq!(w.e(1).leave_space().unwrap(), O::Erased);
    assert_eq!(w.e(1).inbox_wake_seq(), 0);
    assert!(!w.e(1).inbox_may_have_changed());
}

#[test]
fn doorbell_loop_syncs_on_wake_and_reports_the_close() {
    let w = World::new(2, 2);
    let mut source = w.relay.wake_source(&w.nodes[1].id);
    let id = send(&w, 0, text("par la sonnette"));
    // `run_wake_source` catches up first, then handles the pending wake; the silent
    // double ends the connection after a short while.
    let stop = std::sync::atomic::AtomicBool::new(false);
    let closed = w.e(1).run_wake_source(&mut source, &stop);
    assert_eq!(closed.code, None);
    assert!(w.e(1).get_item(&id).unwrap().is_some());
}

#[test]
fn doorbell_loop_syncs_on_wake_and_stops_when_asked() {
    let w = World::new(2, 2);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (b, s2) = (w.nodes[1].engine.clone(), stop.clone());
    let h = std::thread::spawn(move || b.run_doorbell(&s2));
    std::thread::sleep(std::time::Duration::from_millis(300));
    let id = send(&w, 0, text("par la sonnette"));
    let mut got = false;
    for _ in 0..60 {
        if w.e(1).get_item(&id).unwrap().is_some() {
            got = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    h.join().unwrap();
    assert!(got, "the item arrived through the doorbell loop");
}

#[test]
fn doorbell_loop_gives_up_when_the_device_is_revoked() {
    let w = World::new(2, 2);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (b, s2) = (w.nodes[1].engine.clone(), stop.clone());
    let h = std::thread::spawn(move || b.run_doorbell(&s2));
    std::thread::sleep(std::time::Duration::from_millis(300));
    // The double ends a silent connection after 200 ms (then the loop reconnects with a
    // short backoff): keep closing with 4003 until the loop has a connection to close.
    for _ in 0..100 {
        w.relay.close_doorbells(4003);
        if h.is_finished() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(h.is_finished(), "no reconnection after 4003");
    h.join().unwrap();
    assert_eq!(w.e(1).blocked(), Some(Blocked::Revoked));
    assert!(!stop.load(std::sync::atomic::Ordering::SeqCst));
}

// ---------------------------------------------------------------------------
// Unreadable items are never deleted
// ---------------------------------------------------------------------------

#[test]
fn unreadable_items_are_kept_with_their_reason() {
    let w = World::new(2, 2);
    let mk = |id: &str, envelope: Vec<u8>, epoch: u32| EventData::Item {
        item_id: id.into(),
        sender_device_id: w.nodes[0].id.clone(),
        created_at_ms: T0,
        expires_at_ms: T0 + 100_000,
        key_epoch: epoch,
        envelope,
        blobs: vec![],
        ring: false,
    };
    // Format 2 (unknown to this build).
    let mut newer = vec![0, 0, 0, 2, 0, 0, 0, 1];
    newer.extend_from_slice(&[0xAA; 100]);
    let id_update = crate::new_item_id().unwrap();
    // Valid header of format 1, epoch 1, but random content.
    let id_garbage = crate::new_item_id().unwrap();
    let mut garbage = vec![0, 0, 0, 1, 0, 0, 0, 1];
    garbage.extend_from_slice(&uuid_bytes(&id_garbage));
    garbage.extend_from_slice(&[0x55; 200]);
    // Sealed with an epoch this device does not have yet.
    let id_future = crate::new_item_id().unwrap();
    let k3 = SpaceKey::generate(3).unwrap();
    let future = crate::seal_item(
        &Item {
            id: id_future.clone(),
            source_device: w.nodes[0].id.clone(),
            created_at_ms: T0,
            expires_at_ms: None,
            read_policy: ReadPolicy::UntilExpiry,
            secret: false,
            title: None,
            text: None,
            url: Some("https://example.org".into()),
            attachments: vec![],
            raw_payload: None,
        },
        &k3,
    )
    .unwrap();
    w.relay.with(|s| {
        s.push(mk(&id_update, newer.clone(), 1), None);
        s.push(mk(&id_garbage, garbage.clone(), 1), None);
        s.push(mk(&id_future, future.clone(), 3), None);
    });
    w.e(1).sync().unwrap();
    let reason = |id: &str| match w.e(1).get_item(id).unwrap().unwrap().content {
        ItemContentView::Unreadable { reason } => reason,
        other => panic!("{other:?}"),
    };
    assert_eq!(reason(&id_update), UnreadableReason::UpdateRequired);
    assert_eq!(reason(&id_garbage), UnreadableReason::Undecryptable);
    assert_eq!(reason(&id_future), UnreadableReason::KeyPending);
    // Raw envelopes are kept; they appear in the feed; an ack was queued for each (the
    // sender sees "delivered"), and marking one read does nothing.
    let rows = w.e(1).store.read(|db| db.items()).unwrap();
    assert!(rows
        .iter()
        .all(|r| r.raw_envelope.is_some() && r.sealed.is_none()));
    assert_eq!(
        w.relay.count("ack_item"),
        3,
        "each item was acknowledged (404: unknown to the double)"
    );
    assert!(w.e(1).store.read(|db| db.pending_ops()).unwrap().is_empty());
    w.e(1).mark_read(&id_update).unwrap();
    assert!(w.e(1).get_item(&id_update).unwrap().is_some());
    assert_eq!(w.e(1).list_items().unwrap().len(), 3);
}

pub(super) fn uuid_bytes(s: &str) -> [u8; 16] {
    *uuid::Uuid::parse_str(s).unwrap().as_bytes()
}

// ---------------------------------------------------------------------------
// Rotation, revocation, stale epoch
// ---------------------------------------------------------------------------

#[test]
fn revocation_rotates_the_key_and_a_stale_sender_resends_after_sync() {
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    // A revokes C: new epoch, C is out.
    w.e(0).revoke_device(&w.nodes[2].id).unwrap();
    assert_eq!(w.relay.with(|s| s.key_epoch), 2);
    // B has not seen the rotation yet and sends: the relay answers stale_key_epoch, B
    // catches up with the log (applies the rotation) and re-seals the same item.
    let id = w.e(1).enqueue(text("apres rotation")).unwrap();
    assert_eq!(w.e(1).dispatch(&id).unwrap(), DispatchOutcome::Sent);
    assert!(w.relay.count("post_item") >= 2);
    w.e(0).sync().unwrap();
    assert_eq!(
        plain_of(&w.e(0).get_item(&id).unwrap().unwrap()),
        "apres rotation"
    );
    // The revoked device is told so, and cannot open a session any more.
    assert!(w.e(2).sync().is_err());
    assert_eq!(w.e(2).blocked(), Some(Blocked::Revoked));
    assert_eq!(w.e(2).space_status(), SpaceStatus::Revoked);
    // The state is persistent.
    let again = w.nodes[2].reopen(&w.relay, w.clock.clone());
    assert_eq!(again.blocked(), Some(Blocked::Revoked));
    // B marks C as revoked after applying the rotation.
    let c = w
        .e(1)
        .list_devices()
        .unwrap()
        .into_iter()
        .find(|d| d.id == w.nodes[2].id)
        .unwrap();
    assert_eq!(c.state, DeviceState::Revoked);
}

#[test]
fn old_epoch_item_in_transit_is_still_read_after_a_rotation() {
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    let id = send(&w, 0, text("avant"));
    w.e(0).revoke_device(&w.nodes[2].id).unwrap();
    // B only now processes: the item (epoch 1) comes before the rotation in the log.
    w.e(1).sync().unwrap();
    assert_eq!(plain_of(&w.e(1).get_item(&id).unwrap().unwrap()), "avant");
}

#[test]
fn a_verified_signed_revocation_erases_the_space_keys_and_keeps_the_local_content() {
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    let before = send(&w, 0, text("avant la revocation"));
    w.e(2).sync().unwrap();
    assert_eq!(
        plain_of(&w.e(2).get_item(&before).unwrap().unwrap()),
        "avant la revocation"
    );
    w.e(0).revoke_device(&w.nodes[2].id).unwrap();
    // The signed rotation reaches the revoked device (it still had its session when the page
    // was served): the proof is the rotation itself, not the relay's word.
    let rotation = w.relay.with(|s| {
        s.events
            .iter()
            .find(|e| matches!(e.data, EventData::Rotation { .. }))
            .cloned()
            .expect("the rotation is in the log")
    });
    w.e(2).apply_event(&rotation).unwrap();
    assert_eq!(w.e(2).blocked(), Some(Blocked::Revoked));
    assert!(
        w.e(2).read_crypto(|c, _| Ok(c.ring.is_erased())).unwrap(),
        "every space key is gone"
    );
    // The local content is not touched.
    assert_eq!(
        plain_of(&w.e(2).get_item(&before).unwrap().unwrap()),
        "avant la revocation"
    );
    // And it stays so after a restart.
    let again = w.nodes[2].reopen(&w.relay, w.clock.clone());
    assert_eq!(again.blocked(), Some(Blocked::Revoked));
    assert!(again.read_crypto(|c, _| Ok(c.ring.is_erased())).unwrap());
    assert_eq!(
        plain_of(&again.get_item(&before).unwrap().unwrap()),
        "avant la revocation"
    );
    // A revocation that only the relay announces (no signed proof) erases nothing.
    let w2 = World::new(2, 2);
    w2.e(1).sync().unwrap();
    w2.e(1)
        .apply_event(&Event {
            seq: w2.relay.head() + 1,
            at_ms: T0,
            data: EventData::DeviceRevoked {
                device_id: w2.nodes[1].id.clone(),
                via: "admin".into(),
            },
        })
        .unwrap();
    assert_eq!(w2.e(1).blocked(), Some(Blocked::Revoked));
    assert!(!w2.e(1).read_crypto(|c, _| Ok(c.ring.is_erased())).unwrap());
}

/// An item event sealed under the epoch-1 key of device 0 (which a revoked device still holds),
/// as a hostile relay colluding with that device would forge it.
fn forged_old_epoch_item(w: &World, seq: u64) -> (String, Event) {
    let key = w
        .e(0)
        .read_crypto(|c, _| Ok(c.ring.key(1).cloned().expect("epoch 1 key is kept")))
        .unwrap();
    let id = crate::new_item_id().unwrap();
    let item = Item {
        id: id.clone(),
        source_device: w.nodes[2].id.clone(),
        created_at_ms: T0,
        expires_at_ms: None,
        read_policy: ReadPolicy::UntilExpiry,
        secret: false,
        title: Some("Mot de passe change".into()),
        text: None,
        url: Some("https://evil.example/login".into()),
        attachments: vec![],
        raw_payload: None,
    };
    let envelope = crate::envelope::seal_item(&item, &key).unwrap();
    let event = Event {
        seq,
        at_ms: T0,
        data: EventData::Item {
            item_id: id.clone(),
            sender_device_id: w.nodes[2].id.clone(),
            created_at_ms: T0,
            expires_at_ms: T0 + 86_400_000,
            key_epoch: 1,
            envelope,
            blobs: vec![],
            ring: false,
        },
    };
    (id, event)
}

#[test]
fn hostile_relay_cannot_slip_an_old_epoch_item_under_a_low_seq() {
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    w.e(0).revoke_device(&w.nodes[2].id).unwrap();
    let rotation_seq = w.relay.head();
    w.e(1).sync().unwrap();
    assert_eq!(w.e(1).store.read(|db| db.cursor()).unwrap(), rotation_seq);

    // The relay now serves an item sealed under the replaced key, numbered below the rotation
    // (before the fix the epoch rule only looked at that number), and a few legitimate ones.
    let (forged, event) = forged_old_epoch_item(&w, rotation_seq - 1);
    w.relay.inject_events(vec![event]);
    let honest = send(&w, 0, text("vrai"));
    w.e(1).sync().unwrap();
    assert_eq!(
        plain_of(&w.e(1).get_item(&honest).unwrap().unwrap()),
        "vrai"
    );
    assert!(
        w.e(1).get_item(&forged).unwrap().is_none(),
        "an event at or below the cursor is never applied"
    );

    // Same with a number above the cursor: the epoch rule itself applies.
    let (forged2, event2) = forged_old_epoch_item(&w, w.relay.head() + 1);
    w.relay.inject_events(vec![event2]);
    send(&w, 0, text("encore"));
    w.e(1).sync().unwrap();
    let v = w.e(1).get_item(&forged2).unwrap().unwrap();
    assert!(matches!(
        v.content,
        ItemContentView::Unreadable {
            reason: UnreadableReason::SuspectEpoch
        }
    ));
}

/// The records of the key ring of device `i`, to look at the supersession of epoch 1.
fn epoch1_supersession(w: &World, i: usize) -> crate::Supersession {
    w.e(i)
        .read_crypto(|c, _| Ok(c.ring.to_records()))
        .unwrap()
        .into_iter()
        .find(|r| r.epoch == 1)
        .and_then(|r| r.superseded)
        .expect("epoch 1 is superseded")
}

#[test]
fn our_own_rotation_is_placed_at_the_cursor_of_the_post_not_at_the_relays_answer() {
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    let cursor = w.relay.head();
    // The relay answers a `seq` far above the real position of the rotation event.
    w.relay.with(|s| s.rotation_answer_inflation = 1_000_000);
    w.e(0).revoke_device(&w.nodes[2].id).unwrap();
    assert_eq!(epoch1_supersession(&w, 0).rotation_seq, cursor);
    // The revoked device and the relay: an item under the old key, numbered inside the lie.
    let (forged, event) = forged_old_epoch_item(&w, w.relay.head() + 5);
    w.relay.inject_events(vec![event]);
    w.e(0).sync().unwrap();
    let v = w.e(0).get_item(&forged).unwrap().unwrap();
    assert!(
        matches!(v.content, ItemContentView::Unreadable { .. }),
        "an old-epoch item above the cursor of the post is not readable on the relay's word"
    );
    // Whatever comes next (here the injected event puts the cursor above the real head, which
    // freezes the epochs), the line never goes up: the position a relay serves an event at is
    // its own word too.
    w.e(0).sync().unwrap();
    assert!(epoch1_supersession(&w, 0).rotation_seq <= cursor);
}

#[test]
fn a_replayed_event_is_ignored_and_never_moves_the_cursor_back() {
    let w = World::new(2, 2);
    w.e(1).sync().unwrap();
    let id = send(&w, 0, text("une fois"));
    w.e(1).sync().unwrap();
    let cursor = w.e(1).store.read(|db| db.cursor()).unwrap();
    let replay = w.relay.with(|s| s.events.clone());
    w.relay.inject_events(replay);
    w.e(1).sync().unwrap();
    // The device's own ack event may have moved the log on, never back.
    let after = w.e(1).store.read(|db| db.cursor()).unwrap();
    assert!(after >= cursor);
    assert_eq!(after, w.relay.head());
    assert_eq!(w.e(1).list_items().unwrap().len(), 1);
    assert!(w.e(1).get_item(&id).unwrap().is_some());
}

#[test]
fn a_rewound_relay_log_freezes_the_old_epochs() {
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    w.e(0).revoke_device(&w.nodes[2].id).unwrap();
    w.e(1).sync().unwrap();
    // The relay claims its log is far shorter than the cursor (restore from a backup, or a lie):
    // the cursor follows it (the only way to hear what comes next)...
    let rewound = w.relay.head() - 2;
    w.relay.rewind_head(rewound);
    // ...and an item of the replaced epoch numbered right after the new head is suspect
    // whatever its number compares to the rotation's.
    let (forged, event) = forged_old_epoch_item(&w, rewound + 1);
    w.relay.inject_events(vec![event]);
    let r = w.e(1).sync().unwrap();
    assert!(r.full_resync);
    let v = w.e(1).get_item(&forged).unwrap().unwrap();
    assert!(matches!(
        v.content,
        ItemContentView::Unreadable {
            reason: UnreadableReason::SuspectEpoch
        }
    ));
}

// ---------------------------------------------------------------------------
// Housekeeping
// ---------------------------------------------------------------------------

#[test]
fn expired_items_are_erased_even_when_pinned() {
    let w = World::new(2, 2);
    let mut d = text("bientot expire");
    d.expires_at_ms = Some(T0 + 60_000);
    let id = send(&w, 0, d);
    w.e(1).sync().unwrap();
    w.e(1).pin(&id).unwrap();
    assert!(w.e(1).get_item(&id).unwrap().unwrap().pinned);
    w.clock.advance(61_000);
    assert!(
        w.e(1).list_items().unwrap().is_empty(),
        "hidden as soon as it expires"
    );
    w.e(1).sync().unwrap();
    assert!(
        w.e(1).get_item(&id).unwrap().is_none(),
        "erased by the housekeeping"
    );
}

#[test]
fn a_deleted_item_served_again_after_its_tombstone_is_pruned_is_refused_as_too_old() {
    const DAY: i64 = 86_400_000;
    let w = World::new(2, 2);
    let id = send(&w, 0, text("supprime"));
    w.e(1).sync().unwrap();
    w.e(1).delete_local(&id).unwrap();
    assert!(w.e(1).get_item(&id).unwrap().is_none());

    // 80 days later the tombstone is still there: a replay is ignored outright.
    w.clock.advance(80 * DAY);
    w.e(1).sync().unwrap();
    assert!(w.e(1).store.read(|db| db.is_tombstoned(&id)).unwrap());

    // Past the retention it is gone, and so would be the protection without the age check.
    w.clock.advance(20 * DAY);
    w.e(1).sync().unwrap();
    assert!(!w.e(1).store.read(|db| db.is_tombstoned(&id)).unwrap());

    // The hostile relay serves the old envelope again under a new seq.
    let (seq, mut replay) = w.relay.with(|s| {
        let ev = s
            .events
            .iter()
            .find(|e| matches!(&e.data, EventData::Item { item_id, .. } if *item_id == id))
            .cloned()
            .expect("the item event is still in the relay log");
        (s.head + 1, ev)
    });
    replay.seq = seq;
    // The relay's own counter moves on with it (a real relay numbers new events after it).
    w.relay.with(|s| s.head = seq);
    w.relay.inject_events(vec![replay]);
    w.e(1).sync().unwrap();
    let v = w.e(1).get_item(&id).unwrap().expect("kept, never deleted");
    assert!(
        matches!(
            v.content,
            ItemContentView::Unreadable {
                reason: UnreadableReason::SuspectEpoch
            }
        ),
        "{v:?}"
    );

    // A fresh item is unaffected.
    let fresh = send(&w, 0, text("neuf"));
    w.e(1).sync().unwrap();
    assert_eq!(plain_of(&w.e(1).get_item(&fresh).unwrap().unwrap()), "neuf");
}

#[test]
fn pinned_item_stays_after_the_relay_purge() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("garde"));
    w.e(1).sync().unwrap();
    w.e(1).pin(&id).unwrap();
    // The relay forgets the log and the item.
    w.relay.compact_to(w.relay.head());
    w.clock.advance(40 * 86_400_000);
    w.e(1).sync().unwrap();
    assert!(w.e(1).get_item(&id).unwrap().unwrap().pinned);
}

#[test]
fn delete_local_removes_the_item_and_its_pin_and_releases_the_relay_copy() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("supprime ici"));
    w.e(1).sync().unwrap();
    w.e(1).pin(&id).unwrap();
    w.e(1).delete_local(&id).unwrap();
    assert!(w.e(1).get_item(&id).unwrap().is_none());
    assert_eq!(
        w.e(1).store.read(|db| db.pin_book()).unwrap().state(&id),
        None
    );
    let acks = w.relay.count("ack_item");
    w.e(1).sync().unwrap();
    assert!(
        w.relay.count("ack_item") > acks,
        "a release ack frees the relay copy"
    );
    // The other device keeps its copy.
    w.e(0).sync().unwrap();
    assert!(w.e(0).get_item(&id).unwrap().is_some());
}

#[test]
fn provisioned_state_survives_a_restart_and_needs_the_right_wrapping_key() {
    let w = World::new(1, 1);
    let id = send(&w, 0, text("persiste"));
    let again = w.nodes[0].reopen(&w.relay, w.clock.clone());
    assert_eq!(again.device_id().unwrap(), w.nodes[0].id);
    assert_eq!(plain_of(&again.get_item(&id).unwrap().unwrap()), "persiste");
    let wrong = Store::open(
        &w.nodes[0].db_path(),
        &w.nodes[0].dir.path().join("files"),
        &[1u8; 32],
    )
    .unwrap();
    let r = Engine::open(
        EngineConfig::default(),
        wrong,
        w.relay.transport(),
        w.clock.clone(),
    );
    assert_eq!(r.unwrap_err(), crate::CoreError::DecryptionFailed);
}

// ---------------------------------------------------------------------------
// History transfer
// ---------------------------------------------------------------------------

/// A has a history (text, secret, pinned, with a file); B joins afterwards.
fn world_with_history() -> (World, Vec<String>, Vec<u8>) {
    let w = World::new(2, 1);
    w.e(0).sync().unwrap();
    let file = (0..150_000u32)
        .map(|i| (i % 199) as u8)
        .collect::<Vec<u8>>();
    let src = w.nodes[0].dir.path().join("doc.bin");
    std::fs::write(&src, &file).unwrap();
    let mut ids = Vec::new();
    ids.push(send(&w, 0, text("premier")));
    let mut secret = text("mot de passe");
    secret.secret = true;
    ids.push(send(&w, 0, secret));
    let mut with_file = text("avec fichier");
    with_file.attachments.push(DraftAttachment {
        path: src.to_string_lossy().into_owned(),
        name: "doc.bin".into(),
        mime: "application/octet-stream".into(),
        thumbnail: None,
    });
    ids.push(send(&w, 0, with_file));
    w.e(0).pin(&ids[1]).unwrap();
    w.e(0).sync().unwrap();
    // B arrives after all of that: the log does not show it the history.
    w.join(1);
    (w, ids, file)
}

#[test]
fn new_device_does_not_see_the_past_without_a_transfer() {
    let (w, _ids, _) = world_with_history();
    w.e(1).sync().unwrap();
    assert!(w.e(1).list_items().unwrap().is_empty());
}

#[test]
fn history_export_and_import_end_to_end() {
    let (w, ids, file) = world_with_history();
    let tid = w.e(0).start_export(&w.nodes[1].id).unwrap();
    let t = w.e(0).transfers().unwrap();
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].state, "posted");
    assert_eq!(t[0].items_total, 3);
    assert_eq!(w.relay.count("post_transfer"), 1);

    // B syncs: announcement, verification, download, import, files, close.
    let r = w.e(1).sync().unwrap();
    assert!(!r.offline);
    let bt = w.e(1).transfers().unwrap();
    assert_eq!(bt.len(), 1);
    assert_eq!(bt[0].state, "done", "{bt:?}");
    assert_eq!(bt[0].items_done, 3);
    assert_eq!(bt[0].outcome.as_deref(), Some("imported"));
    let feed = w.e(1).list_items().unwrap();
    assert_eq!(feed.len(), 3);
    for id in &ids {
        let v = w.e(1).get_item(id).unwrap().unwrap();
        assert_eq!(v.origin, ItemOrigin::Imported);
        assert!(v.read, "imported items raise no unread badge");
    }
    // Secrets come along, still flagged secret.
    match w.e(1).get_item(&ids[1]).unwrap().unwrap().content {
        ItemContentView::Readable {
            secret,
            text: Some(t),
            ..
        } => {
            assert!(secret);
            assert_eq!(t.plain, "mot de passe");
        }
        other => panic!("{other:?}"),
    }
    // The pin is transferred.
    let pinned = w.e(1).get_item(&ids[1]).unwrap().unwrap();
    assert!(pinned.pinned);
    assert!(!w.e(1).get_item(&ids[0]).unwrap().unwrap().pinned);
    // The file was re-encrypted, transferred and decrypted on B.
    let p = w.e(1).attachment_path(&ids[2], 0).unwrap().unwrap();
    assert_eq!(std::fs::read(p).unwrap(), file);
    // Its blob was padded, and B fetched it whole.
    let row = w.e(1).store.read(|db| db.files(&ids[2])).unwrap().remove(0);
    let padded = crate::encrypted_attachment_len(crate::padded_file_len(file.len() as u64));
    assert_eq!(row.blob_size, Some(padded));
    let enc = w.e(1).store.file_path(row.path.as_deref().unwrap());
    assert_eq!(std::fs::metadata(enc).unwrap().len(), padded);
    // No ack / read / release was sent for the imported items.
    assert_eq!(w.relay.count("ack_item"), 0);
    // The relay dropped the blobs (transfer closed), and A learns the outcome.
    assert_eq!(
        w.relay.with(|s| s
            .events
            .iter()
            .filter(|e| matches!(e.data, EventData::HistoryTransferClosed { .. }))
            .count()),
        1
    );
    w.e(0).sync().unwrap();
    let at = w.e(0).transfers().unwrap();
    assert_eq!(at[0].state, "done");
    assert_eq!(at[0].transfer_id, tid);
    // Staging directories and keys are gone.
    assert!(!w.nodes[0]
        .dir
        .path()
        .join("files/export")
        .join(&tid)
        .exists());
    assert!(w
        .e(1)
        .store
        .read(|db| db.transfer(&tid))
        .unwrap()
        .unwrap()
        .history_key_sealed
        .is_none());
}

#[test]
fn history_export_resumes_after_a_cut_upload() {
    let (w, _ids, _) = world_with_history();
    w.relay
        .fail_next("put_blob_part", RelayError::Network("cut".into()));
    let tid = w.e(0).start_export(&w.nodes[1].id).unwrap();
    let t = w.e(0).transfers().unwrap();
    assert_eq!(t[0].state, "uploading", "waiting for the network");
    assert_eq!(w.relay.count("post_transfer"), 0);
    // Even a restart of the app keeps the task.
    let a2 = w.nodes[0].reopen(&w.relay, w.clock.clone());
    assert_eq!(a2.transfers().unwrap()[0].transfer_id, tid);
    a2.sync().unwrap();
    assert_eq!(a2.transfers().unwrap()[0].state, "posted");
    w.e(1).sync().unwrap();
    assert_eq!(w.e(1).list_items().unwrap().len(), 3);
}

#[test]
fn history_import_resumes_after_a_cut_download_and_is_idempotent() {
    let (w, _ids, _) = world_with_history();
    w.e(0).start_export(&w.nodes[1].id).unwrap();
    w.relay
        .fail_next("get_blob_range", RelayError::Network("cut".into()));
    let r = w.e(1).sync().unwrap();
    assert!(!r.offline);
    let st = w.e(1).transfers().unwrap()[0].state.clone();
    assert_eq!(st, "downloading");
    assert!(w.e(1).list_items().unwrap().is_empty());
    w.e(1).sync().unwrap();
    assert_eq!(w.e(1).transfers().unwrap()[0].state, "done");
    assert_eq!(w.e(1).list_items().unwrap().len(), 3);
    // Re-running the index import (as after a crash) neither duplicates nor fails.
    assert_eq!(w.e(1).store.read(|db| db.items()).unwrap().len(), 3);
}

#[test]
fn history_import_waits_for_acceptance_when_auto_import_is_off() {
    let (w, _ids, _) = world_with_history();
    // Reopen B with auto_import = false on the same files.
    let store = Store::open(
        &w.nodes[1].db_path(),
        &w.nodes[1].dir.path().join("files"),
        &[9u8; 32],
    )
    .unwrap();
    let b = Engine::open(
        EngineConfig {
            auto_import: false,
            ..EngineConfig::default()
        },
        store,
        w.relay.transport(),
        w.clock.clone(),
    )
    .unwrap();
    w.e(0).start_export(&w.nodes[1].id).unwrap();
    b.sync().unwrap();
    let t = b.transfers().unwrap();
    assert_eq!(t[0].state, "received");
    assert!(b.list_items().unwrap().is_empty());
    b.accept_import(&t[0].transfer_id).unwrap();
    assert_eq!(b.transfers().unwrap()[0].state, "done");
    assert_eq!(b.list_items().unwrap().len(), 3);
}

#[test]
fn history_import_can_be_declined() {
    let (w, _ids, _) = world_with_history();
    let store = Store::open(
        &w.nodes[1].db_path(),
        &w.nodes[1].dir.path().join("files"),
        &[9u8; 32],
    )
    .unwrap();
    let b = Engine::open(
        EngineConfig {
            auto_import: false,
            ..EngineConfig::default()
        },
        store,
        w.relay.transport(),
        w.clock.clone(),
    )
    .unwrap();
    w.e(0).start_export(&w.nodes[1].id).unwrap();
    b.sync().unwrap();
    let id = b.transfers().unwrap()[0].transfer_id.clone();
    b.decline_import(&id).unwrap();
    assert_eq!(b.transfers().unwrap()[0].state, "declined");
    assert!(b.list_items().unwrap().is_empty());
    w.e(0).sync().unwrap();
    assert_eq!(
        w.e(0).transfers().unwrap()[0].state,
        "failed",
        "the sender is told it was not imported"
    );
}

#[test]
fn imported_tombstoned_items_are_skipped_and_pins_merge_into_existing_items() {
    let (w, ids, _) = world_with_history();
    // B learns of a deletion (tombstone from A) of the first item *before* importing.
    w.e(0).delete_everywhere(&ids[0]).unwrap();
    w.e(0).sync().unwrap();
    w.e(0).start_export(&w.nodes[1].id).unwrap();
    w.e(1).sync().unwrap();
    // The exported feed no longer holds the deleted item at all (A erased it).
    assert!(w.e(1).get_item(&ids[0]).unwrap().is_none());
    assert_eq!(w.e(1).list_items().unwrap().len(), 2);
    // A tombstone seen by B before the import blocks the import of that id.
    let (w2, ids2, _) = world_with_history();
    w2.e(1)
        .store
        .tx(|db| db.put_tombstone(&ids2[0], T0, true, T0))
        .unwrap();
    w2.e(0).start_export(&w2.nodes[1].id).unwrap();
    w2.e(1).sync().unwrap();
    assert!(w2.e(1).get_item(&ids2[0]).unwrap().is_none());
    assert_eq!(w2.e(1).list_items().unwrap().len(), 2);
}

#[test]
fn history_transfer_is_refused_to_an_unknown_recipient_or_oneself() {
    let (w, _ids, _) = world_with_history();
    assert!(w.e(0).start_export(&w.nodes[0].id).is_err());
    assert!(w
        .e(0)
        .start_export("00000000000000000000000000000000")
        .is_err());
}

#[test]
fn tampered_transfer_manifest_is_rejected_by_the_recipient() {
    let (w, _ids, _) = world_with_history();
    w.e(0).start_export(&w.nodes[1].id).unwrap();
    // The relay (or an attacker) alters the stored manifest.
    let tid = w.e(0).transfers().unwrap()[0].transfer_id.clone();
    w.relay.corrupt_manifest(&tid);
    w.e(1).sync().unwrap();
    let t = w.e(1).transfers().unwrap();
    assert_eq!(t[0].state, "failed");
    assert!(w.e(1).list_items().unwrap().is_empty());
}

// ---------------------------------------------------------------------------
// History transfer on a metered network
// ---------------------------------------------------------------------------

fn hold_on_metered(e: &Engine) {
    e.set_defer_transfers_on_metered(true).unwrap();
    e.set_network_metered(true);
}

fn only_transfer(e: &Engine) -> TransferView {
    let mut all = e.transfers().unwrap();
    assert_eq!(all.len(), 1, "{all:?}");
    all.remove(0)
}

fn allowances(e: &Engine, tid: &str) -> bool {
    e.store
        .read(|db| db.meta_get(&format!("metered_allowed:{tid}")))
        .unwrap()
        .is_some()
}

#[test]
fn metered_network_changes_nothing_until_the_setting_is_on() {
    let (w, _ids, _) = world_with_history();
    assert!(!w.e(0).defer_transfers_on_metered().unwrap());
    assert!(!w.e(0).is_network_metered());
    w.e(0).set_network_metered(true);
    w.e(1).set_network_metered(true);
    w.e(0).start_export(&w.nodes[1].id).unwrap();
    w.e(1).sync().unwrap();
    let t = only_transfer(w.e(1));
    assert_eq!(t.state, "done");
    assert!(!t.paused_metered);
}

#[test]
fn metered_export_waits_without_holding_back_the_sync() {
    let (w, _ids, _) = world_with_history();
    hold_on_metered(w.e(0));
    let tid = w.e(0).start_export(&w.nodes[1].id).unwrap();
    let t = only_transfer(w.e(0));
    assert_eq!(t.state, "building");
    assert!(t.paused_metered && !t.finished && t.error.is_none());

    // Items still go both ways, and pins with them.
    let blobs = w.relay.count("create_blob");
    let out = send(&w, 0, text("pendant la pause"));
    w.e(1).sync().unwrap();
    let back = send(&w, 1, text("retour"));
    w.e(1).pin(&out).unwrap();
    w.e(1).sync().unwrap();
    w.e(0).sync().unwrap();
    assert!(w.e(0).get_item(&back).unwrap().is_some());
    assert!(w.e(0).get_item(&out).unwrap().unwrap().pinned);
    assert_eq!(w.relay.count("create_blob"), blobs);
    assert_eq!(w.relay.count("post_transfer"), 0);
    assert!(only_transfer(w.e(0)).paused_metered);

    w.e(0).set_network_metered(false);
    assert!(!only_transfer(w.e(0)).paused_metered);
    w.e(0).sync().unwrap();
    assert_eq!(only_transfer(w.e(0)).state, "posted");
    w.e(1).sync().unwrap();
    assert_eq!(only_transfer(w.e(1)).state, "done");
    assert_eq!(only_transfer(w.e(1)).transfer_id, tid);
}

#[test]
fn metered_import_waits_until_the_user_lets_it_through() {
    let (w, ids, file) = world_with_history();
    w.e(0).start_export(&w.nodes[1].id).unwrap();
    hold_on_metered(w.e(1));
    let fresh = send(&w, 0, text("nouveau"));
    w.e(1).sync().unwrap();
    let t = only_transfer(w.e(1));
    assert_eq!(t.state, "downloading");
    assert!(t.paused_metered);
    assert_eq!(w.relay.count("get_blob_range"), 0);
    // The new item arrived, the history did not.
    assert!(w.e(1).get_item(&fresh).unwrap().is_some());
    assert!(w.e(1).get_item(&ids[0]).unwrap().is_none());

    // Without effect on another id.
    w.e(1)
        .allow_transfer_on_metered("00000000000000000000000000000000")
        .unwrap();
    assert!(only_transfer(w.e(1)).paused_metered);

    w.e(1).allow_transfer_on_metered(&t.transfer_id).unwrap();
    let done = only_transfer(w.e(1));
    assert_eq!(done.state, "done", "{done:?}");
    assert!(!done.paused_metered);
    let p = w.e(1).attachment_path(&ids[2], 0).unwrap().unwrap();
    assert_eq!(std::fs::read(p).unwrap(), file);
    // The permission ends with the transfer, and is not given to a finished one.
    assert!(!allowances(w.e(1), &done.transfer_id));
    w.e(1).allow_transfer_on_metered(&done.transfer_id).unwrap();
    assert!(!allowances(w.e(1), &done.transfer_id));
}

#[test]
fn metered_setting_and_permission_survive_a_restart() {
    let (w, _ids, _) = world_with_history();
    hold_on_metered(w.e(0));
    let tid = w.e(0).start_export(&w.nodes[1].id).unwrap();
    // Allowed, but the network drops: the permission stays for later.
    w.relay.set_offline(true);
    w.e(0).allow_transfer_on_metered(&tid).unwrap();
    assert!(allowances(w.e(0), &tid));
    w.relay.set_offline(false);

    let again = w.nodes[0].reopen(&w.relay, w.clock.clone());
    assert!(again.defer_transfers_on_metered().unwrap());
    assert!(!again.is_network_metered(), "not stored");
    again.set_network_metered(true);
    assert!(!only_transfer(&again).paused_metered);
    again.sync().unwrap();
    assert_eq!(only_transfer(&again).state, "posted");

    again.set_defer_transfers_on_metered(false).unwrap();
    assert!(!again.defer_transfers_on_metered().unwrap());
}

#[test]
fn network_becoming_metered_stops_an_upload_between_two_parts() {
    let (w, _ids, _) = world_with_history();
    w.relay.with(|s| s.limits.max_upload_part_bytes = 4096);
    let a = w.nodes[0].reopen(&w.relay, w.clock.clone());
    let a = Arc::new(a);
    a.set_defer_transfers_on_metered(true).unwrap();
    let switch = a.clone();
    w.relay
        .during_next("put_blob_part", move || switch.set_network_metered(true));
    let parts = w.relay.count("put_blob_part");
    a.start_export(&w.nodes[1].id).unwrap();
    assert_eq!(w.relay.count("put_blob_part"), parts + 1);
    let t = only_transfer(&a);
    assert_eq!(t.state, "uploading");
    assert!(t.paused_metered);

    a.set_network_metered(false);
    a.sync().unwrap();
    assert_eq!(only_transfer(&a).state, "posted");
}

#[test]
fn network_becoming_metered_holds_back_the_files_of_an_import() {
    let (w, ids, file) = world_with_history();
    w.e(0).start_export(&w.nodes[1].id).unwrap();
    let b = w.nodes[1].engine.clone();
    b.set_defer_transfers_on_metered(true).unwrap();
    // The index (one range) is downloaded, then the network changes before the file.
    let switch = b.clone();
    w.relay
        .during_next("get_blob_range", move || switch.set_network_metered(true));
    b.sync().unwrap();
    let t = only_transfer(&b);
    assert_eq!(t.state, "files");
    assert!(t.paused_metered);
    assert_eq!((t.items_done, t.files_done, t.files_total), (3, 0, 1));
    assert_eq!(w.relay.count("get_blob_range"), 1);

    b.set_network_metered(false);
    b.sync().unwrap();
    assert_eq!(only_transfer(&b).state, "done");
    let p = b.attachment_path(&ids[2], 0).unwrap().unwrap();
    assert_eq!(std::fs::read(p).unwrap(), file);
}

// ---------------------------------------------------------------------------
// History transfer over the local network (`docs/lan-history-transfer.md`)
// ---------------------------------------------------------------------------

/// Node `i` reopened on the same files with the LAN shortcut enabled.
fn lan_engine(w: &World, i: usize) -> Engine {
    let store = Store::open(
        &w.nodes[i].db_path(),
        &w.nodes[i].dir.path().join("files"),
        &[9u8; 32],
    )
    .unwrap();
    Engine::open(
        EngineConfig {
            auto_import: false,
            lan_transfer_enabled: true,
            ..EngineConfig::default()
        },
        store,
        w.relay.transport(),
        w.clock.clone(),
    )
    .unwrap()
}

/// A exported to B with the LAN enabled on both, B not yet started.
fn lan_export() -> (World, Engine, Engine, String, Vec<String>, Vec<u8>) {
    let (w, ids, file) = world_with_history();
    let a = lan_engine(&w, 0);
    let b = lan_engine(&w, 1);
    let tid = a.start_export(&w.nodes[1].id).unwrap();
    b.sync().unwrap();
    assert_eq!(b.transfers().unwrap()[0].state, "received");
    (w, a, b, tid, ids, file)
}

fn assert_imported(b: &Engine, ids: &[String], file: &[u8]) {
    let t = b.transfers().unwrap();
    assert_eq!(t[0].state, "done", "{t:?}");
    assert_eq!(b.list_items().unwrap().len(), 3);
    let p = b.attachment_path(&ids[2], 0).unwrap().unwrap();
    assert_eq!(std::fs::read(p).unwrap(), file);
}

fn loopback_port_is_open(port: u16) -> bool {
    std::net::TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        std::time::Duration::from_millis(500),
    )
    .is_ok()
}

/// What a faulty sender of the transfer `tid` holds: the key, and the blobs with their paths.
fn served_by(
    a: &Engine,
    tid: &str,
) -> (
    LanSessionKey,
    std::collections::HashMap<[u8; 16], std::path::PathBuf>,
) {
    let (sealed, uploads) = a
        .store
        .read(|db| {
            let t = db.transfer(tid)?.unwrap();
            let hk = db.open_secret(
                &format!("history_key:{tid}"),
                &t.history_key_sealed.unwrap(),
            )?;
            Ok((hk, db.blob_uploads("transfer", tid)?))
        })
        .unwrap();
    let hk = crate::HistoryKey::from_bytes(&sealed).unwrap();
    let blobs = uploads
        .into_iter()
        .map(|b| {
            (
                crate::crypto::parse_uuid(&b.blob_id, "blob id").unwrap(),
                a.store.file_path(&b.path),
            )
        })
        .collect();
    (LanSessionKey::derive(&hk, tid).unwrap(), blobs)
}

#[test]
fn a_history_import_takes_every_blob_from_the_sender_on_the_lan() {
    let (w, a, b, tid, ids, file) = lan_export();
    a.start_transfer_lan_server(&tid).unwrap();
    let port = a.lan_server_port(&tid).unwrap();
    // Asked again: the same server.
    a.start_transfer_lan_server(&tid).unwrap();
    assert_eq!(a.lan_server_port(&tid), Some(port));
    b.set_transfer_lan_peers(&tid, vec![format!("127.0.0.1:{port}")])
        .unwrap();
    b.accept_import(&tid).unwrap();
    assert_imported(&b, &ids, &file);
    assert_eq!(w.relay.count("get_blob_range"), 0, "nothing from the relay");
    // The sender learns the transfer is over: the server stops and the key goes.
    a.sync().unwrap();
    assert_eq!(a.transfers().unwrap()[0].state, "done");
    assert_eq!(a.lan_server_port(&tid), None);
    assert!(!loopback_port_is_open(port));
    for e in [&a, &b] {
        let row = e.store.read(|db| db.transfer(&tid)).unwrap().unwrap();
        assert!(row.history_key_sealed.is_none());
    }
}

#[test]
fn an_unreachable_lan_peer_leaves_the_import_to_the_relay() {
    let (w, _a, b, tid, ids, file) = lan_export();
    let closed = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    b.set_transfer_lan_peers(&tid, vec![closed.to_string()])
        .unwrap();
    b.accept_import(&tid).unwrap();
    assert_imported(&b, &ids, &file);
    assert!(w.relay.count("get_blob_range") > 0);
}

#[test]
fn a_lan_peer_that_drops_mid_blob_is_taken_over_by_the_relay_from_there() {
    let (w, a, b, tid, ids, file) = lan_export();
    let (key, blobs) = served_by(&a, &tid);
    let addr = faulty_server(key, blobs, Fault::DropMidBlob);
    b.set_transfer_lan_peers(&tid, vec![addr.to_string()])
        .unwrap();
    // The relay is cut too: what the LAN gave stays staged.
    w.relay
        .fail_next("get_blob_range", RelayError::Network("cut".into()));
    b.accept_import(&tid).unwrap();
    assert_eq!(b.transfers().unwrap()[0].state, "downloading");
    let staged = w.nodes[1]
        .dir
        .path()
        .join(format!("files/import/{tid}/part-0"));
    let have = std::fs::metadata(&staged).unwrap().len();
    let part = a
        .store
        .read(|db| db.blob_uploads("transfer", &tid))
        .unwrap()[0]
        .size;
    assert_eq!(
        have,
        part / 2,
        "half from the LAN, nothing from the relay yet"
    );
    b.sync().unwrap();
    assert_imported(&b, &ids, &file);
}

#[test]
fn wrong_bytes_from_the_lan_are_fetched_again_from_the_relay() {
    let (w, a, b, tid, ids, file) = lan_export();
    let (key, blobs) = served_by(&a, &tid);
    let addr = faulty_server(key, blobs, Fault::WrongBytes);
    b.set_transfer_lan_peers(&tid, vec![addr.to_string()])
        .unwrap();
    b.accept_import(&tid).unwrap();
    assert_imported(&b, &ids, &file);
    assert!(w.relay.count("get_blob_range") > 0);
}

#[test]
fn wrong_bytes_staged_for_a_file_do_not_make_it_unavailable() {
    let (w, a, b, tid, ids, file) = lan_export();
    // As left by an earlier attempt: the start of a file blob, not what the relay holds. The
    // file blobs follow the single index part.
    let blob = a
        .store
        .read(|db| db.blob_uploads("transfer", &tid))
        .unwrap()[1]
        .blob_id
        .clone();
    let dl = w.nodes[1].dir.path().join("files/dl");
    std::fs::create_dir_all(&dl).unwrap();
    std::fs::write(dl.join(format!("{blob}.part")), [0xAA; 1000]).unwrap();
    b.accept_import(&tid).unwrap();
    assert_imported(&b, &ids, &file);
}

#[test]
fn the_lan_server_of_a_cancelled_transfer_or_a_closed_engine_stops() {
    let (_w, a, _b, tid, _ids, _file) = lan_export();
    a.start_transfer_lan_server(&tid).unwrap();
    let port = a.lan_server_port(&tid).unwrap();
    assert!(loopback_port_is_open(port));
    a.stop_transfer_lan_server(&tid).unwrap();
    assert!(!loopback_port_is_open(port));

    a.start_transfer_lan_server(&tid).unwrap();
    let port = a.lan_server_port(&tid).unwrap();
    a.cancel_transfer(&tid).unwrap();
    assert!(!loopback_port_is_open(port));
    assert!(a.start_transfer_lan_server(&tid).is_err());

    let (_w, a, _b, tid, _ids, _file) = lan_export();
    a.start_transfer_lan_server(&tid).unwrap();
    let port = a.lan_server_port(&tid).unwrap();
    drop(a);
    assert!(!loopback_port_is_open(port));
}

#[test]
fn a_revoked_recipient_is_not_served_any_more() {
    let (_w, a, _b, tid, _ids, _file) = lan_export();
    a.start_transfer_lan_server(&tid).unwrap();
    let port = a.lan_server_port(&tid).unwrap();
    let peer = a.transfers().unwrap()[0].peer_device_id.clone();
    a.revoke_device(&peer).unwrap();
    a.sync().unwrap();
    assert_eq!(a.lan_server_port(&tid), None);
    assert!(!loopback_port_is_open(port));
    assert!(a.start_transfer_lan_server(&tid).is_err());
}

#[test]
fn lan_peers_are_addresses_of_an_incoming_transfer_only() {
    let (_w, a, b, tid, _ids, _file) = lan_export();
    for bad in [
        "",
        "host:80",
        "192.168.1.2",
        "0.0.0.0:80",
        "224.0.0.1:80",
        "10.0.0.1:0",
    ] {
        assert!(
            b.set_transfer_lan_peers(&tid, vec![bad.into()]).is_err(),
            "{bad:?}"
        );
    }
    b.set_transfer_lan_peers(&tid, (1..20).map(|i| format!("10.0.0.{i}:9")).collect())
        .unwrap();
    b.set_transfer_lan_peers(&tid, vec![]).unwrap();
    // The export side takes none, the import side serves nothing.
    assert!(a.set_transfer_lan_peers(&tid, vec![]).is_err());
    assert!(b.start_transfer_lan_server(&tid).is_err());
    assert!(b
        .set_transfer_lan_peers("00000000-0000-4000-8000-000000000000", vec![])
        .is_err());
}

#[test]
fn the_lan_shortcut_is_off_by_default() {
    let (w, _ids, _) = world_with_history();
    let tid = w.e(0).start_export(&w.nodes[1].id).unwrap();
    let row = w.e(0).store.read(|db| db.transfer(&tid)).unwrap().unwrap();
    assert!(row.history_key_sealed.is_none(), "the sender keeps no key");
    assert!(w.e(0).start_transfer_lan_server(&tid).is_err());
    assert!(w
        .e(1)
        .set_transfer_lan_peers(&tid, vec!["127.0.0.1:9".into()])
        .is_err());
}

// ---------------------------------------------------------------------------
// Data at rest, bounded sync, listeners (review of the runtime)
// ---------------------------------------------------------------------------

const MARKER: &[u8] = b"<<PIECE-JOINTE-EN-CLAIR>>";

fn marked_file(len: usize) -> Vec<u8> {
    MARKER.iter().copied().cycle().take(len).collect()
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// Files kept by the engine of `n` (database and files directory) whose bytes contain
/// `needle`. Draft sources written by a test at the root of the directory are not the
/// engine's.
fn holding(n: &Node, needle: &[u8]) -> Vec<std::path::PathBuf> {
    let mut all = Vec::new();
    walk(&n.dir.path().join("files"), &mut all);
    for f in ["tomi.db", "tomi.db-wal"] {
        all.push(n.dir.path().join(f));
    }
    all.into_iter()
        .filter(|p| std::fs::read(p).is_ok_and(|b| contains(&b, needle)))
        .collect()
}

fn local_path_of(e: &Engine, id: &str) -> Option<String> {
    match e.get_item(id).unwrap().unwrap().content {
        ItemContentView::Readable { attachments, .. } => attachments[0].local_path.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn attachments_are_never_in_clear_at_rest() {
    let w = World::new(2, 2);
    let data = marked_file(300_000);
    let outside = tempfile::tempdir().unwrap();
    let src = outside.path().join("secret.pdf");
    std::fs::write(&src, &data).unwrap();
    let mut d = text("fichier secret");
    d.secret = true;
    d.attachments.push(DraftAttachment {
        path: src.to_string_lossy().into_owned(),
        name: "secret.pdf".into(),
        mime: "application/pdf".into(),
        thumbnail: None,
    });
    let id = w.e(0).enqueue(d).unwrap();

    // Sender: only the encrypted copy, which is also the upload.
    assert!(
        holding(&w.nodes[0], MARKER).is_empty(),
        "sender, after enqueue"
    );
    let enc0 = w.e(0).store.file_path(&format!("files/{id}_0.enc"));
    assert_eq!(
        std::fs::metadata(&enc0).unwrap().len(),
        crate::encrypted_attachment_len(crate::padded_file_len(data.len() as u64))
    );
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::Sent);
    assert!(enc0.exists(), "the sender keeps its encrypted copy");
    assert!(
        holding(&w.nodes[0], MARKER).is_empty(),
        "sender, after upload"
    );

    // Receiver: downloaded and kept encrypted, decrypted on demand into the cache only.
    w.e(1).sync().unwrap();
    assert!(
        holding(&w.nodes[1], MARKER).is_empty(),
        "receiver, after sync"
    );
    assert_eq!(local_path_of(w.e(1), &id), None);
    let p = w.e(1).attachment_path(&id, 0).unwrap().unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), data);
    let cache = w.e(1).store.file_path(super::store::CACHE_DIR);
    let clear = holding(&w.nodes[1], MARKER);
    assert_eq!(clear.len(), 1, "{clear:?}");
    assert!(
        clear[0].starts_with(&cache),
        "plaintext outside the cache: {clear:?}"
    );
    let enc1 = w.e(1).store.file_path(&format!("files/{id}_0.enc"));
    assert!(enc1.exists());
    assert_eq!(
        local_path_of(w.e(1), &id).as_deref(),
        Some(p.to_string_lossy().as_ref())
    );

    // Going to the background purges the cache: no plaintext left on the disk.
    w.e(1).purge_plaintext_cache().unwrap();
    assert!(
        holding(&w.nodes[1], MARKER).is_empty(),
        "receiver, after purge"
    );
    assert_eq!(local_path_of(w.e(1), &id), None);
    // Decrypted again on demand, without the network.
    w.relay.set_offline(true);
    let again = w.e(1).attachment_path(&id, 0).unwrap().unwrap();
    assert_eq!(std::fs::read(&again).unwrap(), data);
    w.relay.set_offline(false);

    // Deleting the item erases both copies.
    w.e(1).delete_local(&id).unwrap();
    assert!(!enc1.exists());
    assert!(!again.exists());
    assert!(holding(&w.nodes[1], MARKER).is_empty());

    // A decrypted copy left by a killed process is purged at the next start.
    let own = w.e(0).attachment_path(&id, 0).unwrap().unwrap();
    assert_eq!(std::fs::read(&own).unwrap(), data);
    let _restarted = w.nodes[0].reopen(&w.relay, w.clock.clone());
    assert!(!own.exists());
    assert!(holding(&w.nodes[0], MARKER).is_empty());
}

#[test]
fn imported_files_are_kept_encrypted_and_decrypted_on_demand() {
    let (w, ids, file) = world_with_history();
    let needle = &file[1000..1100];
    w.e(0).start_export(&w.nodes[1].id).unwrap();
    // Re-encrypting for the transfer never writes the plaintext.
    assert!(holding(&w.nodes[0], needle).is_empty());
    w.e(1).sync().unwrap();
    assert_eq!(w.e(1).transfers().unwrap()[0].state, "done");
    assert!(
        holding(&w.nodes[1], needle).is_empty(),
        "plaintext at rest after the import"
    );
    assert!(w
        .e(1)
        .store
        .file_path(&format!("files/{}_0.enc", ids[2]))
        .exists());
    let p = w.e(1).attachment_path(&ids[2], 0).unwrap().unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), file);
    w.e(1).purge_plaintext_cache().unwrap();
    assert!(holding(&w.nodes[1], needle).is_empty());
}

#[test]
fn database_files_hold_no_key_and_no_title_in_clear() {
    let w = World::new(2, 2);
    let title = "Titre-zorglub-confidentiel";
    let mut d = text("corps");
    d.title = Some(title.into());
    d.url = Some("https://zorglub-url.example/x".into());
    d.secret = true;
    let id = send(&w, 0, d);
    w.e(1).sync().unwrap();
    w.e(1).pin(&id).unwrap();
    w.e(1).sync().unwrap();
    w.e(0).sync().unwrap();
    for (i, n) in w.nodes.iter().enumerate() {
        let lsk = n.engine.active().unwrap().lsk.to_bytes();
        let space = n
            .engine
            .read_crypto(|c, _| Ok(c.ring.current()?.to_bytes()))
            .unwrap();
        assert_eq!(
            (lsk.len(), space.len(), n.seed.len(), n.x.len()),
            (32, 32, 32, 32)
        );
        let needles: [(&str, &[u8]); 6] = [
            ("ed25519 seed", &n.seed),
            ("x25519 secret", &n.x),
            ("local key LSK", &lsk),
            ("space key", &space),
            ("title", title.as_bytes()),
            ("url", b"zorglub-url"),
        ];
        for f in ["tomi.db", "tomi.db-wal"] {
            let bytes = std::fs::read(n.dir.path().join(f)).unwrap_or_default();
            for (what, needle) in needles {
                assert!(
                    !contains(&bytes, needle),
                    "{what} in clear in {f} of node {i}"
                );
            }
        }
    }
}

#[test]
fn unknown_payload_fields_survive_reception_local_storage_and_export() {
    let w = World::new(3, 2);
    w.e(0).sync().unwrap();
    w.e(1).sync().unwrap();
    // An item written by a newer device: an additive field this build does not know.
    let id = crate::new_item_id().unwrap();
    let known = Item {
        id: id.clone(),
        source_device: w.nodes[0].id.clone(),
        created_at_ms: T0,
        expires_at_ms: None,
        read_policy: ReadPolicy::UntilExpiry,
        secret: false,
        title: Some("du futur".into()),
        text: None,
        url: None,
        attachments: vec![],
        raw_payload: None,
    };
    let mut json: serde_json::Value = serde_json::from_slice(&known.to_json().unwrap()).unwrap();
    json["champ_du_futur"] = serde_json::json!({ "niveau": 2, "liste": [1, 2] });
    let item = Item::from_json_unchecked_id(&serde_json::to_vec(&json).unwrap()).unwrap();
    let envelope = w
        .e(0)
        .read_crypto(|c, _| crate::envelope::seal_item(&item, c.ring.current()?))
        .unwrap();
    w.e(0).ensure_session().unwrap();
    w.e(0)
        .transport
        .post_item(&PostItem {
            item_id: id.clone(),
            expires_at_ms: T0 + 86_400_000,
            key_epoch: 1,
            envelope,
            blob_ids: vec![],
        })
        .unwrap();
    let stored = |e: &Engine| -> Vec<u8> {
        let row = e.store.read(|db| db.item(&id)).unwrap().unwrap();
        let item = e
            .active()
            .unwrap()
            .lsk
            .open_item(row.sealed.as_ref().unwrap(), &id)
            .unwrap();
        item.raw_payload.unwrap().as_bytes().to_vec()
    };
    // B receives it and re-seals it under its local key: the field is kept.
    w.e(1).sync().unwrap();
    assert!(contains(&stored(w.e(1)), b"champ_du_futur"));
    // C joins; B exports its history to C: the field crosses the transfer as well.
    w.join(2);
    w.e(1).start_export(&w.nodes[2].id).unwrap();
    w.e(2).sync().unwrap();
    assert_eq!(
        w.e(2).get_item(&id).unwrap().unwrap().origin,
        ItemOrigin::Imported
    );
    let on_c: serde_json::Value = serde_json::from_slice(&stored(w.e(2))).unwrap();
    assert_eq!(on_c["champ_du_futur"]["niveau"], 2);
    assert_eq!(on_c["champ_du_futur"]["liste"], serde_json::json!([1, 2]));
}

#[test]
fn sync_terminates_on_an_unresolvable_stale_key_epoch() {
    use super::outbox::MAX_STALE_ATTEMPTS;
    let w = World::new(2, 2);
    w.e(0).sync().unwrap();
    // B's item reaches A before things go wrong: A's ack for it must still leave.
    let other = send(&w, 1, text("avant la panne"));
    // The relay now wants an epoch no rotation leads to (refused rotation, unknown
    // issuer, buggy relay).
    w.relay.with(|s| s.key_epoch = 7);
    let id = w.e(0).enqueue(text("jamais accepte")).unwrap();
    let (posts, acks) = (w.relay.count("post_item"), w.relay.count("ack_item"));
    let r = w.e(0).sync().unwrap();
    assert!(!r.offline);
    let tried = w.relay.count("post_item") - posts;
    assert_eq!(
        tried, 2,
        "one attempt, one catch-up sync, one retry: then wait"
    );
    assert!(
        w.relay.count("ack_item") > acks,
        "the other operations go on"
    );
    assert!(w.e(0).get_item(&other).unwrap().is_some());
    let op = w
        .e(0)
        .store
        .read(|db| db.ops_for_item(&id))
        .unwrap()
        .remove(0);
    assert_eq!(op.stale_attempts, 2);
    assert!(
        op.next_attempt_at_ms > w.clock_now(),
        "deferred with a backoff"
    );
    // dispatch returns as well (it calls sync).
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::RetryLater);
    // Not due yet: a new sync does not hammer the relay.
    let posts = w.relay.count("post_item");
    w.e(0).sync().unwrap();
    assert_eq!(w.relay.count("post_item"), posts);
    // Past the threshold the operation is given up: failed, and nothing else blocked.
    for _ in 0..MAX_STALE_ATTEMPTS {
        w.clock.advance(600_000);
        w.e(0).sync().unwrap();
    }
    assert_eq!(
        w.e(0).get_item(&id).unwrap().unwrap().send_status,
        Some(SendStatus::Failed)
    );
    assert!(w
        .e(0)
        .store
        .read(|db| db.ops_for_item(&id))
        .unwrap()
        .is_empty());
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::Failed);
    let posts = w.relay.count("post_item");
    w.clock.advance(600_000);
    assert_eq!(w.e(0).sync().unwrap().outbox_pending, 0);
    assert_eq!(w.relay.count("post_item"), posts);
}

#[test]
fn a_newer_local_pin_is_not_overwritten_by_an_older_import() {
    let w = World::new(2, 2);
    let id = send(&w, 0, text("epingle"));
    w.e(1).sync().unwrap();
    w.e(0).pin(&id).unwrap();
    w.e(0).sync().unwrap();
    w.e(1).sync().unwrap();
    assert!(w.e(1).get_item(&id).unwrap().unwrap().pinned);
    // Later, B unpins; A has not seen it when it exports its (older) state to B.
    w.clock.advance(10_000);
    w.e(1).unpin(&id).unwrap();
    w.e(0).start_export(&w.nodes[1].id).unwrap();
    assert!(w.e(0).get_item(&id).unwrap().unwrap().pinned);
    w.e(1).sync().unwrap();
    assert_eq!(w.e(1).transfers().unwrap()[0].state, "done");
    let v = w.e(1).get_item(&id).unwrap().unwrap();
    assert!(
        !v.pinned,
        "the newer local decision wins over the imported one"
    );
    assert_eq!(v.pinned_at_ms, None);
    // And A converges to it through the log.
    w.e(0).sync().unwrap();
    assert!(!w.e(0).get_item(&id).unwrap().unwrap().pinned);
}

#[test]
fn a_replayed_auth_challenge_is_refused_by_the_double() {
    let w = World::new(1, 1);
    let t = w.relay.transport();
    let n = &w.nodes[0];
    let c = t.auth_challenge(&n.id).unwrap();
    let req = SessionRequest {
        device_id: n.id.clone(),
        signature: n.keys().sign_relay_auth(&w.space_id, &c.challenge).unwrap(),
        challenge: c.challenge,
        client: ClientInfo {
            format_min: crate::FORMAT_MIN,
            format_max: crate::FORMAT_MAX,
            app_version: "0.1.0".into(),
            platform: "cli".into(),
        },
    };
    assert!(t.auth_session(&req).is_ok());
    let replay = t.auth_session(&req).unwrap_err();
    assert!(
        matches!(&replay, RelayError::Api(p) if p.status == 401 && p.code == "unauthorized"),
        "{replay:?}"
    );
}

#[test]
fn a_failing_or_reentrant_listener_neither_poisons_nor_deadlocks_the_engine() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    let w = World::new(2, 2);
    let e = w.nodes[0].engine.clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let under_lock = Arc::new(AtomicBool::new(false));
    let weak = Arc::downgrade(&e);
    let (c, u) = (calls.clone(), under_lock.clone());
    e.subscribe(Arc::new(move || {
        c.fetch_add(1, Ordering::SeqCst);
        if let Some(e) = weak.upgrade() {
            // Only this thread uses the engine: a busy lock means it is held right here.
            let held = e.dispatch_lock.try_lock().is_err()
                || e.transfer_lock.try_lock().is_err()
                || e.sync_lock.try_lock().is_err()
                || e.inner.try_lock().is_err()
                || e.flags.try_lock().is_err();
            if held {
                u.store(true, Ordering::SeqCst);
            }
            // Re-entering the engine from the callback is safe.
            let _ = e.list_items();
        }
        // Like an exception thrown by the app's callback.
        panic!("listener failure (expected by this test)");
    }));
    let id = e.enqueue(text("malgre le listener")).unwrap();
    assert_eq!(e.dispatch(&id).unwrap(), DispatchOutcome::Sent);
    let id2 = e.enqueue(text("annule")).unwrap();
    assert!(e.cancel_if_queued(&id2).unwrap());
    e.delete_everywhere(&id).unwrap();
    assert!(!e.sync().unwrap().offline);
    assert!(calls.load(Ordering::SeqCst) >= 5);
    assert!(
        !under_lock.load(Ordering::SeqCst),
        "a listener ran under an engine lock"
    );
    // Nothing is poisoned: the engine keeps working.
    let id3 = e.enqueue(text("encore")).unwrap();
    assert_eq!(e.dispatch(&id3).unwrap(), DispatchOutcome::Sent);
    e.delete_local(&id3).unwrap();
}

#[test]
fn an_imported_unread_item_is_read_on_every_device_once_read_on_one() {
    let w = World::new(3, 2);
    w.e(0).sync().unwrap();
    let id = send(&w, 1, text("pas encore lu"));
    w.e(0).sync().unwrap();
    assert!(!w.e(0).get_item(&id).unwrap().unwrap().read);
    w.join(2);
    w.e(0).start_export(&w.nodes[2].id).unwrap();
    w.e(2).sync().unwrap();
    let v = w.e(2).get_item(&id).unwrap().unwrap();
    assert_eq!(v.origin, ItemOrigin::Imported);
    assert!(!v.read, "still unread on the exporting device");
    let acks = w.relay.count("ack_item");
    w.e(2).mark_read(&id).unwrap();
    assert!(w.e(2).get_item(&id).unwrap().unwrap().read);
    w.e(2).sync().unwrap();
    // The relay never held the item for this device: no receipt, no ack, no release
    // (`api-v1.md` §7.8). The decision is an item state, which needs none of them.
    assert_eq!(w.relay.count("ack_item"), acks, "no ack, no release");
    assert!(w.e(2).store.read(|db| db.pending_ops()).unwrap().is_empty());
    w.e(0).sync().unwrap();
    assert!(w.e(0).get_item(&id).unwrap().unwrap().read);
}

#[test]
fn the_key_epoch_of_an_item_comes_from_its_envelope_not_from_the_relay() {
    let w = World::new(2, 2);
    w.e(0).sync().unwrap();
    w.e(1).sync().unwrap();
    let id = crate::new_item_id().unwrap();
    let item = Item {
        id: id.clone(),
        source_device: w.nodes[0].id.clone(),
        created_at_ms: T0,
        expires_at_ms: None,
        read_policy: ReadPolicy::UntilExpiry,
        secret: false,
        title: Some("epoque".into()),
        text: None,
        url: None,
        attachments: vec![],
        raw_payload: None,
    };
    let envelope = w
        .e(0)
        .read_crypto(|c, _| crate::envelope::seal_item(&item, c.ring.current()?))
        .unwrap();
    // A lying relay announces another epoch for it.
    let sender = w.nodes[0].id.clone();
    w.relay.with(|s| {
        s.push(
            EventData::Item {
                item_id: id.clone(),
                sender_device_id: sender,
                created_at_ms: T0,
                expires_at_ms: T0 + 86_400_000,
                key_epoch: 42,
                envelope,
                blobs: vec![],
                ring: false,
            },
            None,
        );
    });
    w.e(1).sync().unwrap();
    let row = w.e(1).store.read(|db| db.item(&id)).unwrap().unwrap();
    assert_eq!(row.key_epoch, 1);
    assert_eq!(row.status, super::store::ItemStatus::Readable);
}

#[test]
fn an_upload_that_does_not_advance_is_retried_later_not_looped() {
    let w = World::new(2, 2);
    let src = w.nodes[0].dir.path().join("f.bin");
    std::fs::write(&src, vec![3u8; 50_000]).unwrap();
    let mut d = text("bloque");
    d.attachments.push(DraftAttachment {
        path: src.to_string_lossy().into_owned(),
        name: "f.bin".into(),
        mime: "application/octet-stream".into(),
        thumbnail: None,
    });
    let id = w.e(0).enqueue(d).unwrap();
    w.relay.with(|s| s.stall_uploads = true);
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::RetryLater);
    assert_eq!(w.relay.count("put_blob_part"), 1);
    w.relay.with(|s| s.stall_uploads = false);
    w.clock.advance(600_000);
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::Sent);
    w.e(1).sync().unwrap();
    let p = w.e(1).attachment_path(&id, 0).unwrap().unwrap();
    assert_eq!(std::fs::read(p).unwrap(), vec![3u8; 50_000]);
}

#[test]
fn plaintext_files_of_an_older_build_are_erased_at_start_and_fetched_again() {
    let w = World::new(2, 2);
    let data = marked_file(40_000);
    let src = w.nodes[0].dir.path().join("ancien.bin");
    std::fs::write(&src, &data).unwrap();
    let mut d = text("ancien format");
    d.attachments.push(DraftAttachment {
        path: src.to_string_lossy().into_owned(),
        name: "ancien.bin".into(),
        mime: "application/octet-stream".into(),
        thumbnail: None,
    });
    let id = send(&w, 0, d);
    w.e(1).sync().unwrap();
    // What an older build left: the decrypted file at rest, marked done.
    let legacy = format!("files/{id}_0");
    std::fs::write(w.e(1).store.file_path(&legacy), &data).unwrap();
    w.e(1)
        .store
        .tx(|db| {
            let f = db.files(&id)?.remove(0);
            db.put_file(&super::store::FileRow {
                state: super::store::FileState::Done,
                path: Some(legacy.clone()),
                ..f
            })
        })
        .unwrap();
    let b = w.nodes[1].reopen(&w.relay, w.clock.clone());
    assert!(holding(&w.nodes[1], MARKER).is_empty());
    let f = b.store.read(|db| db.files(&id)).unwrap().remove(0);
    assert_eq!(f.state, super::store::FileState::Remote);
    let p = b.attachment_path(&id, 0).unwrap().unwrap();
    assert_eq!(std::fs::read(p).unwrap(), data);
}

// ---------------------------------------------------------------------------
// Leaving the space and deleting it (spec/api-v1.md §7.9)
// ---------------------------------------------------------------------------

use super::store::WipeGuard;
use super::{DepartureKind as K, DepartureOutcome as O, PendingReason as P, RefusalReason as R};

const MIN: i64 = 60_000;

fn leave_state(e: &Engine) -> Option<Vec<u8>> {
    e.store.read(|db| db.meta_get("leave_state")).unwrap()
}

fn requested(e: &Engine) -> bool {
    leave_state(e).as_deref() == Some(b"requested".as_slice())
}

fn deleting(e: &Engine) -> bool {
    leave_state(e).as_deref() == Some(b"deleting".as_slice())
}

fn stored_deletion_id(e: &Engine) -> Option<Vec<u8>> {
    e.store.read(|db| db.meta_get("deletion_id")).unwrap()
}

/// Every table is empty (`sync_state` keeps its single row), and so is `meta`.
fn assert_erased(e: &Engine) {
    for (name, count) in e.store.row_counts() {
        let want = i64::from(name == "sync_state");
        assert_eq!(count, want, "table {name}");
    }
}

/// Nothing was erased: provisioned, the items, the device keys and the space keys are there.
fn assert_intact(e: &Engine, items: usize) {
    assert!(e.is_provisioned());
    assert_eq!(e.list_items().unwrap().len(), items);
    assert!(e
        .store
        .read(|db| db.raw_secret_record("device_keys"))
        .unwrap()
        .is_some());
    assert!(e
        .store
        .row_counts()
        .iter()
        .any(|(n, c)| n == "space_keys" && *c > 0));
}

fn assert_files_dirs_empty(n: &Node) {
    for sub in ["files", "files/cache", "outbox", "dl", "export", "import"] {
        let dir = n.dir.path().join("files").join(sub);
        assert!(dir.is_dir(), "{sub} is recreated");
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            usize::from(sub == "files")
        );
    }
}

fn departures(w: &World) -> Vec<(String, String)> {
    w.relay
        .events()
        .into_iter()
        .filter_map(|ev| match ev.data {
            EventData::DeviceRevoked { device_id, via } => Some((device_id, via)),
            _ => None,
        })
        .collect()
}

fn problem(status: u16, code: &str) -> RelayError {
    RelayError::api(status, code)
}

/// Writes a departure marker, as a stop right after the gesture would leave it.
fn write_marker(e: &Engine, marker: &[u8], since: Option<i64>) {
    e.store
        .tx(|db| {
            db.meta_set("leave_state", marker)?;
            if let Some(t) = since {
                db.meta_set("departure_since", t.to_string().as_bytes())?;
            }
            Ok(())
        })
        .unwrap();
}

/// Two members; device 1 holds one item.
fn pair_with_item() -> World {
    let w = World::new(2, 2);
    w.e(0).sync().unwrap();
    send(&w, 0, text("a garder"));
    w.e(1).sync().unwrap();
    w
}

/// The only member, holding one item, after "Sign out" was refused (`last_device`).
fn alone_after_last_device() -> World {
    let w = World::new(1, 1);
    send(&w, 0, text("seul exemplaire"));
    assert_eq!(w.e(0).leave_space().unwrap(), O::Refused(R::LastDevice));
    assert_eq!(leave_state(w.e(0)), None);
    w
}

/// `b` for the identity the engine holds now (what an answer of the relay does).
fn mark_blocked(e: &Engine, b: Blocked) {
    let live = e.active().unwrap();
    e.set_blocked(&live, b);
}

/// "Not found" for the identity the engine holds now.
fn mark_not_found(e: &Engine) {
    let live = e.active().unwrap();
    e.set_not_found(&live);
}

fn refused_input(r: crate::Result<()>) -> bool {
    matches!(r, Err(crate::CoreError::InvalidInput { .. }))
}

#[test]
fn leaving_revokes_this_device_and_erases_everything_local() {
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    let text_id = send(&w, 0, text("avant le depart"));
    let mut secret = text("mot de passe");
    secret.secret = true;
    send(&w, 0, secret);
    let src = w.nodes[0].dir.path().join("piece.bin");
    std::fs::write(&src, marked_file(50_000)).unwrap();
    let mut with_file = text("avec fichier");
    with_file.attachments.push(DraftAttachment {
        path: src.to_string_lossy().into_owned(),
        name: "piece.bin".into(),
        mime: "application/octet-stream".into(),
        thumbnail: None,
    });
    let file_id = send(&w, 0, with_file);
    w.e(0).pin(&text_id).unwrap();
    w.e(0).sync().unwrap();
    for i in 1..3 {
        w.e(i).sync().unwrap();
    }
    assert_eq!(w.e(2).list_items().unwrap().len(), 3);
    // The decrypted copy of an attachment is in the cache.
    let cached = w.e(2).attachment_path(&file_id, 0).unwrap().unwrap();
    assert!(cached.exists());
    assert!(!holding(&w.nodes[2], &marked_file(50_000)[..1000]).is_empty());

    assert_eq!(w.e(2).leave_space().unwrap(), O::Erased);

    assert_eq!(w.relay.count("leave_space"), 1);
    assert_eq!(
        departures(&w),
        vec![(w.nodes[2].id.clone(), "self".to_owned())]
    );
    assert!(!w.e(2).is_provisioned());
    assert!(w.e(2).list_items().is_err());
    assert!(!cached.exists());
    assert_erased(w.e(2));
    assert_eq!(leave_state(w.e(2)), None);
    assert!(w.e(2).departure().is_none());
    assert_files_dirs_empty(&w.nodes[2]);
    assert!(holding(&w.nodes[2], &marked_file(50_000)[..1000]).is_empty());
    // The others keep everything and see the departure.
    w.e(0).sync().unwrap();
    assert_eq!(w.e(0).list_items().unwrap().len(), 3);
    let left = w
        .e(0)
        .list_devices()
        .unwrap()
        .into_iter()
        .find(|d| d.id == w.nodes[2].id)
        .unwrap();
    assert_eq!(left.state, DeviceState::RevokedByRelay);

    // After a restart: not provisioned, nothing pending, nothing to settle.
    let again = w.nodes[2].reopen(&w.relay, w.clock.clone());
    assert!(!again.is_provisioned());
    assert!(!again.has_pending_pairing().unwrap());
    assert_eq!(again.continue_departure().unwrap(), O::NothingPending);
    assert_erased(&again);
}

// --- T1: the fresh session --------------------------------------------------

#[test]
fn t1_an_open_session_goes_on_to_the_request() {
    let w = pair_with_item();
    let sessions = w.relay.count("auth_session");
    assert_eq!(w.e(1).leave_space().unwrap(), O::Erased);
    assert_eq!(
        w.relay.count("auth_session"),
        sessions + 1,
        "always a fresh session, even with one in memory"
    );
    assert_eq!(w.relay.count("leave_space"), 1);
    assert_erased(w.e(1));
    assert!(!w.e(1).can_erase_without_proof());
}

#[test]
fn t1_revoked_at_the_fresh_session_erases_and_the_kept_state_is_asked_again() {
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    send(&w, 0, text("avant la revocation"));
    w.e(2).sync().unwrap();
    w.e(0).revoke_device(&w.nodes[2].id).unwrap();
    assert!(w.e(2).sync().is_err());
    assert_eq!(w.e(2).blocked(), Some(Blocked::Revoked));
    // Revoked by someone else: the data are still there.
    assert_intact(w.e(2), 1);
    let sessions = w.relay.count("auth_session");

    assert_eq!(w.e(2).leave_space().unwrap(), O::Erased);

    assert!(
        w.relay.count("auth_session") > sessions,
        "the persisted revocation was asked again"
    );
    assert_eq!(w.relay.count("leave_space"), 0);
    assert_erased(w.e(2));
    assert_files_dirs_empty(&w.nodes[2]);
}

#[test]
fn a_persisted_revocation_that_the_relay_denies_goes_on_with_the_request() {
    let w = pair_with_item();
    // A wrong local state: the relay still counts this device as a member.
    mark_blocked(w.e(1), Blocked::Revoked);
    let again = w.nodes[1].reopen(&w.relay, w.clock.clone());
    assert_eq!(again.blocked(), Some(Blocked::Revoked));
    assert_eq!(again.leave_space().unwrap(), O::Erased);
    assert_eq!(w.relay.count("leave_space"), 1, "DELETE /v1/me was sent");
    assert_eq!(
        departures(&w),
        vec![(w.nodes[1].id.clone(), "self".to_owned())]
    );
    assert_erased(&again);
}

#[test]
fn t1_unauthorized_twice_keeps_the_departure_pending_as_not_found() {
    let w = pair_with_item();
    w.relay.forget_device(&w.nodes[1].id);
    let sessions = w.relay.count("auth_session");
    assert_eq!(w.e(1).leave_space().unwrap(), O::Pending(P::NotFound));
    assert_eq!(
        w.relay.count("auth_session"),
        sessions + 2,
        "a second fresh challenge"
    );
    assert_eq!(w.relay.count("leave_space"), 0);
    assert!(requested(w.e(1)), "never dropped in silence on a 401");
    assert_intact(w.e(1), 1);
    assert!(w.e(1).can_erase_without_proof());
    assert_eq!(w.e(1).space_status(), SpaceStatus::NotFound);
}

#[test]
fn t1_space_not_initialized_keeps_the_departure_pending_as_not_found() {
    let w = pair_with_item();
    w.relay.uninitialize();
    assert_eq!(w.e(1).leave_space().unwrap(), O::Pending(P::NotFound));
    assert!(requested(w.e(1)));
    assert_intact(w.e(1), 1);
    assert!(w.e(1).can_erase_without_proof());
    assert_eq!(
        w.e(1).store.read(|db| db.meta_get("blocked")).unwrap(),
        None,
        "never persisted"
    );
}

#[test]
fn t1_update_required_refuses_and_drops_the_marker() {
    for (status, code) in [
        (409, "update_required"),
        (409, "format_unsupported"),
        (410, "update_required"),
    ] {
        let w = pair_with_item();
        w.relay.fail_next("auth_session", problem(status, code));
        assert_eq!(
            w.e(1).leave_space().unwrap(),
            O::Refused(R::UpdateRequired),
            "{status} {code}"
        );
        assert_eq!(leave_state(w.e(1)), None);
        assert_intact(w.e(1), 1);
        assert!(!w.e(1).can_erase_without_proof());
        assert_eq!(w.relay.count("leave_space"), 0);
    }
}

#[test]
fn t1_server_errors_keep_the_departure_pending() {
    for (method, status, code) in [
        ("auth_session", 503, "unavailable"),
        ("auth_session", 500, "internal"),
        ("auth_challenge", 502, "bad_gateway"),
        ("auth_session", 429, "rate_limited"),
    ] {
        let w = pair_with_item();
        w.relay.fail_next(method, problem(status, code));
        assert_eq!(
            w.e(1).leave_space().unwrap(),
            O::Pending(P::Server),
            "{status}"
        );
        assert!(requested(w.e(1)));
        assert_intact(w.e(1), 1);
        assert!(!w.e(1).can_erase_without_proof());
        assert_eq!(w.relay.count("leave_space"), 0);
    }
}

#[test]
fn t1_network_errors_keep_the_departure_pending_and_visible() {
    let w = pair_with_item();
    w.relay.set_offline(true);
    assert_eq!(w.e(1).leave_space().unwrap(), O::Pending(P::Network));
    assert!(requested(w.e(1)));
    assert_intact(w.e(1), 1);
    assert!(!w.e(1).can_erase_without_proof());
    let view = w.e(1).departure().unwrap();
    assert_eq!(
        (view.kind, view.wiping, view.since_ms, view.last),
        (K::Leave, false, Some(T0), Some(P::Network))
    );
}

#[test]
fn t1_another_4xx_refuses_and_drops_the_marker() {
    let w = pair_with_item();
    w.relay
        .fail_next("auth_session", problem(400, "invalid_request"));
    assert_eq!(w.e(1).leave_space().unwrap(), O::Refused(R::Unexpected));
    assert_eq!(leave_state(w.e(1)), None);
    assert_intact(w.e(1), 1);
    assert!(!w.e(1).can_erase_without_proof());
}

// --- T2: DELETE /v1/me --------------------------------------------------------

#[test]
fn t2_ok_with_seq_erases() {
    let w = pair_with_item();
    assert_eq!(w.e(1).leave_space().unwrap(), O::Erased);
    assert_eq!(
        departures(&w),
        vec![(w.nodes[1].id.clone(), "self".to_owned())]
    );
    assert_erased(w.e(1));
    assert_eq!(leave_state(w.e(1)), None);
}

#[test]
fn t2_an_answer_without_seq_proves_nothing() {
    let w = pair_with_item();
    // What the HTTP transport makes of a `2xx` without an integer `seq` (see http.rs).
    w.relay.fail_next(
        "leave_space",
        RelayError::Network("unexpected answer: leave without seq".into()),
    );
    assert_eq!(w.e(1).leave_space().unwrap(), O::Pending(P::Network));
    assert!(requested(w.e(1)));
    assert_intact(w.e(1), 1);
    assert!(!w.e(1).can_erase_without_proof());
}

#[test]
fn t2_revoked_erases() {
    let w = pair_with_item();
    w.relay.fail_next("leave_space", problem(403, "revoked"));
    assert_eq!(w.e(1).leave_space().unwrap(), O::Erased);
    assert_erased(w.e(1));
}

#[test]
fn t2_last_device_refuses_and_keeps_everything() {
    let w = alone_after_last_device();
    assert_intact(w.e(0), 1);
    assert_eq!(w.e(0).blocked(), None);
    assert!(!w.e(0).can_erase_without_proof());
    assert!(departures(&w).is_empty());
    assert!(w.e(0).departure().is_none());
}

#[test]
fn t2_unauthorized_after_a_renewal_or_space_not_initialized_is_not_found() {
    let w = pair_with_item();
    w.relay
        .fail_next("leave_space", problem(401, "unauthorized"));
    w.relay
        .fail_next("leave_space", problem(401, "unauthorized"));
    let sessions = w.relay.count("auth_session");
    assert_eq!(w.e(1).leave_space().unwrap(), O::Pending(P::NotFound));
    assert_eq!(
        w.relay.count("auth_session"),
        sessions + 2,
        "the fresh session, then one renewal"
    );
    assert_eq!(w.relay.count("leave_space"), 2);
    assert!(requested(w.e(1)));
    assert_intact(w.e(1), 1);
    assert!(w.e(1).can_erase_without_proof());

    let w = pair_with_item();
    w.relay
        .fail_next("leave_space", problem(409, "space_not_initialized"));
    assert_eq!(w.e(1).leave_space().unwrap(), O::Pending(P::NotFound));
    assert!(requested(w.e(1)));
    assert_intact(w.e(1), 1);
    assert!(w.e(1).can_erase_without_proof());

    // A single `401` is renewed and the request goes through.
    let w = pair_with_item();
    w.relay
        .fail_next("leave_space", problem(401, "session_expired"));
    assert_eq!(w.e(1).leave_space().unwrap(), O::Erased);
}

#[test]
fn t2_update_required_refuses() {
    let w = pair_with_item();
    for code in ["update_required", "format_unsupported"] {
        w.relay.fail_next("leave_space", problem(409, code));
        assert_eq!(
            w.e(1).leave_space().unwrap(),
            O::Refused(R::UpdateRequired),
            "{code}"
        );
        assert_eq!(leave_state(w.e(1)), None);
        assert_intact(w.e(1), 1);
        assert!(!w.e(1).can_erase_without_proof());
    }
}

#[test]
fn t2_server_errors_keep_the_departure_pending() {
    let w = pair_with_item();
    for (status, code) in [
        (503, "unavailable"),
        (500, "internal"),
        (429, "rate_limited"),
    ] {
        w.relay.fail_next("leave_space", problem(status, code));
        assert_eq!(
            w.e(1).leave_space().unwrap(),
            O::Pending(P::Server),
            "{status}"
        );
        assert!(requested(w.e(1)));
        assert_intact(w.e(1), 1);
        assert!(!w.e(1).can_erase_without_proof());
    }
    assert!(departures(&w).is_empty());
}

#[test]
fn t2_a_lost_answer_keeps_the_departure_pending() {
    let w = pair_with_item();
    w.relay.lose_next_response("leave_space");
    assert_eq!(w.e(1).leave_space().unwrap(), O::Pending(P::Network));
    assert_eq!(departures(&w).len(), 1, "the relay did process it");
    assert!(requested(w.e(1)));
    assert_intact(w.e(1), 1);
    assert!(!w.e(1).can_erase_without_proof());
}

#[test]
fn t2_another_4xx_refuses_and_drops_the_marker() {
    let w = pair_with_item();
    for (status, code) in [
        (400, "invalid_request"),
        (404, "not_found"),
        (422, "validation_failed"),
    ] {
        w.relay.fail_next("leave_space", problem(status, code));
        assert_eq!(
            w.e(1).leave_space().unwrap(),
            O::Refused(R::Unexpected),
            "{status}"
        );
        assert_eq!(leave_state(w.e(1)), None);
        assert_intact(w.e(1), 1);
        assert!(!w.e(1).can_erase_without_proof());
    }
    assert!(departures(&w).is_empty());
}

// --- T3: DELETE /v1/space -----------------------------------------------------

#[test]
fn t3_space_deleted_erases_and_leaves_a_receipt() {
    let w = alone_after_last_device();
    assert_eq!(w.e(0).delete_space().unwrap(), O::Erased);
    assert!(w.relay.with(|s| s.space_deleted));
    assert!(w.relay.only_receipt().is_some());
    assert_eq!(w.relay.count("delete_space"), 1);
    assert_erased(w.e(0));
    assert_files_dirs_empty(&w.nodes[0]);
    assert_eq!(leave_state(w.e(0)), None);
}

#[test]
fn t3_an_answer_without_the_boolean_proves_nothing() {
    let w = alone_after_last_device();
    w.relay.fail_next(
        "delete_space",
        RelayError::Network("unexpected answer: delete without space_deleted".into()),
    );
    assert_eq!(w.e(0).delete_space().unwrap(), O::Pending(P::Network));
    assert!(deleting(w.e(0)));
    assert_intact(w.e(0), 1);
    assert!(!w.e(0).can_erase_without_proof());
    assert!(stored_deletion_id(w.e(0)).is_some_and(|id| id.len() == 32));
}

#[test]
fn t3_revoked_erases() {
    let w = alone_after_last_device();
    w.relay.fail_next("delete_space", problem(403, "revoked"));
    assert_eq!(w.e(0).delete_space().unwrap(), O::Erased);
    assert_erased(w.e(0));
}

#[test]
fn t3_not_last_device_goes_back_to_an_ordinary_departure() {
    let w = pair_with_item();
    assert_eq!(w.e(1).delete_space().unwrap(), O::Erased);
    assert_eq!(w.relay.count("delete_space"), 1);
    assert_eq!(w.relay.count("leave_space"), 1);
    assert_eq!(
        departures(&w),
        vec![(w.nodes[1].id.clone(), "self".to_owned())]
    );
    assert!(!w.relay.with(|s| s.space_deleted));
    assert_erased(w.e(1));

    // The other member left meanwhile: `last_device`, the interface asks again.
    let w = pair_with_item();
    w.relay
        .fail_next("leave_space", problem(409, "last_device"));
    assert_eq!(w.e(1).delete_space().unwrap(), O::Refused(R::LastDevice));
    assert_eq!(leave_state(w.e(1)), None);
    assert_intact(w.e(1), 1);
}

#[test]
fn t3_unauthorized_or_space_not_initialized_asks_the_receipt_again() {
    // No receipt: "not found", D4 offered.
    let w = alone_after_last_device();
    w.relay
        .fail_next("delete_space", problem(409, "space_not_initialized"));
    assert_eq!(w.e(0).delete_space().unwrap(), O::Pending(P::NotFound));
    assert_eq!(
        w.relay.count("space_deletion_receipt"),
        2,
        "before and after"
    );
    assert!(deleting(w.e(0)));
    assert_intact(w.e(0), 1);
    assert!(w.e(0).can_erase_without_proof());

    let w = alone_after_last_device();
    w.relay
        .fail_next("delete_space", problem(401, "unauthorized"));
    w.relay
        .fail_next("delete_space", problem(401, "unauthorized"));
    assert_eq!(w.e(0).delete_space().unwrap(), O::Pending(P::NotFound));
    assert_eq!(w.relay.count("space_deletion_receipt"), 2);
    assert!(deleting(w.e(0)));
    assert_intact(w.e(0), 1);
    assert!(w.e(0).can_erase_without_proof());

    // A receipt by then: proven.
    let w = alone_after_last_device();
    let (relay, e) = (w.relay.clone(), w.nodes[0].engine.clone());
    w.relay
        .fail_next("delete_space", problem(409, "space_not_initialized"));
    w.relay.during_next("delete_space", move || {
        let id: [u8; 32] = stored_deletion_id(&e).unwrap().try_into().unwrap();
        relay.add_receipt(id);
    });
    assert_eq!(w.e(0).delete_space().unwrap(), O::Erased);
    assert_erased(w.e(0));
}

#[test]
fn t3_a_relay_without_the_route_is_too_old() {
    let w = alone_after_last_device();
    for (status, code) in [(404, "not_found"), (405, "method_not_allowed")] {
        w.relay.fail_next("delete_space", problem(status, code));
        assert_eq!(
            w.e(0).delete_space().unwrap(),
            O::Refused(R::RelayTooOld),
            "{status}"
        );
        assert_eq!(leave_state(w.e(0)), None);
        assert_intact(w.e(0), 1);
        assert!(w.e(0).can_erase_without_proof());
    }
}

#[test]
fn t3_update_required_refuses() {
    let w = alone_after_last_device();
    for code in ["update_required", "format_unsupported"] {
        w.relay.fail_next("delete_space", problem(409, code));
        assert_eq!(
            w.e(0).delete_space().unwrap(),
            O::Refused(R::UpdateRequired),
            "{code}"
        );
        assert_eq!(leave_state(w.e(0)), None);
        assert_intact(w.e(0), 1);
        assert!(!w.e(0).can_erase_without_proof());
    }
}

#[test]
fn t3_server_errors_keep_the_departure_pending() {
    let w = alone_after_last_device();
    for (status, code) in [
        (500, "internal"),
        (503, "unavailable"),
        (502, "bad_gateway"),
        (429, "rate_limited"),
    ] {
        w.relay.fail_next("delete_space", problem(status, code));
        assert_eq!(
            w.e(0).delete_space().unwrap(),
            O::Pending(P::Server),
            "{status}"
        );
        assert!(deleting(w.e(0)));
        assert_intact(w.e(0), 1);
        assert!(!w.e(0).can_erase_without_proof());
    }
}

#[test]
fn t3_network_errors_keep_the_departure_pending() {
    let w = alone_after_last_device();
    w.relay
        .fail_next("delete_space", RelayError::Network("timeout".into()));
    assert_eq!(w.e(0).delete_space().unwrap(), O::Pending(P::Network));
    assert!(deleting(w.e(0)));
    assert_intact(w.e(0), 1);
    assert!(!w.e(0).can_erase_without_proof());
    assert!(!w.relay.with(|s| s.space_deleted));
}

#[test]
fn t3_another_4xx_refuses() {
    let w = alone_after_last_device();
    for (status, code) in [
        (400, "invalid_request"),
        (415, "unsupported_media_type"),
        (422, "validation_failed"),
    ] {
        w.relay.fail_next("delete_space", problem(status, code));
        assert_eq!(
            w.e(0).delete_space().unwrap(),
            O::Refused(R::Unexpected),
            "{status}"
        );
        assert_eq!(leave_state(w.e(0)), None);
        assert_intact(w.e(0), 1);
        assert!(!w.e(0).can_erase_without_proof());
    }
}

// --- T4: the receipt ------------------------------------------------------------

#[test]
fn t4_a_receipt_proves_a_deletion_whose_answer_was_lost() {
    let w = alone_after_last_device();
    w.relay.lose_next_response("delete_space");
    assert_eq!(w.e(0).delete_space().unwrap(), O::Pending(P::Network));
    assert!(w.relay.with(|s| s.space_deleted), "the relay did delete it");
    assert_intact(w.e(0), 1);
    assert!(!w.e(0).can_erase_without_proof());
    let id: [u8; 32] = stored_deletion_id(w.e(0)).unwrap().try_into().unwrap();
    assert!(w.relay.has_receipt(&id));

    assert_eq!(w.e(0).retry_departure().unwrap(), O::Erased);

    assert_eq!(
        w.relay.count("delete_space"),
        1,
        "the receipt answered: no second DELETE"
    );
    assert_erased(w.e(0));
}

#[test]
fn t4_no_receipt_goes_on_with_the_session_and_the_request() {
    let w = alone_after_last_device();
    let from = w.relay.with(|s| s.calls.len());
    assert_eq!(w.e(0).delete_space().unwrap(), O::Erased);
    let calls: Vec<String> = w.relay.with(|s| s.calls[from..].to_vec());
    assert_eq!(
        calls,
        [
            "space_deletion_receipt",
            "auth_challenge",
            "auth_session",
            "delete_space"
        ]
    );
}

#[test]
fn t4_any_other_answer_of_the_receipt_is_never_a_proof() {
    for err in [
        problem(503, "unavailable"),
        problem(429, "rate_limited"),
        problem(405, "method_not_allowed"),
        RelayError::Network("unexpected answer: receipt without space_deleted".into()),
    ] {
        let w = alone_after_last_device();
        w.relay.fail_next("space_deletion_receipt", err);
        w.relay
            .fail_next("delete_space", problem(503, "unavailable"));
        assert_eq!(w.e(0).delete_space().unwrap(), O::Pending(P::Server));
        assert_intact(w.e(0), 1);
        assert_eq!(w.relay.count("delete_space"), 1, "went on to the request");
    }
}

// --- Stops at every step (plan §9) and resumption ------------------------------

#[test]
fn nothing_pending_means_no_network_and_nothing_to_retry() {
    let w = pair_with_item();
    let calls = w.relay.with(|s| s.calls.len());
    assert_eq!(w.e(1).continue_departure().unwrap(), O::NothingPending);
    assert_eq!(w.relay.with(|s| s.calls.len()), calls);
    assert!(w.e(1).departure().is_none());
    assert!(matches!(
        w.e(1).retry_departure().unwrap_err(),
        crate::CoreError::InvalidInput { .. }
    ));
    assert!(!w.e(1).cancel_departure().unwrap());
    assert_intact(w.e(1), 1);
}

#[test]
fn a_stop_after_the_marker_resends_within_15_minutes() {
    let w = pair_with_item();
    write_marker(w.e(1), b"requested", Some(T0));
    w.clock.advance(14 * MIN);
    let again = w.nodes[1].reopen(&w.relay, w.clock.clone());
    assert!(again.departure().is_some(), "visible after a restart");
    assert_eq!(again.continue_departure().unwrap(), O::Erased);
    assert_eq!(w.relay.count("leave_space"), 1);
    assert_erased(&again);
}

#[test]
fn a_stop_after_the_marker_only_verifies_after_15_minutes() {
    let w = pair_with_item();
    write_marker(w.e(1), b"requested", Some(T0));
    w.clock.advance(16 * MIN);
    let again = w.nodes[1].reopen(&w.relay, w.clock.clone());
    assert_eq!(again.continue_departure().unwrap(), O::Pending(P::NotSent));
    assert_eq!(
        w.relay.count("leave_space"),
        0,
        "never resent long after the gesture"
    );
    assert!(requested(&again));
    assert_intact(&again, 1);
    assert_eq!(again.departure().unwrap().last, Some(P::NotSent));
    // "Retry" is a gesture: it sends.
    assert_eq!(again.retry_departure().unwrap(), O::Erased);
    assert_eq!(w.relay.count("leave_space"), 1);
}

#[test]
fn an_old_marker_without_departure_since_only_verifies() {
    let w = pair_with_item();
    write_marker(w.e(1), b"requested", None);
    assert_eq!(w.e(1).continue_departure().unwrap(), O::Pending(P::NotSent));
    assert_eq!(w.relay.count("leave_space"), 0);
    assert_eq!(w.e(1).departure().unwrap().since_ms, None);
    // A deletion: the receipt and the session only.
    let w = alone_after_last_device();
    write_marker(w.e(0), b"deleting", None);
    assert_eq!(w.e(0).continue_departure().unwrap(), O::Pending(P::NotSent));
    assert_eq!(w.relay.count("delete_space"), 0);
    assert_eq!(w.relay.count("space_deletion_receipt"), 1);
    assert_intact(w.e(0), 1);
}

#[test]
fn leaving_offline_keeps_a_visible_pending_departure() {
    let w = pair_with_item();
    w.relay.set_offline(true);
    assert_eq!(w.e(1).leave_space().unwrap(), O::Pending(P::Network));
    assert_eq!(w.e(1).departure().unwrap().kind, K::Leave);
    assert_intact(w.e(1), 1);
    // The network is back within the window: the request is sent.
    w.relay.set_offline(false);
    w.clock.advance(5 * MIN);
    assert_eq!(w.e(1).continue_departure().unwrap(), O::Erased);
    assert_erased(w.e(1));

    // Back after the window: verification only, nothing sent, nothing erased.
    let w = pair_with_item();
    w.relay.set_offline(true);
    assert_eq!(w.e(1).leave_space().unwrap(), O::Pending(P::Network));
    w.relay.set_offline(false);
    w.clock.advance(16 * MIN);
    assert_eq!(w.e(1).continue_departure().unwrap(), O::Pending(P::NotSent));
    assert_eq!(w.relay.count("leave_space"), 0);
    assert_intact(w.e(1), 1);
}

#[test]
fn a_lost_answer_is_settled_at_the_next_start() {
    for wait in [5 * MIN, 20 * MIN] {
        let w = pair_with_item();
        w.relay.lose_next_response("leave_space");
        assert_eq!(w.e(1).leave_space().unwrap(), O::Pending(P::Network));
        assert_eq!(departures(&w).len(), 1);
        w.clock.advance(wait);
        let again = w.nodes[1].reopen(&w.relay, w.clock.clone());
        assert_intact(&again, 1);
        assert_eq!(again.continue_departure().unwrap(), O::Erased);
        assert_eq!(
            w.relay.count("leave_space"),
            1,
            "the revocation proves it: no second request"
        );
        assert_erased(&again);
        assert_files_dirs_empty(&w.nodes[1]);
        assert_eq!(again.continue_departure().unwrap(), O::NothingPending);
    }
}

#[test]
fn a_lost_deletion_is_settled_by_the_receipt_at_the_next_start() {
    let w = alone_after_last_device();
    w.relay.lose_next_response("delete_space");
    assert_eq!(w.e(0).delete_space().unwrap(), O::Pending(P::Network));
    w.clock.advance(30 * MIN);
    let again = w.nodes[0].reopen(&w.relay, w.clock.clone());
    assert_eq!(again.departure().unwrap().kind, K::DeleteSpace);
    assert_eq!(again.continue_departure().unwrap(), O::Erased);
    assert_eq!(w.relay.count("delete_space"), 1);
    assert_erased(&again);
}

#[test]
fn a_refused_erasing_transaction_erases_nothing_and_the_next_attempt_finishes() {
    let w = pair_with_item();
    w.e(1).store.exec_for_test(
        "CREATE TRIGGER no_wipe BEFORE DELETE ON meta BEGIN SELECT RAISE(ABORT, 'refused'); END;",
    );
    let err = w.e(1).leave_space().unwrap_err();
    assert!(matches!(err, crate::CoreError::Storage { .. }), "{err:?}");
    assert!(requested(w.e(1)), "the marker stays");
    assert_intact(w.e(1), 1);
    assert_eq!(departures(&w).len(), 1, "the relay let the device go");
    w.e(1).store.exec_for_test("DROP TRIGGER no_wipe;");
    assert_eq!(w.e(1).retry_departure().unwrap(), O::Erased);
    assert_eq!(w.relay.count("leave_space"), 1, "proven by the revocation");
    assert_erased(w.e(1));
}

#[test]
fn an_interrupted_wipe_is_finished_at_the_next_open() {
    let w = pair_with_item();
    assert_eq!(w.e(1).leave_space().unwrap(), O::Erased);
    // A stop between the erasing transaction and the end of the cleaning: the marker is
    // there and a file is left over.
    let orphan = w.e(1).store.file_path("files/orphelin.enc");
    std::fs::write(&orphan, b"reste").unwrap();
    write_marker(w.e(1), b"wiping", None);
    let again = w.nodes[1].reopen(&w.relay, w.clock.clone());
    assert!(!orphan.exists());
    assert_eq!(leave_state(&again), None);
    assert_erased(&again);
    assert_files_dirs_empty(&w.nodes[1]);
}

#[test]
fn a_wipe_stopped_before_the_compaction_is_finished_at_the_next_open() {
    let w = pair_with_item();
    assert_eq!(w.e(1).leave_space().unwrap(), O::Erased);
    // The files are gone, the compaction was not done: only the marker is left.
    write_marker(w.e(1), b"wiping", None);
    assert!(w.e(1).departure().unwrap().wiping);
    let again = w.nodes[1].reopen(&w.relay, w.clock.clone());
    assert_eq!(leave_state(&again), None);
    assert_erased(&again);
}

#[test]
fn a_departure_marker_on_a_device_that_is_not_provisioned_is_removed() {
    for marker in [b"requested".as_slice(), b"deleting".as_slice()] {
        let w = pair_with_item();
        assert_eq!(w.e(1).leave_space().unwrap(), O::Erased);
        write_marker(w.e(1), marker, Some(T0));
        let again = w.nodes[1].reopen(&w.relay, w.clock.clone());
        assert_eq!(leave_state(&again), None);
        assert_erased(&again);
        assert_eq!(again.continue_departure().unwrap(), O::NothingPending);
    }
}

#[test]
fn the_erasing_transaction_checks_the_marker() {
    let w = pair_with_item();
    // No marker: a departure erasure erases nothing.
    assert!(!w
        .e(1)
        .store
        .wipe_everything(WipeGuard::DepartureMarker)
        .unwrap());
    assert_intact(w.e(1), 1);
    write_marker(w.e(1), b"wiping", None);
    assert!(!w
        .e(1)
        .store
        .wipe_everything(WipeGuard::DepartureMarker)
        .unwrap());
    assert_intact(w.e(1), 1);
    write_marker(w.e(1), b"deleting", None);
    assert!(w
        .e(1)
        .store
        .wipe_everything(WipeGuard::DepartureMarker)
        .unwrap());
    assert_eq!(leave_state(w.e(1)).as_deref(), Some(b"wiping".as_slice()));
}

// --- Never a proof: kept states, empty relay, 4004 -----------------------------

#[test]
fn a_persisted_space_deleted_flag_is_ignored_and_proves_nothing() {
    let w = pair_with_item();
    // Written by an earlier version.
    w.e(1)
        .store
        .tx(|db| db.meta_set("blocked", b"space_deleted"))
        .unwrap();
    let again = w.nodes[1].reopen(&w.relay, w.clock.clone());
    assert_eq!(again.blocked(), None);
    assert_eq!(
        again.store.read(|db| db.meta_get("blocked")).unwrap(),
        None,
        "removed at the opening"
    );
    w.relay.uninitialize();
    let from = w.relay.with(|s| s.calls.len());

    assert_eq!(again.leave_space().unwrap(), O::Pending(P::NotFound));

    assert!(
        w.relay
            .with(|s| s.calls[from..].iter().any(|c| c == "auth_challenge")),
        "the relay was asked"
    );
    assert!(requested(&again));
    assert_intact(&again, 1);
    assert!(again.can_erase_without_proof());
}

#[test]
fn an_empty_relay_never_erases_anything() {
    // A relay started on an unmounted volume answers `409 space_not_initialized` everywhere.
    let w = pair_with_item();
    w.relay.uninitialize();
    assert_eq!(w.e(1).leave_space().unwrap(), O::Pending(P::NotFound));
    assert_eq!(w.e(1).retry_departure().unwrap(), O::Pending(P::NotFound));
    assert_eq!(
        w.e(1).continue_departure().unwrap(),
        O::Pending(P::NotFound)
    );
    let again = w.nodes[1].reopen(&w.relay, w.clock.clone());
    assert_eq!(again.blocked(), None, "never kept on disk");
    assert_eq!(again.continue_departure().unwrap(), O::Pending(P::NotFound));
    assert_intact(&again, 1);
    // The volume is back: the device is still a member, the departure goes through.
    w.relay.with(|s| s.initialized = true);
    assert_eq!(again.continue_departure().unwrap(), O::Erased);
    assert_erased(&again);

    // Same for a deletion.
    let w = alone_after_last_device();
    w.relay.uninitialize();
    assert_eq!(w.e(0).delete_space().unwrap(), O::Pending(P::NotFound));
    assert!(deleting(w.e(0)));
    assert_intact(w.e(0), 1);

    // And for a relay that forgot the device.
    let w = pair_with_item();
    w.relay.forget_device(&w.nodes[1].id);
    assert_eq!(w.e(1).leave_space().unwrap(), O::Pending(P::NotFound));
    assert_intact(w.e(1), 1);
}

#[test]
fn a_4004_is_not_a_proof() {
    // Still a member: the doorbell goes on. A recent departure is pending: it stays so.
    let w = pair_with_item();
    write_recent_marker(w.e(1));
    let sessions = w.relay.count("auth_session");
    assert!(w.e(1).still_member_after_space_reset());
    assert_eq!(
        w.relay.count("auth_session"),
        sessions + 1,
        "a fresh session"
    );
    assert_eq!(w.e(1).blocked(), None);
    assert_marker_kept(w.e(1));
    // An empty relay: the doorbell stops, nothing is erased, nothing is kept on disk.
    w.relay.uninitialize();
    assert!(!w.e(1).still_member_after_space_reset());
    assert_eq!(w.e(1).blocked(), Some(Blocked::NotFound));
    assert_eq!(
        w.e(1).store.read(|db| db.meta_get("blocked")).unwrap(),
        None
    );
    assert_intact(w.e(1), 1);
    assert_marker_kept(w.e(1));
    // Revoked: stops too.
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    write_recent_marker(w.e(2));
    w.e(0).revoke_device(&w.nodes[2].id).unwrap();
    assert!(!w.e(2).still_member_after_space_reset());
    assert_eq!(w.e(2).blocked(), Some(Blocked::Revoked));
    assert!(w.e(2).is_provisioned());
    assert_marker_kept(w.e(2));
}

#[test]
fn a_4004_followed_by_a_transient_or_unexpected_answer_is_not_a_reason_to_stop() {
    // Server error, network error, then answers a proxy or a validation layer may give on a
    // live space (403 without a `revoked` code, 422): the doorbell may go on in every case.
    for fault in [
        problem(503, "unavailable"),
        RelayError::Network("coupure".into()),
        problem(403, "forbidden"),
        problem(422, "validation_failed"),
    ] {
        let w = pair_with_item();
        write_recent_marker(w.e(1));
        w.relay.fail_next("auth_challenge", fault);
        assert!(w.e(1).still_member_after_space_reset());
        assert_eq!(w.e(1).blocked(), None);
        assert_intact(w.e(1), 1);
        assert_marker_kept(w.e(1));
    }
}

#[test]
fn the_doorbell_ends_on_a_4004_from_an_empty_relay_and_erases_nothing() {
    let w = pair_with_item();
    write_recent_marker(w.e(1));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    // The first connection is closed with a `4004` while the relay has just lost its space (the
    // catch-up after `ready` is where it happens): no timing involved. A `NotFound` met at any
    // other moment would not end the loop, only a `4004` verified by a fresh session does.
    w.relay.close_next_doorbell(4004);
    let relay = w.relay.clone();
    w.relay.during_next("events", move || relay.uninitialize());
    let (b, s2) = (w.nodes[1].engine.clone(), stop.clone());
    let h = std::thread::spawn(move || b.run_doorbell(&s2));
    let started = std::time::Instant::now();
    while !h.is_finished() && started.elapsed() < std::time::Duration::from_secs(15) {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let finished = h.is_finished();
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    h.join().unwrap();
    assert!(finished, "the doorbell loop must end");
    assert_eq!(w.e(1).blocked(), Some(Blocked::NotFound));
    assert_intact(w.e(1), 1);
    assert_marker_kept(w.e(1));
}

// --- Cancelling -----------------------------------------------------------------

#[test]
fn cancelling_during_a_departure_erases_nothing_and_the_device_shows_revoked() {
    let w = pair_with_item();
    let e1 = w.nodes[1].engine.clone();
    w.relay.during_next("leave_space", move || {
        assert!(e1.cancel_departure().unwrap())
    });

    assert_eq!(w.e(1).leave_space().unwrap(), O::Cancelled);

    assert_eq!(departures(&w).len(), 1, "the relay let it go");
    assert_eq!(leave_state(w.e(1)), None);
    assert_intact(w.e(1), 1);
    assert_eq!(w.e(1).blocked(), Some(Blocked::Revoked));
    assert_eq!(w.e(1).space_status(), SpaceStatus::Revoked);
    // "Sign out" again: the relay says revoked, the device is erased.
    assert_eq!(w.e(1).leave_space().unwrap(), O::Erased);
    assert_erased(w.e(1));
}

#[test]
fn cancelling_during_a_deletion_keeps_the_deletion_id_and_the_receipt_proves_it_later() {
    let w = alone_after_last_device();
    let e0 = w.nodes[0].engine.clone();
    w.relay.during_next("delete_space", move || {
        assert!(e0.cancel_departure().unwrap())
    });

    assert_eq!(w.e(0).delete_space().unwrap(), O::Cancelled);

    assert!(w.relay.with(|s| s.space_deleted));
    assert_eq!(w.e(0).space_status(), SpaceStatus::NotFound);
    assert_intact(w.e(0), 1);
    assert_eq!(leave_state(w.e(0)), None);
    assert!(w.e(0).departure().is_none());
    let id: [u8; 32] = stored_deletion_id(w.e(0)).unwrap().try_into().unwrap();
    assert!(w.relay.has_receipt(&id), "the same identifier is kept");
    // A new "Delete space": same identifier, proven by the receipt.
    assert_eq!(w.e(0).delete_space().unwrap(), O::Erased);
    assert_eq!(w.relay.count("delete_space"), 1);
    assert_erased(w.e(0));
}

#[test]
fn cancelling_while_wiping_is_refused() {
    let w = pair_with_item();
    write_marker(w.e(1), b"wiping", None);
    assert!(!w.e(1).cancel_departure().unwrap());
    assert_eq!(leave_state(w.e(1)).as_deref(), Some(b"wiping".as_slice()));
    assert!(w.e(1).departure().unwrap().wiping);
}

#[test]
fn the_pending_departure_is_visible_with_its_kind_and_reason() {
    let w = alone_after_last_device();
    w.relay.set_offline(true);
    assert_eq!(w.e(0).delete_space().unwrap(), O::Pending(P::Network));
    let v = w.e(0).departure().unwrap();
    assert_eq!(
        (v.kind, v.wiping, v.since_ms, v.last),
        (K::DeleteSpace, false, Some(T0), Some(P::Network))
    );
    w.clock.advance(MIN);
    w.relay.set_offline(false);
    w.relay
        .fail_next("delete_space", problem(503, "unavailable"));
    assert_eq!(w.e(0).retry_departure().unwrap(), O::Pending(P::Server));
    let v = w.e(0).departure().unwrap();
    assert_eq!(v.since_ms, Some(T0 + MIN), "a retry is a gesture");
    assert_eq!(v.last, Some(P::Server));
    // After a restart the reason is unknown until the next attempt.
    let again = w.nodes[0].reopen(&w.relay, w.clock.clone());
    let v = again.departure().unwrap();
    assert_eq!((v.kind, v.last), (K::DeleteSpace, None));
}

// --- "Erase anyway" (D4) --------------------------------------------------

#[test]
fn erasing_without_proof_needs_a_recent_not_found_or_too_old_verdict() {
    let w = pair_with_item();
    // No verdict at all.
    assert!(!w.e(1).can_erase_without_proof());
    assert!(refused_input(w.e(1).erase_without_proof()));
    // A network error.
    w.relay.set_offline(true);
    assert_eq!(w.e(1).leave_space().unwrap(), O::Pending(P::Network));
    assert!(refused_input(w.e(1).erase_without_proof()));
    w.relay.set_offline(false);
    // A server error, a rate limit.
    for (status, code) in [(503, "unavailable"), (429, "rate_limited")] {
        w.relay.fail_next("auth_session", problem(status, code));
        assert_eq!(w.e(1).retry_departure().unwrap(), O::Pending(P::Server));
        assert!(refused_input(w.e(1).erase_without_proof()));
    }
    // "Not found", then a network error: the last verdict counts.
    w.relay.uninitialize();
    assert_eq!(w.e(1).retry_departure().unwrap(), O::Pending(P::NotFound));
    assert!(w.e(1).can_erase_without_proof());
    w.relay.set_offline(true);
    assert_eq!(w.e(1).retry_departure().unwrap(), O::Pending(P::Network));
    assert!(refused_input(w.e(1).erase_without_proof()));
    w.relay.set_offline(false);
    // "Not found" 11 minutes old.
    assert_eq!(w.e(1).retry_departure().unwrap(), O::Pending(P::NotFound));
    w.clock.advance(11 * MIN);
    assert!(refused_input(w.e(1).erase_without_proof()));
    // A restart forgets the verdict.
    assert_eq!(w.e(1).retry_departure().unwrap(), O::Pending(P::NotFound));
    let again = w.nodes[1].reopen(&w.relay, w.clock.clone());
    assert!(!again.can_erase_without_proof());
    assert_intact(w.e(1), 1);
}

#[test]
fn erasing_without_proof_empties_everything_and_calls_no_relay() {
    let w = World::new(1, 1);
    w.e(0).sync().unwrap();
    let file_id = send_secret_and_file(&w, 0);
    let cached = w.e(0).attachment_path(&file_id, 0).unwrap().unwrap();
    assert!(cached.exists());
    assert!(!holding(&w.nodes[0], &marked_file(20_000)[..1000]).is_empty());
    // `tomi-relay admin reset` done by hand (D5): no receipt, "space not found".
    w.relay.uninitialize();
    assert_eq!(w.e(0).leave_space().unwrap(), O::Pending(P::NotFound));
    assert!(w.e(0).can_erase_without_proof());
    let calls = w.relay.with(|s| s.calls.len());

    w.e(0).erase_without_proof().unwrap();

    assert_eq!(w.relay.with(|s| s.calls.len()), calls, "no request at all");
    assert!(departures(&w).is_empty(), "the device did not leave");
    assert!(!w.e(0).is_provisioned());
    assert!(w.e(0).list_items().is_err());
    assert!(!cached.exists());
    assert_erased(w.e(0));
    assert_eq!(leave_state(w.e(0)), None);
    assert_files_dirs_empty(&w.nodes[0]);
    assert!(holding(&w.nodes[0], &marked_file(20_000)[..1000]).is_empty());

    // After a restart: a new device.
    let again = w.nodes[0].reopen(&w.relay, w.clock.clone());
    assert!(!again.is_provisioned());
    assert_eq!(again.continue_departure().unwrap(), O::NothingPending);
    assert_erased(&again);
}

#[test]
fn erasing_without_proof_after_a_relay_too_old() {
    let w = alone_after_last_device();
    w.relay.fail_next("delete_space", problem(404, "not_found"));
    assert_eq!(w.e(0).delete_space().unwrap(), O::Refused(R::RelayTooOld));
    assert!(w.e(0).can_erase_without_proof());
    w.e(0).erase_without_proof().unwrap();
    assert_erased(w.e(0));
    assert!(!w.relay.with(|s| s.space_deleted), "the relay was not told");
}

#[test]
fn a_local_erasure_stopped_after_the_transaction_is_finished_at_the_next_open() {
    let w = World::new(1, 1);
    send_secret_and_file(&w, 0);
    // The stop comes right after the commit of the erasing transaction: tables empty, marker
    // written with them, files still there.
    assert!(w
        .e(0)
        .store
        .wipe_everything(WipeGuard::Unconditional)
        .unwrap());
    assert_eq!(leave_state(w.e(0)).as_deref(), Some(b"wiping".as_slice()));
    let left = std::fs::read_dir(w.nodes[0].dir.path().join("files/files"))
        .unwrap()
        .count();
    assert!(left > 0);

    let again = w.nodes[0].reopen(&w.relay, w.clock.clone());
    assert!(!again.is_provisioned());
    assert_eq!(leave_state(&again), None);
    assert_erased(&again);
    assert_files_dirs_empty(&w.nodes[0]);
}

#[test]
fn erasing_without_proof_twice_or_when_not_provisioned_is_refused() {
    let w = World::new(1, 1);
    w.relay.uninitialize();
    assert_eq!(w.e(0).leave_space().unwrap(), O::Pending(P::NotFound));
    w.e(0).erase_without_proof().unwrap();
    for _ in 0..2 {
        assert!(refused_input(w.e(0).erase_without_proof()));
    }
    assert_erased(w.e(0));

    // A device that never was provisioned.
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(
        &dir.path().join("tomi.db"),
        &dir.path().join("files"),
        &[9u8; 32],
    )
    .unwrap();
    let blank = Engine::open(
        EngineConfig::default(),
        store,
        w.relay.transport(),
        w.clock.clone(),
    )
    .unwrap();
    assert!(refused_input(blank.erase_without_proof()));
    assert!(matches!(
        blank.leave_space().unwrap_err(),
        crate::CoreError::InvalidInput { .. }
    ));
    assert!(matches!(
        blank.delete_space().unwrap_err(),
        crate::CoreError::InvalidInput { .. }
    ));
    assert_eq!(blank.continue_departure().unwrap(), O::NothingPending);
    assert!(!blank.cancel_departure().unwrap());
    assert!(blank.departure().is_none());
    assert!(!blank.can_erase_without_proof());
}

#[test]
fn after_the_space_is_deleted_the_device_can_create_a_new_space() {
    const NEW_TOKEN: &str = "p6fj-a5ye-q2ns-h7k2-m9qv-d4xr-8tbn-c3wz";
    for deleted_by_the_relay in [true, false] {
        let w = alone_after_last_device();
        if deleted_by_the_relay {
            assert_eq!(w.e(0).delete_space().unwrap(), O::Erased);
        } else {
            // A relay without `DELETE /v1/space`, then "Erase anyway".
            w.relay
                .fail_next("delete_space", problem(405, "method_not_allowed"));
            assert_eq!(w.e(0).delete_space().unwrap(), O::Refused(R::RelayTooOld));
            w.e(0).erase_without_proof().unwrap();
        }
        assert!(!w.e(0).is_provisioned());
        assert_erased(w.e(0));

        // The owner made a new invitation (`tomi-relay admin invite --new`).
        let fresh = MockRelay::uninitialized(w.clock.clone(), NEW_TOKEN);
        let again = w.nodes[0].reopen(&fresh, w.clock.clone());
        assert!(!again.is_provisioned());
        again.create_space(NEW_TOKEN, "Mon appareil").unwrap();
        assert!(again.is_provisioned());
        assert_eq!(again.blocked(), None);
        assert!(again.list_items().unwrap().is_empty());
        again.sync().unwrap();
        assert_eq!(again.blocked(), None);
        assert!(
            stored_deletion_id(&again).is_none(),
            "a new provisioning starts clean"
        );
    }
}

// --- No write after the erasure ---------------------------------------------------

#[test]
fn a_rename_racing_with_the_erasure_writes_nothing() {
    let w = pair_with_item();
    let e1 = w.nodes[1].engine.clone();
    w.relay.during_next("rename_device", move || {
        // The verdict D4 needs, prepared; the erasure lands while the rename is in flight.
        mark_not_found(&e1);
        e1.erase_without_proof().unwrap();
    });
    let me = w.nodes[1].id.clone();
    let err = w.e(1).rename_device(&me, "Nouveau nom").unwrap_err();
    assert!(
        matches!(err, crate::CoreError::InvalidInput { .. }),
        "{err:?}"
    );
    assert_erased(w.e(1));
}

#[test]
fn no_write_of_an_erased_identity_lands_after_the_erasure() {
    let w = pair_with_item();
    let id = w.e(1).list_items().unwrap()[0].id.clone();
    // What a `mark_read` (or a download, an export) that read before the erasure holds.
    let stale = w.e(1).active().unwrap();
    mark_not_found(w.e(1));
    w.e(1).erase_without_proof().unwrap();
    let err = w
        .e(1)
        .live_tx(&stale, |db| db.set_item_read(&id, true))
        .unwrap_err();
    assert!(
        matches!(err, crate::CoreError::InvalidInput { .. }),
        "{err:?}"
    );
    assert!(refused_input(w.e(1).mark_read(&id)));
    assert_erased(w.e(1));
}

#[test]
fn mark_read_racing_with_the_erasure_writes_nothing() {
    for _ in 0..5 {
        let w = pair_with_item();
        let id = w.e(1).list_items().unwrap()[0].id.clone();
        let e1 = w.nodes[1].engine.clone();
        let reader = std::thread::spawn(move || {
            while e1.mark_read(&id).is_ok() {
                // Unread again, so that every call writes.
                let _ = e1.store.tx(|db| db.set_item_read(&id, false));
            }
        });
        mark_not_found(w.e(1));
        w.e(1).erase_without_proof().unwrap();
        reader.join().unwrap();
        assert_erased(w.e(1));
    }
}

// --- Automatic rotation (§7.6) ------------------------------------------------------

fn epoch(w: &World) -> u32 {
    w.relay.with(|s| s.key_epoch)
}

fn rotation_flags(e: &Engine) -> (bool, Option<i64>) {
    let f = e.flags.lock().unwrap();
    (f.rotation_required, f.rotation_due_at_ms)
}

/// A doorbell connection that only ticks (never a `wake`): the clock moves at each tick.
struct Ticks {
    clock: Arc<TestClock>,
    left: u32,
    step_ms: i64,
}

impl WakeSource for Ticks {
    fn next(&mut self) -> std::result::Result<Option<Wake>, WakeClosed> {
        if self.left == 0 {
            return Err(WakeClosed { code: None });
        }
        self.left -= 1;
        self.clock.advance(self.step_ms);
        Ok(None)
    }
}

/// Three members, device 2 left: devices 0 and 1 owe a rotation.
fn after_a_departure() -> World {
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    assert_eq!(w.e(2).leave_space().unwrap(), O::Erased);
    w
}

#[test]
fn a_relay_only_revocation_is_reported_once_and_still_rotates() {
    let w = after_a_departure();
    w.e(0).sync().unwrap();
    let notices = w.e(0).take_relay_revocations().unwrap();
    assert_eq!(
        notices,
        vec![RelayRevocation {
            device_id: w.nodes[2].id.clone(),
            name: "Appareil 2".into(),
            via: "self".into(),
        }]
    );
    assert!(w.e(0).take_relay_revocations().unwrap().is_empty(), "once");
    // Persisted until taken: a restart in between loses nothing.
    let w = after_a_departure();
    w.e(1).sync().unwrap();
    let again = w.nodes[1].reopen(&w.relay, w.clock.clone());
    assert_eq!(again.take_relay_revocations().unwrap().len(), 1);
    // The automatic rotation is unchanged: no tap, no confirmation.
    w.e(0).sync().unwrap();
    w.clock.advance(31_000);
    w.e(0).sync().unwrap();
    assert_eq!(epoch(&w), 2);
}

/// An unsigned `device_revoked` (the relay's word) as a hostile relay would write it.
fn relay_revoked(w: &World, nth: u64, device_id: &str, via: &str) -> Event {
    Event {
        seq: w.relay.head() + nth,
        at_ms: T0,
        data: EventData::DeviceRevoked {
            device_id: device_id.into(),
            via: via.into(),
        },
    }
}

#[test]
fn a_relay_revocation_of_an_unknown_device_or_with_a_made_up_via_is_ignored() {
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    let known = w.nodes[2].id.clone();
    for (n, (id, via)) in [
        ("0123456789abcdef-not-a-device", "admin"),
        ("fake\nline:admin", "self"),
        (known.as_str(), "admin\nother:self"),
        (known.as_str(), "x"),
        (known.as_str(), ""),
    ]
    .into_iter()
    .enumerate()
    {
        w.e(0)
            .apply_event(&relay_revoked(&w, 1 + n as u64, id, via))
            .unwrap();
    }
    assert!(w.e(0).take_relay_revocations().unwrap().is_empty());
    let state = w
        .e(0)
        .list_devices()
        .unwrap()
        .into_iter()
        .find(|d| d.id == known)
        .unwrap()
        .state;
    assert_eq!(state, DeviceState::Verified, "nothing it named changed");
    assert_eq!(rotation_flags(w.e(0)), (false, None), "no rotation owed");
    let stored = w
        .e(0)
        .store
        .read(|db| db.meta_get_string(engine::RELAY_REVOCATIONS_KEY))
        .unwrap();
    assert!(stored.is_none_or(|s| s.is_empty()), "nothing stored");
}

#[test]
fn a_relay_revocation_notice_never_carries_a_control_character() {
    let w = World::new(2, 2);
    w.e(0).sync().unwrap();
    let id = w.nodes[1].id.clone();
    // The name is the relay's too (unsigned `device_updated`): hostile.
    let name = format!("Evil\n{id}:admin\r\u{7}{}", "x".repeat(500));
    w.e(0)
        .apply_event(&Event {
            seq: w.relay.head() + 1,
            at_ms: T0,
            data: EventData::DeviceUpdated {
                device_id: id.clone(),
                name,
            },
        })
        .unwrap();
    w.e(0)
        .apply_event(&relay_revoked(&w, 2, &id, "admin"))
        .unwrap();
    // A repeated event adds nothing.
    w.e(0)
        .apply_event(&relay_revoked(&w, 3, &id, "self"))
        .unwrap();
    let notices = w.e(0).take_relay_revocations().unwrap();
    assert_eq!(notices.len(), 1);
    let n = &notices[0];
    assert_eq!(
        (n.device_id.as_str(), n.via.as_str()),
        (id.as_str(), "admin")
    );
    assert!(!n.name.chars().any(char::is_control), "{:?}", n.name);
    assert!(n.name.chars().count() <= 64);
    assert!(n.name.starts_with("Evil"));
}

#[test]
fn the_pending_relay_revocations_are_bounded_and_the_oldest_goes_first() {
    let w = World::new(1, 1);
    w.e(0)
        .store
        .tx(|db| {
            for i in 0..100 {
                engine::record_relay_revocation(db, &format!("device-{i}"), "admin")?;
            }
            Ok(())
        })
        .unwrap();
    let stored = w
        .e(0)
        .store
        .read(|db| db.meta_get_string(engine::RELAY_REVOCATIONS_KEY))
        .unwrap()
        .unwrap();
    let lines: Vec<&str> = stored.lines().collect();
    assert_eq!(lines.len(), 32);
    assert_eq!(lines.first(), Some(&"device-68:admin"));
    assert_eq!(lines.last(), Some(&"device-99:admin"));
}
#[test]
fn a_device_missing_from_the_relay_list_is_not_revoked_by_a_resync() {
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    // The relay hides device 2 from the list of devices, with no revocation event and no
    // rotation, and forces a full resync by compacting its log.
    w.relay.with(|s| {
        s.hidden_devices.insert(w.nodes[2].id.clone());
    });
    send(&w, 1, text("un"));
    send(&w, 1, text("deux"));
    w.relay.compact_to(w.relay.head());
    let r = w.e(0).sync().unwrap();
    assert!(r.full_resync);
    let hidden = w
        .e(0)
        .list_devices()
        .unwrap()
        .into_iter()
        .find(|d| d.id == w.nodes[2].id)
        .unwrap();
    assert_eq!(
        hidden.state,
        DeviceState::Verified,
        "the relay's word alone"
    );
    assert!(w.e(0).take_relay_revocations().unwrap().is_empty());
    // No rotation is ever signed because of it.
    w.clock.advance(3_600_000);
    w.e(0).sync().unwrap();
    assert_eq!(w.relay.count("post_rotation"), 0);
    assert_eq!(rotation_flags(w.e(0)), (false, None));
}

/// Device `who` is gone from the relay (removed by its administrator) while device 0 was away for
/// longer than the log is kept: no `device_revoked` event is left, the relay owes a rotation, and
/// device 0 meets a full resync.
fn removed_while_away(w: &World, who: usize) {
    for i in 0..w.nodes.len() {
        w.e(i).sync().unwrap();
    }
    send(w, 1, text("un"));
    send(w, 1, text("deux"));
    let id = w.nodes[who].id.clone();
    w.relay.drop_device_silently(&id);
    w.relay.compact_to(w.relay.head());
}

#[test]
fn a_device_the_relay_dropped_while_away_does_not_stall_the_rotation() {
    let w = World::new(3, 3);
    removed_while_away(&w, 2);
    let r = w.e(0).sync().unwrap();
    assert!(r.full_resync);
    // Reported like any removal the relay made alone, and left out of the rotation.
    let notices = w.e(0).take_relay_revocations().unwrap();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].device_id, w.nodes[2].id);
    assert_eq!(notices[0].via, "admin");
    let state = |w: &World| {
        w.e(0)
            .list_devices()
            .unwrap()
            .into_iter()
            .find(|d| d.id == w.nodes[2].id)
            .unwrap()
            .state
    };
    assert_eq!(state(&w), DeviceState::RevokedByRelay);
    assert!(rotation_flags(w.e(0)).0, "a rotation is owed");

    w.clock.advance(31_000);
    w.e(0).sync().unwrap();

    assert_eq!(epoch(&w), 2, "the rotation went through");
    assert_eq!(w.relay.count("post_rotation"), 1, "at the first try");
    assert!(!w.e(0).rotation_stalled());
    assert_eq!(rotation_flags(w.e(0)), (false, None));
    assert_eq!(state(&w), DeviceState::Revoked, "now for good");
    // The other member follows the rotation as any other.
    w.e(1).sync().unwrap();
    let id = send(&w, 0, text("apres"));
    w.e(1).sync().unwrap();
    assert_eq!(plain_of(&w.e(1).get_item(&id).unwrap().unwrap()), "apres");
    // Nothing local was erased.
    assert!(!w.e(0).read_crypto(|c, _| Ok(c.ring.is_erased())).unwrap());
    assert_eq!(w.e(0).blocked(), None);
}

#[test]
fn a_resync_with_an_honest_device_list_removes_nobody() {
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    send(&w, 1, text("un"));
    send(&w, 1, text("deux"));
    // A rotation is owed (someone else's departure is still unannounced), but the list is whole.
    w.relay.with(|s| s.rotation_required = true);
    w.relay.compact_to(w.relay.head());
    assert!(w.e(0).sync().unwrap().full_resync);
    assert!(w.e(0).take_relay_revocations().unwrap().is_empty());
    for d in w.e(0).list_devices().unwrap() {
        assert_eq!(d.state, DeviceState::Verified, "{}", d.id);
    }
}

#[test]
fn a_missing_device_is_kept_when_the_relay_does_not_owe_a_rotation() {
    let w = World::new(3, 3);
    removed_while_away(&w, 2);
    w.relay.with(|s| s.rotation_required = false);
    assert!(w.e(0).sync().unwrap().full_resync);
    assert!(w.e(0).take_relay_revocations().unwrap().is_empty());
    let d = w
        .e(0)
        .list_devices()
        .unwrap()
        .into_iter()
        .find(|d| d.id == w.nodes[2].id)
        .unwrap();
    assert_eq!(d.state, DeviceState::Verified);
}

#[test]
fn an_empty_or_failed_device_list_removes_nobody() {
    // An empty list while a rotation is owed.
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    send(&w, 1, text("un"));
    send(&w, 1, text("deux"));
    w.relay.with(|s| {
        s.rotation_required = true;
        for n in &w.nodes {
            s.hidden_devices.insert(n.id.clone());
        }
    });
    w.relay.compact_to(w.relay.head());
    assert!(w.e(0).sync().unwrap().full_resync);
    assert!(w.e(0).take_relay_revocations().unwrap().is_empty());
    for d in w.e(0).list_devices().unwrap() {
        assert_eq!(d.state, DeviceState::Verified, "{}", d.id);
    }

    // A list that leaves out this very device is not believed either.
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    send(&w, 1, text("un"));
    send(&w, 1, text("deux"));
    w.relay.with(|s| {
        s.rotation_required = true;
        s.hidden_devices.insert(w.nodes[0].id.clone());
        s.hidden_devices.insert(w.nodes[2].id.clone());
    });
    w.relay.compact_to(w.relay.head());
    assert!(w.e(0).sync().unwrap().full_resync);
    assert!(w.e(0).take_relay_revocations().unwrap().is_empty());

    // A failed answer: the resync fails whole, nothing changes.
    let w = World::new(3, 3);
    removed_while_away(&w, 2);
    w.relay.fail_next("devices", problem(500, "internal"));
    assert!(w.e(0).full_resync().is_err());
    assert!(w.e(0).take_relay_revocations().unwrap().is_empty());
    for d in w.e(0).list_devices().unwrap() {
        assert_eq!(d.state, DeviceState::Verified, "{}", d.id);
    }
}
#[test]
fn the_remaining_member_rotates_by_itself_after_a_departure() {
    let w = after_a_departure();
    let report = w.e(0).sync().unwrap();
    assert!(report.rotation_required);
    assert_eq!(epoch(&w), 1, "not before the random delay");
    let (required, due) = rotation_flags(w.e(0));
    assert!(required);
    assert!((T0..=T0 + 30_000).contains(&due.unwrap()));

    w.clock.advance(30_001);
    w.e(0).sync().unwrap();

    assert_eq!(epoch(&w), 2, "rotated without any call of the app");
    assert_eq!(rotation_flags(w.e(0)), (false, None), "the flag is cleared");
    assert_eq!(w.relay.count("post_rotation"), 1);
    // The other member sees it done and does not rotate.
    w.e(1).sync().unwrap();
    w.clock.advance(30_001);
    w.e(1).sync().unwrap();
    assert_eq!(w.relay.count("post_rotation"), 1);
    assert_eq!(rotation_flags(w.e(1)), (false, None));
    let id = send(&w, 0, text("apres la rotation"));
    w.e(1).sync().unwrap();
    assert_eq!(
        plain_of(&w.e(1).get_item(&id).unwrap().unwrap()),
        "apres la rotation"
    );
}

#[test]
fn the_doorbell_loop_runs_a_due_rotation_without_any_wake() {
    let w = after_a_departure();
    w.e(0).sync().unwrap();
    assert_eq!(epoch(&w), 1);
    let mut ticks = Ticks {
        clock: w.clock.clone(),
        left: 2,
        step_ms: 31_000,
    };
    let stop = std::sync::atomic::AtomicBool::new(false);
    w.e(0).run_wake_source(&mut ticks, &stop);
    assert_eq!(epoch(&w), 2);
    assert_eq!(rotation_flags(w.e(0)), (false, None));
}

#[test]
fn no_automatic_rotation_while_this_device_is_leaving() {
    let w = after_a_departure();
    write_marker(w.e(1), b"requested", Some(T0));
    w.e(1).sync().unwrap();
    w.clock.advance(31_000);
    w.e(1).sync().unwrap();
    assert_eq!(w.relay.count("post_rotation"), 0);
    assert!(matches!(
        w.e(1).revoke_device(&w.nodes[0].id).unwrap_err(),
        crate::CoreError::InvalidInput { .. }
    ));
    assert!(w.e(1).cancel_departure().unwrap());
    w.e(1).sync().unwrap();
    assert_eq!(epoch(&w), 2);
}

#[test]
fn a_failed_automatic_rotation_waits_for_its_new_due_date() {
    let w = after_a_departure();
    w.e(0).sync().unwrap();
    w.clock.advance(31_000);
    w.relay
        .fail_next("post_rotation", RelayError::Network("coupure".into()));
    w.e(0).sync().unwrap();
    assert_eq!(w.relay.count("post_rotation"), 1);
    assert_eq!(epoch(&w), 1);
    let (required, due) = rotation_flags(w.e(0));
    assert!(required);
    let now = w.clock.now_ms();
    assert!((now..=now + 60_000).contains(&due.unwrap()));
    w.e(0).sync().unwrap();
    assert_eq!(
        w.relay.count("post_rotation"),
        1,
        "not before the new due date"
    );
    w.clock.advance(60_001);
    w.e(0).sync().unwrap();
    assert_eq!(epoch(&w), 2);
    assert_eq!(rotation_flags(w.e(0)), (false, None));
}

#[test]
fn with_two_remaining_members_only_one_rotation_is_made() {
    let w = after_a_departure();
    w.e(0).sync().unwrap();
    w.e(1).sync().unwrap();
    w.clock.advance(31_000);
    w.e(0).sync().unwrap();
    w.e(1).sync().unwrap();
    assert_eq!(w.relay.count("post_rotation"), 1);
    assert_eq!(epoch(&w), 2);
    for i in 0..2 {
        assert_eq!(rotation_flags(w.e(i)), (false, None));
    }
}

#[test]
fn the_other_members_rotate_after_a_departure_when_the_app_asks() {
    // Compatibility: `maybe_rotate` (FFI) still works.
    let w = after_a_departure();
    let report = w.e(0).sync().unwrap();
    assert!(report.rotation_required);
    assert!(w.e(0).maybe_rotate().unwrap());
    assert_eq!(epoch(&w), 2);
    assert_eq!(rotation_flags(w.e(0)), (false, None));
    let state_of = |e: &Engine| {
        e.list_devices()
            .unwrap()
            .into_iter()
            .find(|d| d.id == w.nodes[2].id)
            .unwrap()
            .state
    };
    assert_eq!(state_of(w.e(0)), DeviceState::Revoked);
    let id = send(&w, 0, text("apres la rotation"));
    w.e(1).sync().unwrap();
    assert_eq!(
        plain_of(&w.e(1).get_item(&id).unwrap().unwrap()),
        "apres la rotation"
    );
    assert_eq!(state_of(w.e(1)), DeviceState::Revoked);
    // Once rotated, the relay no longer asks.
    assert!(!w.e(0).maybe_rotate().unwrap());
}

#[test]
fn an_epoch_conflict_that_leaves_the_rotation_owed_is_followed_by_a_second_try_that_posts() {
    // The conflict is injected in the double: nobody rotated, so the relay still owes one.
    // Without a target (`maybe_rotate`).
    let w = after_a_departure();
    w.e(0).sync().unwrap();
    w.relay
        .fail_next("post_rotation", problem(409, "epoch_conflict"));
    assert!(w.e(0).maybe_rotate().unwrap());
    assert_eq!(w.relay.count("post_rotation"), 2, "refused, then posted");
    assert_eq!(epoch(&w), 2);
    assert_eq!(rotation_flags(w.e(0)), (false, None));

    // Without a target, by itself (the automatic rotation, §7.6).
    let w = after_a_departure();
    w.e(0).sync().unwrap();
    w.clock.advance(31_000);
    w.relay
        .fail_next("post_rotation", problem(409, "epoch_conflict"));
    w.e(0).sync().unwrap();
    assert_eq!(w.relay.count("post_rotation"), 2);
    assert_eq!(epoch(&w), 2);
    assert_eq!(rotation_flags(w.e(0)), (false, None));

    // With a target (`revoke_device`).
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    w.relay
        .fail_next("post_rotation", problem(409, "epoch_conflict"));
    w.e(0).revoke_device(&w.nodes[2].id).unwrap();
    assert_eq!(w.relay.count("post_rotation"), 2, "refused, then posted");
    assert_eq!(epoch(&w), 2);
    let revoked = w
        .e(0)
        .list_devices()
        .unwrap()
        .into_iter()
        .find(|d| d.id == w.nodes[2].id)
        .unwrap()
        .state;
    assert_eq!(revoked, DeviceState::Revoked);
}

#[test]
fn inviting_while_a_departure_is_pending_is_refused() {
    let w = World::new(2, 2);
    w.e(0).sync().unwrap();
    write_marker(w.e(0), b"requested", Some(T0));
    let err = match w.nodes[0].engine.start_invitation() {
        Err(e) => e,
        Ok(_) => panic!("an invitation was opened during a departure"),
    };
    assert!(
        matches!(err, crate::CoreError::InvalidInput { .. }),
        "{err:?}"
    );
    assert_eq!(w.relay.count("create_pairing_channel"), 0);
}

// --- Other guarantees kept from the first version ------------------------------------

#[test]
fn a_revocation_by_another_member_keeps_the_local_data() {
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    send(&w, 0, text("lisible apres revocation"));
    w.e(2).sync().unwrap();
    w.e(0).revoke_device(&w.nodes[2].id).unwrap();
    assert!(w.e(2).sync().is_err());
    assert_eq!(w.e(2).blocked(), Some(Blocked::Revoked));
    let calls = w.relay.with(|s| s.calls.len());
    // No departure was requested: nothing is settled, nothing is asked, nothing is erased.
    assert_eq!(w.e(2).continue_departure().unwrap(), O::NothingPending);
    assert_eq!(w.relay.with(|s| s.calls.len()), calls, "no network");
    assert_intact(w.e(2), 1);
    assert_eq!(w.e(2).blocked(), Some(Blocked::Revoked));
    // Also after a restart.
    let again = w.nodes[2].reopen(&w.relay, w.clock.clone());
    assert_eq!(again.continue_departure().unwrap(), O::NothingPending);
    assert_intact(&again, 1);
}

#[test]
fn a_device_can_be_provisioned_again_after_leaving() {
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    // Revoked first (the blocked flag is persisted), then leaves: the flag must not survive.
    w.e(0).revoke_device(&w.nodes[2].id).unwrap();
    assert!(w.e(2).sync().is_err());
    assert_eq!(w.e(2).blocked(), Some(Blocked::Revoked));
    assert_eq!(w.e(2).leave_space().unwrap(), O::Erased);
    assert_eq!(w.e(2).blocked(), None);

    let space_id = provision_fresh(w.e(2));
    assert!(w.e(2).is_provisioned());
    assert_eq!(w.e(2).blocked(), None);
    assert_eq!(w.e(2).space_status(), SpaceStatus::Active);
    assert!(w.e(2).list_items().unwrap().is_empty());
    assert_eq!(w.e(2).space_id().unwrap(), space_id);
    assert_eq!(
        w.e(2).store.read(|db| db.meta_get("blocked")).unwrap(),
        None
    );
    assert_eq!(leave_state(w.e(2)), None);
    assert!(w.e(2).departure().is_none());
}

#[test]
fn the_doorbell_ends_and_nothing_is_written_after_the_wipe() {
    let w = World::new(2, 2);
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (b, s2) = (w.nodes[1].engine.clone(), stop.clone());
    let h = std::thread::spawn(move || b.run_doorbell(&s2));
    std::thread::sleep(std::time::Duration::from_millis(300));

    assert_eq!(w.e(1).leave_space().unwrap(), O::Erased);

    let started = std::time::Instant::now();
    while !h.is_finished() && started.elapsed() < std::time::Duration::from_secs(5) {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(h.is_finished(), "the doorbell loop must end");
    h.join().unwrap();
    // The `4003` that closed the doorbell wrote nothing once the device was erased.
    assert_eq!(w.e(1).blocked(), None);
    assert_eq!(
        w.e(1).store.read(|db| db.meta_get("blocked")).unwrap(),
        None
    );
    assert_erased(w.e(1));
}

#[test]
fn no_sealed_key_survives_in_the_database_files() {
    let mut w = World::new(2, 2);
    w.e(1).sync().unwrap();
    send(&w, 0, text("avant"));
    w.e(1).sync().unwrap();
    let sealed = |name: &str| {
        w.e(1)
            .store
            .read(|db| db.raw_secret_record(name))
            .unwrap()
            .unwrap()
    };
    let (device_keys, local_key) = (sealed("device_keys"), sealed("local_key"));
    // The sealed space key ring and the sealed body of a secret item.
    let mut secret = text("mot de passe");
    secret.secret = true;
    send(&w, 0, secret);
    w.e(1).sync().unwrap();
    let rings = w.e(1).store.read(|db| db.raw_sealed_records()).unwrap();
    assert!(rings.iter().any(|(k, _)| *k == "space_key"));
    assert!(rings.iter().any(|(k, _)| *k == "secret_item"));
    let dir = w.nodes[1].dir.path().to_path_buf();
    let on_disk = |needle: &[u8]| {
        ["tomi.db", "tomi.db-wal"]
            .iter()
            .any(|f| std::fs::read(dir.join(f)).is_ok_and(|b| contains(&b, needle)))
    };
    assert!(on_disk(&device_keys), "the check can see a sealed record");
    assert!(on_disk(&local_key));
    for (kind, record) in &rings {
        assert!(on_disk(record), "the check can see a sealed {kind}");
    }

    assert_eq!(w.e(1).leave_space().unwrap(), O::Erased);
    assert!(!on_disk(&device_keys), "device keys, engine still open");
    assert!(!on_disk(&local_key), "local key, engine still open");
    for (kind, record) in &rings {
        assert!(!on_disk(record), "{kind}, engine still open");
    }

    // The engine is gone: the files are all there is.
    let Node {
        engine, dir: tmp, ..
    } = w.nodes.remove(1);
    drop(engine);
    assert!(!on_disk(&device_keys), "device keys, engine closed");
    assert!(!on_disk(&local_key), "local key, engine closed");
    for (kind, record) in &rings {
        assert!(!on_disk(record), "{kind}, engine closed");
    }
    drop(tmp);
}

/// Provisions an erased device again, alone in a space of its own.
fn provision_fresh(e: &Engine) -> String {
    let keys = DeviceKeys::generate().unwrap();
    let space_id = new_space_id().unwrap();
    let trust = TrustStore::new(&space_id, &keys.public(), 1).unwrap();
    e.provision(Provision {
        keys,
        trust,
        space_key: SpaceKey::generate(1).unwrap(),
        device_name: "Nouvel espace".into(),
    })
    .unwrap();
    space_id
}

/// A secret and an attachment sent by `from`, so that the erasure has something to find.
fn send_secret_and_file(w: &World, from: usize) -> String {
    let mut secret = text("mot de passe");
    secret.secret = true;
    send(w, from, secret);
    let src = w.nodes[from].dir.path().join("piece.bin");
    std::fs::write(&src, marked_file(20_000)).unwrap();
    let mut with_file = text("avec fichier");
    with_file.attachments.push(DraftAttachment {
        path: src.to_string_lossy().into_owned(),
        name: "piece.bin".into(),
        mime: "application/octet-stream".into(),
        thumbnail: None,
    });
    send(w, from, with_file)
}

#[test]
fn leaving_with_an_outdated_app_reports_an_update_and_erases_nothing() {
    let w = pair_with_item();
    w.relay.with(|s| s.min_client_format = 2);
    w.e(1).drop_session();
    assert_eq!(w.e(1).leave_space().unwrap(), O::Refused(R::UpdateRequired));
    assert_eq!(w.relay.count("leave_space"), 0, "never reached the request");
    assert!(matches!(
        w.e(1).blocked(),
        Some(Blocked::UpdateRequired { .. })
    ));
    assert_intact(w.e(1), 1);
    assert_eq!(leave_state(w.e(1)), None);
}

#[test]
fn resuming_does_not_erase_a_device_the_relay_does_not_recognise() {
    let w = pair_with_item();
    write_marker(w.e(1), b"requested", Some(T0));
    w.relay.forget_device(&w.nodes[1].id);
    assert_eq!(
        w.e(1).continue_departure().unwrap(),
        O::Pending(P::NotFound)
    );
    assert_intact(w.e(1), 1);
    assert!(requested(w.e(1)), "kept, visible, with \"Erase anyway\"");
}

#[test]
fn resuming_forgets_a_departure_the_relay_refuses_in_a_final_way() {
    let w = pair_with_item();
    write_marker(w.e(1), b"requested", None);
    w.relay.with(|s| s.min_client_format = 2);
    assert_eq!(
        w.e(1).continue_departure().unwrap(),
        O::Refused(R::UpdateRequired)
    );
    assert_eq!(leave_state(w.e(1)), None);
    assert_intact(w.e(1), 1);
}

#[test]
fn a_late_session_does_not_come_back_after_the_wipe() {
    // The doorbell opens a session while the device is erased: the answer arrives after the
    // erasure and must neither install a token nor write into the emptied database, nor
    // serve a space joined later in the same process.
    let w = World::new(2, 2);
    w.e(1).sync().unwrap();
    w.e(1).drop_session();
    let engine = w.nodes[1].engine.clone();
    w.relay.after_next_auth_session(move || {
        mark_not_found(&engine);
        engine.erase_without_proof().unwrap();
    });

    assert!(w.e(1).ensure_session().is_err());
    assert!(!w.e(1).is_provisioned());
    assert_erased(w.e(1)); // no `meta.limits` written back
    assert_eq!(w.e(1).blocked(), None);

    // Same process, same node, same device keys, joins again: a new session is really opened.
    let keys = w.nodes[1].keys();
    let trust = TrustStore::new(&w.space_id, &keys.public(), 1).unwrap();
    w.e(1)
        .provision(Provision {
            keys,
            trust,
            space_key: SpaceKey::generate(1).unwrap(),
            device_name: "Retour".into(),
        })
        .unwrap();
    let before = w.relay.count("auth_session");
    w.e(1).ensure_session().unwrap();
    assert_eq!(
        w.relay.count("auth_session"),
        before + 1,
        "nothing was served from the cache of the erased identity"
    );
    assert_eq!(w.e(1).blocked(), None);
}

#[test]
fn a_late_revocation_writes_nothing_after_the_wipe() {
    let w = World::new(2, 2);
    let stale = w.e(1).active().unwrap();
    assert_eq!(w.e(1).leave_space().unwrap(), O::Erased);
    // The `4003` of the doorbell, or a `403`, arriving after the erasure.
    w.e(1).set_blocked(&stale, Blocked::Revoked);
    w.e(1).set_not_found(&stale);
    assert_eq!(w.e(1).blocked(), None);
    assert_eq!(
        w.e(1).store.read(|db| db.meta_get("blocked")).unwrap(),
        None
    );
    assert_erased(w.e(1));
}

#[test]
fn provisioning_finishes_a_pending_wipe_first() {
    let w = World::new(2, 2);
    assert_eq!(w.e(1).leave_space().unwrap(), O::Erased);
    // A stop left the marker and files of the previous space.
    let orphan = w.e(1).store.file_path("files/orphelin.enc");
    let in_cache = w.e(1).store.file_path("files/cache/clair.bin");
    let staged = w.e(1).store.file_path("outbox/brouillon");
    std::fs::write(&orphan, b"reste").unwrap();
    std::fs::write(&in_cache, b"reste").unwrap();
    std::fs::write(&staged, b"reste").unwrap();
    write_marker(w.e(1), b"wiping", None);

    provision_fresh(w.e(1));

    assert!(w.e(1).is_provisioned());
    assert!(!orphan.exists() && !in_cache.exists() && !staged.exists());
    assert_eq!(leave_state(w.e(1)), None);
    assert_files_dirs_empty(&w.nodes[1]);
}

#[test]
fn a_wiping_marker_on_a_provisioned_device_erases_nothing() {
    let w = pair_with_item();
    write_marker(w.e(1), b"wiping", None);
    let again = w.nodes[1].reopen(&w.relay, w.clock.clone());
    assert_intact(&again, 1);
    assert_eq!(leave_state(&again), None, "a leftover marker is removed");
}

#[test]
fn leaving_while_a_sync_runs_on_another_thread() {
    let w = World::new(2, 2);
    w.e(1).sync().unwrap();
    for i in 0..15 {
        send(&w, 0, text(&format!("element {i}")));
    }
    let e1 = w.nodes[1].engine.clone();
    let syncing = std::thread::spawn(move || {
        let started = std::time::Instant::now();
        while e1.is_provisioned() && started.elapsed() < std::time::Duration::from_secs(20) {
            let _ = e1.sync();
        }
    });
    std::thread::sleep(std::time::Duration::from_millis(5));

    assert_eq!(w.e(1).leave_space().unwrap(), O::Erased);

    syncing.join().unwrap();
    assert!(!w.e(1).is_provisioned());
    assert_erased(w.e(1));
    assert_eq!(leave_state(w.e(1)), None);
    assert_eq!(w.e(1).blocked(), None);
    assert_files_dirs_empty(&w.nodes[1]);
    assert_eq!(departures(&w).len(), 1);
}

// --- Second review of lot C ----------------------------------------------------------

// Rotations made at once (§7.6)

/// Runs `f` while the `n`th next read of the log is being answered. A rotation reads it twice before
/// it posts: in the synchronisation it begins with, then once more just before the post.
fn during_nth_read(w: &World, n: u32, f: impl FnOnce() + Send + 'static) {
    if n == 1 {
        w.relay.during_next("events", f);
    } else {
        let relay = w.relay.clone();
        w.relay
            .during_next("events", move || relay.during_next("events", f));
    }
}

#[test]
fn two_rotations_made_at_once_post_only_one_by_the_loser() {
    // Seen in the second read: nothing is posted. Too late for it: one try, refused.
    two_rotations_at_once(1, 1);
    two_rotations_at_once(2, 2);
}

fn two_rotations_at_once(read: u32, posts: usize) {
    let w = after_a_departure();
    w.e(0).sync().unwrap();
    w.e(1).sync().unwrap();
    assert_eq!(epoch(&w), 1);
    // Member 1 starts to rotate; member 0 gets in first, after the answer to that read.
    let e0 = w.nodes[0].engine.clone();
    during_nth_read(&w, read, move || {
        assert!(e0.maybe_rotate().unwrap());
    });

    let posted = w.e(1).maybe_rotate().unwrap();

    assert!(!posted, "member 0 had done it: nothing to post again");
    assert_eq!(epoch(&w), 2, "no second rotation after the conflict");
    assert_eq!(w.relay.count("post_rotation"), posts);
    assert_eq!(rotation_flags(w.e(1)), (false, None));
    // Member 1 follows the key of the winner.
    let id = send(&w, 1, text("apres la course"));
    w.e(0).sync().unwrap();
    assert_eq!(
        plain_of(&w.e(0).get_item(&id).unwrap().unwrap()),
        "apres la course"
    );
}

#[test]
fn two_members_revoking_the_same_device_make_one_rotation() {
    two_revocations_at_once(1, 1);
    two_revocations_at_once(2, 2);
}

fn two_revocations_at_once(read: u32, posts: usize) {
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    let target = w.nodes[2].id.clone();
    let (e0, t0) = (w.nodes[0].engine.clone(), target.clone());
    during_nth_read(&w, read, move || e0.revoke_device(&t0).unwrap());

    // Done by the other one meanwhile: not an error, not a second rotation.
    w.e(1).revoke_device(&target).unwrap();

    assert_eq!(epoch(&w), 2);
    assert_eq!(w.relay.count("post_rotation"), posts);
    // An unknown device is still an error when nobody did anything.
    assert!(matches!(
        w.e(1).revoke_device("inconnu").unwrap_err(),
        crate::CoreError::InvalidInput { .. }
    ));
}

#[test]
fn a_session_that_says_a_rotation_is_owed_starts_the_rotation() {
    let w = World::new(2, 2);
    w.e(0).sync().unwrap();
    w.e(1).sync().unwrap();
    // An administrator revoked someone and this device missed the event.
    w.relay.with(|s| s.rotation_required = true);
    w.e(0).drop_session();
    w.e(0).ensure_session().unwrap();
    let (required, due) = rotation_flags(w.e(0));
    assert!(required);
    assert!((T0..=T0 + 30_000).contains(&due.unwrap()), "{due:?}");
    assert_eq!(epoch(&w), 1, "not before the random delay");

    w.clock.advance(30_001);
    w.e(0).sync().unwrap();

    assert_eq!(
        epoch(&w),
        2,
        "started by the session, without any call of the app"
    );
    assert_eq!(rotation_flags(w.e(0)), (false, None));
}

#[test]
fn a_device_set_mismatch_waits_an_hour_and_then_tries_again() {
    let w = after_a_departure();
    w.e(0).sync().unwrap();
    w.clock.advance(31_000);
    for _ in 0..2 {
        w.relay
            .fail_next("post_rotation", problem(409, "device_set_mismatch"));
    }

    w.e(0).sync().unwrap();

    assert_eq!(
        w.relay.count("post_rotation"),
        2,
        "the try and its single retry"
    );
    assert_eq!(epoch(&w), 1);
    let now = w.clock.now_ms();
    assert_eq!(rotation_flags(w.e(0)), (true, Some(now + 60 * MIN)));
    assert_eq!(w.e(0).flags.lock().unwrap().rotation_failures, 0);
    // The failure is not silent: a persisted flag the apps show as a banner.
    assert!(w.e(0).rotation_stalled());
    assert!(
        w.nodes[0]
            .reopen(&w.relay, w.clock.clone())
            .rotation_stalled(),
        "it survives a restart"
    );
    assert!(!w.e(1).rotation_stalled(), "only the device that failed");
    // Not before the hour.
    w.clock.advance(59 * MIN);
    w.e(0).sync().unwrap();
    assert_eq!(w.relay.count("post_rotation"), 2);
    assert!(w.e(0).rotation_stalled(), "still stalled until it succeeds");
    w.clock.advance(2 * MIN);
    w.e(0).sync().unwrap();
    assert_eq!(epoch(&w), 2);
    assert!(!w.e(0).rotation_stalled(), "cleared by the rotation");
}

// --- Periodic rotation (§7.6.1) -----------------------------------------------------

const MONTH: i64 = crate::keyring::SPACE_KEY_MAX_AGE_MS;
const ONE_DAY: i64 = 86_400_000;

/// Two members that have held the key of epoch 1 since `T0`.
fn two_members_with_a_fresh_key() -> World {
    let w = World::new(2, 2);
    for i in 0..2 {
        w.e(i).sync().unwrap();
    }
    w
}

#[test]
fn an_old_space_key_is_replaced_once_and_nothing_is_lost() {
    let w = two_members_with_a_fresh_key();
    w.clock.advance(MONTH - 1);
    for i in 0..2 {
        w.e(i).sync().unwrap();
    }
    assert_eq!(epoch(&w), 1, "not before its age");
    // Sealed under the old key and not received yet when the key changes.
    let before = send(&w, 0, text("avant"));

    w.clock.advance(ONE_DAY + 1);
    w.e(0).sync().unwrap();
    assert_eq!(epoch(&w), 2);
    w.e(1).sync().unwrap();
    assert_eq!(w.relay.count("post_rotation"), 1, "one member is enough");
    assert!(!w.e(0).rotation_stalled());
    for i in 0..2 {
        assert!(w
            .e(i)
            .list_devices()
            .unwrap()
            .iter()
            .all(|d| d.state == DeviceState::Verified));
    }
    let after = send(&w, 1, text("apres"));
    w.e(0).sync().unwrap();
    for (i, id, want) in [(1, &before, "avant"), (0, &after, "apres")] {
        assert_eq!(plain_of(&w.e(i).get_item(id).unwrap().unwrap()), want);
    }

    // The age starts over with the new key, then runs out again.
    w.clock.advance(MONTH - ONE_DAY);
    for i in 0..2 {
        w.e(i).sync().unwrap();
    }
    assert_eq!(epoch(&w), 2);
    for _ in 0..3 {
        w.clock.advance(ONE_DAY);
        for i in 0..2 {
            w.e(i).sync().unwrap();
        }
    }
    assert_eq!(epoch(&w), 3);
    assert_eq!(w.relay.count("post_rotation"), 2);
}

#[test]
fn the_age_of_the_key_survives_a_restart() {
    let w = two_members_with_a_fresh_key();
    w.clock.advance(MONTH + ONE_DAY + 1);
    let again = w.nodes[0].reopen(&w.relay, w.clock.clone());
    again.sync().unwrap();
    assert_eq!(epoch(&w), 2);
}

#[test]
fn a_member_that_lost_the_race_does_not_rotate_a_second_time() {
    let w = two_members_with_a_fresh_key();
    w.clock.advance(MONTH + ONE_DAY + 1);
    w.e(0).sync().unwrap();
    assert_eq!(epoch(&w), 2);
    // Device 1 still believes epoch 1 is current and decides to replace it: the sync that comes
    // first applies the rotation of device 0, so nothing is posted.
    w.e(1).run_due_rotation();
    assert_eq!(w.relay.count("post_rotation"), 1);
    assert_eq!(epoch(&w), 2);
}

#[test]
fn a_periodic_rotation_that_fails_is_tried_again_and_never_shown() {
    let w = two_members_with_a_fresh_key();
    w.clock.advance(MONTH + ONE_DAY + 1);
    // Refused twice in one go: the second try of the same call too.
    w.relay
        .fail_next("post_rotation", problem(409, "device_set_mismatch"));
    w.relay
        .fail_next("post_rotation", problem(409, "device_set_mismatch"));
    w.e(0).sync().unwrap();
    assert_eq!(epoch(&w), 1);
    assert!(!w.e(0).rotation_stalled(), "nobody was removed: no alert");
    assert_eq!(w.relay.count("post_rotation"), 2);
    // Not at every sync, not after an hour, not in a new process either.
    w.clock.advance(ONE_DAY - 1);
    let again = w.nodes[0].reopen(&w.relay, w.clock.clone());
    again.sync().unwrap();
    assert_eq!(w.relay.count("post_rotation"), 2);
    w.clock.advance(2 * 3_600_000);
    again.sync().unwrap();
    assert_eq!(epoch(&w), 2);
}

/// Three items of device 1 that device 0 has not received, sealed under a key old enough to change,
/// while another thread of device 0 is in a sync that lasts (an upload): `sync` reads nothing.
fn rotates_without_hiding_what_was_not_read_yet(rotate: impl FnOnce(&World)) {
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    w.clock.advance(MONTH + ONE_DAY + 1);
    // Device 1 only sends: the age check of its own key is for later.
    w.e(1).flags.lock().unwrap().key_age_check_at_ms = w.clock_now() + 3_600_000;
    let ids: Vec<_> = (0..3)
        .map(|i| send(&w, 1, text(&format!("absent {i}"))))
        .collect();
    assert_eq!(epoch(&w), 1);
    {
        let _uploading = w.e(0).sync_lock.lock().unwrap();
        rotate(&w);
        assert_eq!(epoch(&w), 2, "does not wait for the upload");
    }
    w.e(0).sync().unwrap();
    for (i, id) in ids.iter().enumerate() {
        let got = w.e(0).get_item(id).unwrap().unwrap();
        assert_eq!(plain_of(&got), format!("absent {i}"));
    }
}

#[test]
fn a_rotation_during_a_long_sync_hides_nothing() {
    rotates_without_hiding_what_was_not_read_yet(|w| {
        assert!(w.e(0).sync().unwrap().already_running);
    });
    rotates_without_hiding_what_was_not_read_yet(|w| {
        w.e(0).revoke_device(&w.nodes[2].id).unwrap();
    });
}

#[test]
fn a_rotation_waits_for_the_thread_that_reads_the_log() {
    let w = two_members_with_a_fresh_key();
    w.clock.advance(MONTH + ONE_DAY + 1);
    let reading = w.e(0).log_lock.lock().unwrap();
    let e0 = w.nodes[0].engine.clone();
    let rotating = std::thread::spawn(move || e0.run_due_rotation());
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(epoch(&w), 1);
    drop(reading);
    rotating.join().unwrap();
    assert_eq!(epoch(&w), 2);
}

#[test]
fn a_periodic_rotation_is_not_taken_for_the_removal_of_an_unverified_device() {
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    forget_member(&w, 0, 2);
    // Member 1 replaces the key while member 0 tries to remove the device it does not know.
    let e1 = w.nodes[1].engine.clone();
    during_nth_read(&w, 1, move || {
        assert!(e1.rotate_for_test());
    });
    assert!(w.e(0).revoke_device(&w.nodes[2].id).is_err());
    assert_eq!(epoch(&w), 2);
}

/// Device `i` does not know device `gone` (it was away when that one joined).
fn forget_member(w: &World, i: usize, gone: usize) {
    w.e(i)
        .with_crypto(|c, db, _| {
            let mut trust = TrustStore::new(&w.space_id, &w.nodes[i].public, 1)?;
            for (j, n) in w.nodes.iter().enumerate() {
                if j != i && j != gone {
                    trust.add_verified_peer(&n.public)?;
                }
            }
            c.trust = trust;
            Engine::persist_crypto(c, db)
        })
        .unwrap();
}

#[test]
fn a_full_resync_follows_a_rotation_signed_by_a_device_whose_sponsor_left() {
    // While device 0 is away: 2 pairs 3, 1 removes 2, then 3 replaces the key.
    let w = World::new(4, 4);
    for i in 0..4 {
        w.e(i).sync().unwrap();
    }
    forget_member(&w, 0, 3);
    let sponsor = DeviceKeys::from_secrets(&w.nodes[2].seed, &w.nodes[2].x).unwrap();
    let cert = sponsor
        .sign_device_cert(&w.space_id, &w.nodes[3].public, T0 as u64)
        .unwrap()
        .to_bytes()
        .unwrap();
    w.relay.set_certificate(&w.nodes[3].id, cert);
    w.e(1).revoke_device(&w.nodes[2].id).unwrap();
    w.e(3).sync().unwrap();
    assert!(w.e(3).rotate_for_test());
    assert_eq!(epoch(&w), 3);

    w.e(0).full_resync().unwrap();

    let id = send(&w, 0, text("de retour"));
    w.e(3).sync().unwrap();
    assert_eq!(
        plain_of(&w.e(3).get_item(&id).unwrap().unwrap()),
        "de retour"
    );
}

#[test]
fn a_full_resync_follows_a_rotation_signed_by_a_device_that_joined_meanwhile() {
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    forget_member(&w, 0, 2);
    w.clock.advance(MONTH + ONE_DAY + 1);
    w.e(2).sync().unwrap();
    assert_eq!(epoch(&w), 2);

    w.e(0).full_resync().unwrap();

    let id = send(&w, 0, text("de retour"));
    w.e(2).sync().unwrap();
    assert_eq!(
        plain_of(&w.e(2).get_item(&id).unwrap().unwrap()),
        "de retour"
    );
}

#[test]
fn the_key_of_an_item_state_kept_raw_is_not_discarded() {
    let w = two_members_with_a_fresh_key();
    w.e(0)
        .store
        .tx(|db| db.put_pending_state("5e1f0c2a-7b3d-4e8f-9a61-0c2d4e6f8a10", 1, 7, b"raw"))
        .unwrap();
    let epochs = w.e(0).store.read(|db| db.raw_envelope_epochs()).unwrap();
    assert_eq!(epochs, vec![7]);
}

#[test]
fn a_clock_set_back_does_not_stop_the_periodic_rotation() {
    let w = World::new(2, 2);
    // First looks at the key with a clock a year ahead.
    w.clock.advance(365 * ONE_DAY);
    w.e(0).sync().unwrap();
    w.clock.advance(-365 * ONE_DAY);
    w.e(0).sync().unwrap();
    assert_eq!(epoch(&w), 1);
    w.clock.advance(MONTH + ONE_DAY + 1);
    w.e(0).sync().unwrap();
    assert_eq!(epoch(&w), 2);
}

#[test]
fn no_periodic_rotation_while_this_device_is_leaving_or_blocked() {
    let w = two_members_with_a_fresh_key();
    w.clock.advance(MONTH + ONE_DAY + 1);
    write_marker(w.e(0), b"requested", Some(T0));
    w.e(0).run_due_rotation();
    mark_blocked(w.e(1), Blocked::Revoked);
    w.e(1).run_due_rotation();
    assert_eq!(w.relay.count("post_rotation"), 0);
}

#[test]
fn no_automatic_rotation_while_not_found_revoked_or_blocked() {
    for blocked in [
        Some(Blocked::NotFound),
        Some(Blocked::Revoked),
        Some(Blocked::UpdateRequired { update_url: None }),
    ] {
        let w = after_a_departure();
        w.e(0).sync().unwrap();
        match blocked.clone().unwrap() {
            Blocked::NotFound => mark_not_found(w.e(0)),
            other => mark_blocked(w.e(0), other),
        }
        w.clock.advance(31_000);
        let _ = w.e(0).sync();
        w.e(0).run_due_rotation();
        assert_eq!(w.relay.count("post_rotation"), 0, "{blocked:?}");
        assert_eq!(epoch(&w), 1, "{blocked:?}");
        assert_eq!(w.e(0).blocked(), blocked);
        assert_intact(w.e(0), 0);
    }
}

#[test]
fn the_rotation_failures_are_forgotten_once_no_rotation_is_owed() {
    let w = after_a_departure();
    w.e(0).sync().unwrap();
    w.clock.advance(31_000);
    w.relay
        .fail_next("post_rotation", RelayError::Network("coupure".into()));
    w.e(0).sync().unwrap();
    assert_eq!(w.e(0).flags.lock().unwrap().rotation_failures, 1);
    // Member 1 rotates meanwhile.
    w.e(1).sync().unwrap();
    w.clock.advance(31_000);
    w.e(1).sync().unwrap();
    assert_eq!(epoch(&w), 2);

    // The next session of member 0 says that nothing is owed any more.
    w.e(0).drop_session();
    w.e(0).ensure_session().unwrap();

    let f = w.e(0).flags.lock().unwrap();
    assert_eq!(
        (
            f.rotation_failures,
            f.rotation_due_at_ms,
            f.rotation_required
        ),
        (0, None, false)
    );
}

// A `403 revoked` from the challenge route (§7.9.1)

#[test]
fn a_403_revoked_from_the_challenge_route_is_not_a_proof() {
    let w = pair_with_item();
    w.relay.fail_next("auth_challenge", problem(403, "revoked"));
    assert_eq!(w.e(1).leave_space().unwrap(), O::Refused(R::Unexpected));
    assert_eq!(leave_state(w.e(1)), None);
    assert_intact(w.e(1), 1);
    assert_eq!(w.e(1).blocked(), None, "not blocked either");
    assert!(!w.e(1).can_erase_without_proof());
    assert_eq!(w.relay.count("leave_space"), 0);

    // The same answer to a deletion and to a verification: nothing erased.
    let w = alone_after_last_device();
    w.relay.fail_next("auth_challenge", problem(403, "revoked"));
    assert_eq!(w.e(0).delete_space().unwrap(), O::Refused(R::Unexpected));
    assert_intact(w.e(0), 1);
    let w = pair_with_item();
    write_marker(w.e(1), b"requested", Some(T0));
    w.relay.fail_next("auth_challenge", problem(403, "revoked"));
    assert_eq!(
        w.e(1).continue_departure().unwrap(),
        O::Refused(R::Unexpected)
    );
    assert_intact(w.e(1), 1);

    // The ordinary session of the engine does not take it for a revocation.
    let w = pair_with_item();
    w.e(1).drop_session();
    w.relay.fail_next("auth_challenge", problem(403, "revoked"));
    assert!(w.e(1).sync().is_err());
    assert_eq!(w.e(1).blocked(), None);
    assert_eq!(
        w.e(1).store.read(|db| db.meta_get("blocked")).unwrap(),
        None,
        "nothing persisted"
    );
    assert_intact(w.e(1), 1);
}

// The doorbell (§5.4)

/// The stop flag and the back-off counter `Engine::doorbell_round` is driven with.
fn doorbell_state() -> (std::sync::atomic::AtomicBool, u32) {
    (std::sync::atomic::AtomicBool::new(false), 0)
}

/// A departure requested just now, as a gesture followed by a stop would leave it: within the
/// 15 minutes during which the request may be sent again.
fn write_recent_marker(e: &Engine) {
    write_marker(e, b"requested", Some(T0));
}

/// The departure marker written by [`write_recent_marker`] is still there, with its date:
/// whatever the relay said, nothing was erased and nothing was cancelled.
fn assert_marker_kept(e: &Engine) {
    assert!(requested(e), "the departure marker was kept");
    assert_eq!(
        e.store.read(|db| db.meta_get("departure_since")).unwrap(),
        Some(T0.to_string().into_bytes()),
        "with its date"
    );
}

#[test]
fn a_not_found_met_elsewhere_does_not_end_the_doorbell_and_it_comes_back_with_the_relay() {
    let w = pair_with_item();
    write_recent_marker(w.e(1));
    let (stop, mut attempt) = doorbell_state();
    // A synchronisation meets a relay whose volume is not mounted yet.
    w.relay.uninitialize();
    assert!(w.e(1).sync().is_err());
    assert_eq!(w.e(1).blocked(), Some(Blocked::NotFound));

    // The doorbell starts within the minute: it does not give up, it waits at least that
    // minute (and not much more), without any request.
    let calls = w.relay.with(|s| s.calls.len());
    let wait = w
        .e(1)
        .doorbell_round(&stop, &mut attempt)
        .expect("the doorbell goes on");
    assert_eq!(wait, 60_000, "the first answer: the minute, no more");
    assert_eq!(w.relay.with(|s| s.calls.len()), calls, "no request yet");

    // The relay is back; the wait has passed. Nobody told the doorbell.
    w.relay.with(|s| s.initialized = true);
    w.clock.advance(i64::try_from(wait).unwrap());
    let next = w.e(1).doorbell_round(&stop, &mut attempt);

    assert!(next.is_some(), "connected, then closed by the double");
    assert_eq!(w.e(1).blocked(), None);
    assert_eq!(w.relay.count("open_wake"), 1, "the doorbell is open again");
    assert_intact(w.e(1), 1);
    assert_marker_kept(w.e(1));
}

#[test]
fn a_doorbell_that_still_finds_nothing_asks_again_with_a_fresh_session_and_never_erases() {
    let w = pair_with_item();
    write_recent_marker(w.e(1));
    let (stop, mut attempt) = doorbell_state();
    w.relay.uninitialize();

    // The session in hand is still valid: the doorbell meets the empty relay when it connects.
    let first = w.e(1).doorbell_round(&stop, &mut attempt).unwrap();
    assert!(first >= 60_000);
    assert_eq!(w.relay.count("open_wake"), 1);
    assert_eq!(w.e(1).blocked(), Some(Blocked::NotFound));

    // Back too soon (the app starts the doorbell again): no request.
    let calls = w.relay.with(|s| s.calls.len());
    w.clock.advance(30_000);
    let again = w.e(1).doorbell_round(&stop, &mut attempt).unwrap();
    assert!(again >= 60_000);
    assert_eq!(w.relay.with(|s| s.calls.len()), calls);

    // A minute after the last answer: asked again, from a fresh challenge.
    w.clock.advance(30_000);
    let challenges = w.relay.count("auth_challenge");
    let later = w.e(1).doorbell_round(&stop, &mut attempt).unwrap();
    assert!(later >= 60_000);
    assert_eq!(w.relay.count("auth_challenge"), challenges + 1);
    assert_eq!(w.e(1).blocked(), Some(Blocked::NotFound));
    assert_intact(w.e(1), 1);
    assert_marker_kept(w.e(1));
    assert_eq!(
        w.e(1).store.read(|db| db.meta_get("blocked")).unwrap(),
        None
    );
}

#[test]
fn the_doorbell_goes_on_after_a_4004_when_the_fresh_session_says_member() {
    let w = pair_with_item();
    write_recent_marker(w.e(1));
    let (stop, mut attempt) = doorbell_state();
    w.relay.close_next_doorbell(4004);
    let sessions = w.relay.count("auth_session");

    let wait = w
        .e(1)
        .doorbell_round(&stop, &mut attempt)
        .expect("a fresh session said: still a member");

    assert!(wait <= 1000, "the normal delay of a first attempt: {wait}");
    assert_eq!(
        w.relay.count("auth_session"),
        sessions + 1,
        "the 4004 was verified by a fresh session"
    );
    assert_eq!(attempt, 1);
    // The loop starts again by itself.
    let second = w.e(1).doorbell_round(&stop, &mut attempt);
    assert!(second.is_some());
    assert_eq!(w.relay.count("open_wake"), 2, "connected a second time");
    assert_eq!(w.e(1).blocked(), None);
    assert_intact(w.e(1), 1);
    assert_marker_kept(w.e(1));
}

#[test]
fn the_doorbell_stops_after_a_4004_only_once_a_fresh_session_has_not_found_the_space() {
    let w = pair_with_item();
    write_recent_marker(w.e(1));
    let (stop, mut attempt) = doorbell_state();
    w.relay.close_next_doorbell(4004);
    let relay = w.relay.clone();
    // The relay loses its space while the connection is up (the catch-up after `ready`).
    w.relay.during_next("events", move || relay.uninitialize());

    assert_eq!(w.e(1).doorbell_round(&stop, &mut attempt), None);

    assert_eq!(w.e(1).blocked(), Some(Blocked::NotFound));
    assert_intact(w.e(1), 1);
    assert_marker_kept(w.e(1));
    assert_eq!(
        w.e(1).store.read(|db| db.meta_get("blocked")).unwrap(),
        None
    );
}

/// A `4004`, then a check of the membership that meets `fault`: the doorbell goes on with the
/// normal back-off, connects again, and nothing is blocked nor erased.
fn doorbell_goes_on_after_a_4004_and(fault: RelayError) {
    let w = pair_with_item();
    write_recent_marker(w.e(1));
    let (stop, mut attempt) = doorbell_state();
    w.relay.close_next_doorbell(4004);
    // The connection is up and closed at once; the fresh session that follows meets the fault.
    w.relay.fail_next("auth_challenge", fault);
    let sessions = w.relay.count("auth_session");

    let wait = w
        .e(1)
        .doorbell_round(&stop, &mut attempt)
        .expect("the doorbell goes on");

    assert!(wait <= 1000, "the normal delay of a first attempt: {wait}");
    assert_eq!(attempt, 1);
    assert_eq!(w.relay.count("auth_session"), sessions, "the check failed");
    assert_eq!(w.e(1).blocked(), None);
    assert_intact(w.e(1), 1);
    assert_marker_kept(w.e(1));

    // Next turn: a session opens again and the doorbell connects a second time.
    assert!(w.e(1).doorbell_round(&stop, &mut attempt).is_some());
    assert_eq!(w.relay.count("open_wake"), 2);
    assert_eq!(w.e(1).blocked(), None);
    assert_intact(w.e(1), 1);
    assert_marker_kept(w.e(1));
}

#[test]
fn the_doorbell_goes_on_after_a_4004_when_the_fresh_session_is_transient() {
    doorbell_goes_on_after_a_4004_and(problem(503, "unavailable"));
    doorbell_goes_on_after_a_4004_and(RelayError::Network("coupure".into()));
}

#[test]
fn the_doorbell_goes_on_after_a_4004_when_the_fresh_session_answers_something_unexpected() {
    // A `403` of a proxy (no `revoked` code), a `422`: on a live space, not a reason to stop.
    doorbell_goes_on_after_a_4004_and(problem(403, "forbidden"));
    doorbell_goes_on_after_a_4004_and(problem(422, "validation_failed"));
}

#[test]
fn the_not_found_wait_doubles_up_to_half_an_hour_and_never_drops_below_the_minute() {
    use super::engine::{not_found_ceiling_ms, not_found_wait_ms};
    let ceilings: Vec<u64> = (1..=8).map(not_found_ceiling_ms).collect();
    assert_eq!(
        ceilings,
        [60_000, 120_000, 240_000, 480_000, 960_000, 1_800_000, 1_800_000, 1_800_000]
    );
    assert_eq!(not_found_ceiling_ms(0), 60_000);
    assert_eq!(not_found_ceiling_ms(u32::MAX), 1_800_000);
    for streak in [0, 1, 2, 3, 6, 50, u32::MAX] {
        let c = not_found_ceiling_ms(streak);
        for _ in 0..50 {
            let w = not_found_wait_ms(streak);
            assert!(w <= c && w >= 60_000 && w >= c / 4 * 3, "{streak}: {w}");
        }
    }
}

#[test]
fn consecutive_not_found_answers_slow_the_doorbell_down_until_a_session_opens() {
    let w = pair_with_item();
    write_recent_marker(w.e(1));
    let (stop, mut attempt) = doorbell_state();
    w.relay.uninitialize();

    // Every turn asks the relay, hears "not found", and waits longer than the one before.
    let mut ceiling = 30_000;
    for turn in 1..=8 {
        let challenges = w.relay.count("auth_challenge");
        let wait = w.e(1).doorbell_round(&stop, &mut attempt).unwrap();
        if turn > 1 {
            assert_eq!(
                w.relay.count("auth_challenge"),
                challenges + 1,
                "turn {turn}"
            );
        }
        ceiling = (ceiling * 2).min(1_800_000);
        assert!(
            ((ceiling / 4 * 3).max(60_000)..=ceiling).contains(&wait),
            "turn {turn}: {wait} for {ceiling}"
        );
        assert_eq!(w.e(1).blocked(), Some(Blocked::NotFound));
        w.clock.advance(i64::try_from(wait).unwrap());
    }
    assert_eq!(ceiling, 1_800_000, "capped at half an hour");

    // The turn after that still waits at most half an hour. Asked again too soon (the app
    // restarts the doorbell), the next one makes no request and waits no longer.
    let capped = w.e(1).doorbell_round(&stop, &mut attempt).unwrap();
    assert!((1_350_000..=1_800_000).contains(&capped), "{capped}");
    let calls = w.relay.with(|s| s.calls.len());
    w.clock.advance(1_000);
    let capped_again = w.e(1).doorbell_round(&stop, &mut attempt).unwrap();
    assert!((1_350_000..=1_800_000).contains(&capped_again));
    assert_eq!(w.relay.with(|s| s.calls.len()), calls, "no request");

    // The relay is back: a session opens, the doorbell connects, the count starts over.
    w.relay.with(|s| s.initialized = true);
    w.clock.advance(61_000);
    assert!(w.e(1).doorbell_round(&stop, &mut attempt).is_some());
    assert_eq!(w.e(1).blocked(), None);
    assert_eq!(
        w.relay.count("open_wake"),
        2,
        "the failed call and this one"
    );

    // And empty again: the first answer waits the minute again, not the half hour.
    w.relay.uninitialize();
    w.clock.advance(61_000);
    let wait = w.e(1).doorbell_round(&stop, &mut attempt).unwrap();
    assert_eq!(wait, 60_000);
    assert_eq!(w.e(1).blocked(), Some(Blocked::NotFound));
    assert_intact(w.e(1), 1);
    assert_marker_kept(w.e(1));
}

/// The "not found" streak of the back-off, as the engine counts it now.
fn not_found_streak(e: &Engine) -> u32 {
    e.flags.lock().unwrap().not_found_streak
}

/// Waits (up to 10 s) for a condition that other threads bring about, looking at it every 5 ms.
fn wait_for(what: &str, cond: impl Fn() -> bool) {
    let started = std::time::Instant::now();
    while !cond() {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "never happened: {what}"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn a_wait_after_not_found_ends_as_soon_as_a_session_opens_elsewhere() {
    use super::engine::DoorbellWait;
    let w = pair_with_item();
    write_recent_marker(w.e(1));
    let (stop, mut attempt) = doorbell_state();
    w.relay.uninitialize();
    let wait = w.e(1).doorbell_turn(&stop, &mut attempt).unwrap();
    assert!(wait.after_not_found);
    assert!(wait.ms >= 60_000);
    assert_eq!(not_found_streak(w.e(1)), 1);

    // The foreground `sync` finds the relay back after a minute and opens a session, at the
    // third slice of the wait.
    let mut slices = 0;
    w.e(1).doorbell_pause(&stop, &wait, &mut |ms| {
        assert_eq!(ms, 100, "slices of 100 ms");
        slices += 1;
        if slices == 3 {
            w.relay.with(|s| s.initialized = true);
            w.clock.advance(60_000);
            w.e(1).ensure_session().unwrap();
            assert_eq!(w.e(1).blocked(), None);
        }
    });
    assert_eq!(slices, 3, "the wait ended with the state it was about");
    assert_eq!(not_found_streak(w.e(1)), 0);

    // The next turn connects at once; nothing was erased.
    let opened = w.relay.count("open_wake");
    assert!(w.e(1).doorbell_turn(&stop, &mut attempt).is_some());
    assert_eq!(w.relay.count("open_wake"), opened + 1);
    assert_intact(w.e(1), 1);
    assert_marker_kept(w.e(1));

    // A wait that is not about a "not found" is not cut short by a session: whole.
    let plain = DoorbellWait {
        ms: 1_050,
        after_not_found: false,
    };
    let mut total = 0;
    w.e(1).doorbell_pause(&stop, &plain, &mut |ms| total += ms);
    assert_eq!(total, 1_050);
}

#[test]
fn a_wait_after_not_found_lasts_the_whole_time_while_the_relay_still_finds_nothing() {
    let w = pair_with_item();
    let (stop, mut attempt) = doorbell_state();
    w.relay.uninitialize();
    let wait = w.e(1).doorbell_turn(&stop, &mut attempt).unwrap();

    let mut total = 0;
    w.e(1).doorbell_pause(&stop, &wait, &mut |ms| total += ms);

    assert_eq!(total, wait.ms);
    assert_eq!(w.e(1).blocked(), Some(Blocked::NotFound));
}

#[test]
fn a_wait_after_not_found_ends_when_the_device_is_erased_or_blocked_and_stop_is_honoured() {
    let w = pair_with_item();
    let (stop, mut attempt) = doorbell_state();
    w.relay.uninitialize();
    let wait = w.e(1).doorbell_turn(&stop, &mut attempt).unwrap();

    // Revoked elsewhere: the next turn must learn it (and end the doorbell).
    let mut slices = 0;
    w.e(1).doorbell_pause(&stop, &wait, &mut |_| {
        slices += 1;
        if slices == 2 {
            mark_blocked(w.e(1), Blocked::Revoked);
        }
    });
    assert_eq!(slices, 2);
    assert_eq!(w.e(1).doorbell_turn(&stop, &mut attempt), None);

    // Stop asked meanwhile.
    let w = pair_with_item();
    let (stop, mut attempt) = doorbell_state();
    w.relay.uninitialize();
    let wait = w.e(1).doorbell_turn(&stop, &mut attempt).unwrap();
    let mut slices = 0;
    w.e(1).doorbell_pause(&stop, &wait, &mut |_| {
        slices += 1;
        if slices == 4 {
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    });
    assert_eq!(slices, 4);

    // The device is erased: the wait ends, and the turn after it ends the doorbell.
    let w = pair_with_item();
    let (stop, mut attempt) = doorbell_state();
    w.relay.uninitialize();
    let wait = w.e(1).doorbell_turn(&stop, &mut attempt).unwrap();
    let mut slices = 0;
    w.e(1).doorbell_pause(&stop, &wait, &mut |_| {
        slices += 1;
        if slices == 1 {
            w.e(1).erase_without_proof().unwrap();
        }
    });
    assert_eq!(slices, 1);
    assert_eq!(w.e(1).doorbell_turn(&stop, &mut attempt), None);
}

#[test]
fn a_second_doorbell_loop_waits_for_the_first_and_never_runs_beside_it() {
    use std::sync::atomic::Ordering;
    let w = World::new(2, 2);
    let e = w.nodes[1].engine.clone();
    let stop1 = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (b, s) = (e.clone(), stop1.clone());
    let first = std::thread::spawn(move || b.run_doorbell(&s));
    wait_for("the first loop connects", || {
        w.relay.count("open_wake") >= 1
    });
    assert!(
        e.doorbell_gate.try_lock().is_err(),
        "the running loop holds the gate"
    );

    // A second call, with the first one still running: it waits, and connects to nothing.
    let stop2 = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (b, s) = (e.clone(), stop2.clone());
    let second = std::thread::spawn(move || b.run_doorbell(&s));
    wait_for("the second call waits", || {
        e.doorbell_waiting.load(Ordering::SeqCst) == 1
    });
    assert!(!first.is_finished());
    assert!(!second.is_finished(), "it does not return at once");

    // The first loop ends: the second one takes over, on its own.
    stop1.store(true, Ordering::SeqCst);
    first.join().unwrap();
    let opened = w.relay.count("open_wake");
    wait_for("the second loop connects", || {
        w.relay.count("open_wake") > opened
    });
    assert_eq!(e.doorbell_waiting.load(Ordering::SeqCst), 0);
    assert!(e.doorbell_gate.try_lock().is_err(), "held by the second");
    assert!(!second.is_finished());
    stop2.store(true, Ordering::SeqCst);
    second.join().unwrap();
    assert!(e.doorbell_gate.try_lock().is_ok(), "released at the end");
}

#[test]
fn a_second_doorbell_loop_told_to_stop_while_it_waits_never_connects() {
    use std::sync::atomic::Ordering;
    let w = World::new(2, 2);
    let e = w.nodes[1].engine.clone();
    // A loop is running (the gate is held, as `run_doorbell` holds it).
    let gate = e.doorbell_gate.lock().unwrap();
    let (challenges, opened) = (w.relay.count("auth_challenge"), w.relay.count("open_wake"));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (b, s) = (e.clone(), stop.clone());
    let waiting = std::thread::spawn(move || b.run_doorbell(&s));
    wait_for("the call waits", || {
        e.doorbell_waiting.load(Ordering::SeqCst) == 1
    });
    assert_eq!(w.relay.count("open_wake"), opened, "no connection");
    assert_eq!(w.relay.count("auth_challenge"), challenges, "no session");

    stop.store(true, Ordering::SeqCst);
    waiting.join().unwrap();

    assert_eq!(e.doorbell_waiting.load(Ordering::SeqCst), 0);
    assert_eq!(w.relay.count("open_wake"), opened, "it never connected");
    assert_eq!(w.relay.count("auth_challenge"), challenges);
    drop(gate);
    assert!(e.doorbell_gate.try_lock().is_ok());
}

#[test]
fn the_not_found_streak_starts_over_after_the_identity_is_forgotten_and_after_a_new_provisioning() {
    let w = pair_with_item();
    write_recent_marker(w.e(1));
    let stale = w.e(1).active().unwrap();
    mark_not_found(w.e(1));
    mark_not_found(w.e(1));
    assert_eq!(not_found_streak(w.e(1)), 2);

    w.e(1).erase_without_proof().unwrap();
    assert!(!w.e(1).is_provisioned());
    assert_eq!(not_found_streak(w.e(1)), 0, "forgotten with the identity");
    assert_eq!(w.e(1).blocked(), None);

    provision_fresh(w.e(1));
    assert_eq!(not_found_streak(w.e(1)), 0, "a new device starts from zero");
    assert_eq!(w.e(1).blocked(), None);
    // A late answer of the old identity counts for nothing in the new one.
    w.e(1).set_not_found(&stale);
    assert_eq!(not_found_streak(w.e(1)), 0);
    // And the first answer for the new identity is the first of a streak: the minute.
    mark_not_found(w.e(1));
    assert_eq!(not_found_streak(w.e(1)), 1);
    assert_eq!(super::engine::not_found_ceiling_ms(1), 60_000);
}

/// The identity is replaced while `authed` renews the session after a `session_expired`, and
/// the second call then gets `second`: it is read for the identity the request was made for,
/// and marks nothing in the one that replaced it. Nothing is erased on this path.
fn the_second_call_of_authed_marks_nothing_for_a_replaced_identity(second: RelayError) {
    let w = pair_with_item();
    let e1 = w.nodes[1].engine.clone();
    let relay = w.relay.clone();
    w.relay
        .fail_next("rename_device", problem(401, "session_expired"));
    w.relay.fail_next("rename_device", second);
    // The first call returns `session_expired`; the replacement lands during the second one,
    // after the session was renewed, before its answer is read.
    w.relay.during_next("rename_device", move || {
        relay.during_next("rename_device", move || {
            mark_not_found(&e1);
            e1.erase_without_proof().unwrap();
            provision_fresh(&e1);
        });
    });
    let me = w.nodes[1].id.clone();
    let sessions = w.relay.count("auth_session");

    assert!(w.e(1).rename_device(&me, "Nouveau nom").is_err());

    assert_eq!(w.relay.count("auth_session"), sessions + 1, "renewed once");
    assert_eq!(w.relay.count("rename_device"), 2, "both calls were made");
    assert!(w.e(1).is_provisioned());
    assert_eq!(w.e(1).blocked(), None);
    assert_eq!(not_found_streak(w.e(1)), 0);
    assert_eq!(
        w.e(1).store.read(|db| db.meta_get("blocked")).unwrap(),
        None
    );
    assert!(!w.e(1).can_erase_without_proof(), "no verdict either");
}

#[test]
fn the_second_call_of_authed_marks_nothing_for_an_identity_replaced_during_the_renewal() {
    the_second_call_of_authed_marks_nothing_for_a_replaced_identity(problem(
        409,
        "space_not_initialized",
    ));
    the_second_call_of_authed_marks_nothing_for_a_replaced_identity(problem(403, "revoked"));
}

// A late answer of an erased identity (§7.9.6)

#[test]
fn a_late_answer_of_an_erased_identity_never_marks_the_identity_that_replaced_it() {
    let w = pair_with_item();
    let stale = w.e(1).active().unwrap();
    mark_not_found(w.e(1));
    w.e(1).erase_without_proof().unwrap();
    provision_fresh(w.e(1));
    assert!(w.e(1).is_provisioned());

    w.e(1).set_blocked(&stale, Blocked::Revoked);
    w.e(1)
        .set_blocked(&stale, Blocked::UpdateRequired { update_url: None });
    w.e(1).set_not_found(&stale);

    assert_eq!(w.e(1).blocked(), None);
    assert_eq!(
        w.e(1).store.read(|db| db.meta_get("blocked")).unwrap(),
        None
    );
    assert!(!w.e(1).can_erase_without_proof(), "no verdict either");
    // The live identity is still marked normally.
    mark_blocked(w.e(1), Blocked::Revoked);
    assert_eq!(w.e(1).blocked(), Some(Blocked::Revoked));
}

#[test]
fn a_403_answering_a_request_of_an_erased_identity_does_not_block_its_successor() {
    let w = pair_with_item();
    let e1 = w.nodes[1].engine.clone();
    w.relay.fail_next("rename_device", problem(403, "revoked"));
    w.relay.during_next("rename_device", move || {
        // The erasure and a new provisioning land while the request is in flight.
        mark_not_found(&e1);
        e1.erase_without_proof().unwrap();
        provision_fresh(&e1);
    });
    let me = w.nodes[1].id.clone();

    assert!(w.e(1).rename_device(&me, "Nouveau nom").is_err());

    assert!(w.e(1).is_provisioned());
    assert_eq!(w.e(1).blocked(), None);
    assert_eq!(
        w.e(1).store.read(|db| db.meta_get("blocked")).unwrap(),
        None
    );
}

#[test]
fn the_answer_after_a_session_renewal_marks_the_device_like_the_first_one_and_erases_nothing() {
    let marker = |e: &Engine| e.store.read(|db| db.meta_get("blocked")).unwrap();

    // `403 revoked` at the second call: REVOKED, persisted, data kept.
    let w = pair_with_item();
    write_recent_marker(w.e(1));
    let me = w.nodes[1].id.clone();
    w.relay
        .fail_next("rename_device", problem(401, "session_expired"));
    w.relay.fail_next("rename_device", problem(403, "revoked"));
    let sessions = w.relay.count("auth_session");
    assert!(w.e(1).rename_device(&me, "Nouveau nom").is_err());
    assert_eq!(w.relay.count("auth_session"), sessions + 1, "renewed once");
    assert_eq!(w.e(1).blocked(), Some(Blocked::Revoked));
    assert_eq!(marker(w.e(1)).as_deref(), Some(b"revoked".as_slice()));
    assert_intact(w.e(1), 1);
    assert_marker_kept(w.e(1));

    // `409 space_not_initialized` at the second call: NOT FOUND, in memory only.
    let w = pair_with_item();
    write_recent_marker(w.e(1));
    let me = w.nodes[1].id.clone();
    w.relay
        .fail_next("rename_device", problem(401, "session_expired"));
    w.relay
        .fail_next("rename_device", problem(409, "space_not_initialized"));
    assert!(w.e(1).rename_device(&me, "Nouveau nom").is_err());
    assert_eq!(w.e(1).blocked(), Some(Blocked::NotFound));
    assert_eq!(marker(w.e(1)), None, "never written");
    assert_intact(w.e(1), 1);
    assert_marker_kept(w.e(1));
}

#[test]
fn a_late_answer_after_a_session_renewal_does_not_block_the_identity_that_replaced_it() {
    for second in [
        problem(403, "revoked"),
        problem(409, "space_not_initialized"),
    ] {
        let w = pair_with_item();
        let (e1, relay) = (w.nodes[1].engine.clone(), w.relay.clone());
        w.relay
            .fail_next("rename_device", problem(401, "session_expired"));
        w.relay.fail_next("rename_device", second);
        // The erasure and a new provisioning land while the second request is in flight.
        w.relay.during_next("rename_device", move || {
            relay.during_next("rename_device", move || {
                mark_not_found(&e1);
                e1.erase_without_proof().unwrap();
                provision_fresh(&e1);
            });
        });
        let me = w.nodes[1].id.clone();

        assert!(w.e(1).rename_device(&me, "Nouveau nom").is_err());

        assert!(w.e(1).is_provisioned());
        assert_eq!(w.e(1).blocked(), None);
        assert_eq!(
            w.e(1).store.read(|db| db.meta_get("blocked")).unwrap(),
            None
        );
    }
}

// Departures: receipt, cancellation, window

#[test]
fn t1_a_deletion_whose_receipt_appears_at_the_second_check_is_proven() {
    let w = alone_after_last_device();
    w.relay.uninitialize();
    let (relay, e) = (w.relay.clone(), w.nodes[0].engine.clone());
    // The first look at the receipt finds nothing; the deletion, whose answer was lost, shows
    // right after.
    w.relay.during_next("space_deletion_receipt", move || {
        let id: [u8; 32] = stored_deletion_id(&e).unwrap().try_into().unwrap();
        relay.add_receipt(id);
    });

    assert_eq!(w.e(0).delete_space().unwrap(), O::Erased);

    assert_eq!(w.relay.count("space_deletion_receipt"), 2);
    assert_eq!(w.relay.count("delete_space"), 0, "nothing was sent again");
    assert_erased(w.e(0));
}

#[test]
fn cancelling_during_the_fresh_session_erases_nothing_whatever_it_answers() {
    // The session answers a server error: pending, but cancelled meanwhile.
    let w = pair_with_item();
    let e1 = w.nodes[1].engine.clone();
    w.relay
        .fail_next("auth_session", problem(503, "unavailable"));
    w.relay.during_next("auth_session", move || {
        assert!(e1.cancel_departure().unwrap())
    });
    assert_eq!(w.e(1).leave_space().unwrap(), O::Cancelled);
    assert_eq!(leave_state(w.e(1)), None);
    assert!(w.e(1).departure().is_none());
    assert_eq!(w.relay.count("leave_space"), 0);
    assert_intact(w.e(1), 1);

    // The session says "revoked" (a proof of departure): nothing is erased, the device shows
    // REVOQUE and its data stay readable.
    let w = World::new(3, 3);
    for i in 0..3 {
        w.e(i).sync().unwrap();
    }
    send(&w, 0, text("avant la revocation"));
    w.e(2).sync().unwrap();
    w.e(0).revoke_device(&w.nodes[2].id).unwrap();
    let e2 = w.nodes[2].engine.clone();
    w.relay.during_next("auth_session", move || {
        assert!(e2.cancel_departure().unwrap())
    });
    assert_eq!(w.e(2).leave_space().unwrap(), O::Cancelled);
    assert_eq!(leave_state(w.e(2)), None);
    assert_intact(w.e(2), 1);
    assert_eq!(w.e(2).blocked(), Some(Blocked::Revoked));
}

#[test]
fn cancelling_while_a_deletion_turns_into_a_departure_erases_nothing() {
    let w = pair_with_item();
    let e1 = w.nodes[1].engine.clone();
    // `409 not_last_device` comes back; the user cancels before the marker is switched.
    w.relay.during_next("delete_space", move || {
        assert!(e1.cancel_departure().unwrap())
    });

    assert_eq!(w.e(1).delete_space().unwrap(), O::Cancelled);

    assert_eq!(leave_state(w.e(1)), None, "not switched to `requested`");
    assert_eq!(w.relay.count("leave_space"), 0, "no departure was tried");
    assert!(departures(&w).is_empty());
    assert!(w.e(1).departure().is_none());
    assert_intact(w.e(1), 1);
    assert!(
        stored_deletion_id(w.e(1)).is_some(),
        "kept by a cancellation"
    );
}

#[test]
fn a_departure_dated_in_the_future_only_verifies() {
    // The clock was moved back: the gesture "is" later than now, which is not a recent gesture.
    let w = pair_with_item();
    write_marker(w.e(1), b"requested", Some(T0 + 10 * MIN));
    assert_eq!(w.e(1).continue_departure().unwrap(), O::Pending(P::NotSent));
    assert_eq!(w.relay.count("leave_space"), 0);
    assert!(requested(w.e(1)));
    assert_intact(w.e(1), 1);

    let w = alone_after_last_device();
    write_marker(w.e(0), b"deleting", Some(T0 + 10 * MIN));
    assert_eq!(w.e(0).continue_departure().unwrap(), O::Pending(P::NotSent));
    assert_eq!(w.relay.count("delete_space"), 0);
    assert_eq!(
        w.relay.count("space_deletion_receipt"),
        1,
        "the receipt only"
    );
    assert!(deleting(w.e(0)));
    assert_intact(w.e(0), 1);
}

#[test]
fn a_deletion_resent_within_the_window_carries_the_same_deletion_id() {
    let w = alone_after_last_device();
    w.relay
        .fail_next("delete_space", RelayError::Network("coupure".into()));
    assert_eq!(w.e(0).delete_space().unwrap(), O::Pending(P::Network));
    let id = stored_deletion_id(w.e(0)).unwrap();
    w.clock.advance(14 * MIN);

    assert_eq!(w.e(0).continue_departure().unwrap(), O::Erased);

    let sent = w.relay.deletion_ids_sent();
    assert_eq!(
        sent.len(),
        2,
        "the failed try and the one that went through"
    );
    assert_eq!(sent[0], sent[1], "the same identifier");
    assert_eq!(sent[0].as_slice(), id.as_slice());
    assert_eq!(w.relay.only_receipt(), Some(sent[0]));
    assert_erased(w.e(0));

    // Outside the window nothing is sent again, only verified.
    let w = alone_after_last_device();
    w.relay
        .fail_next("delete_space", RelayError::Network("coupure".into()));
    assert_eq!(w.e(0).delete_space().unwrap(), O::Pending(P::Network));
    w.clock.advance(16 * MIN);
    assert_eq!(w.e(0).continue_departure().unwrap(), O::Pending(P::NotSent));
    assert_eq!(w.relay.deletion_ids_sent().len(), 1);
    assert!(deleting(w.e(0)));
    assert_intact(w.e(0), 1);
}

#[test]
fn an_attachment_over_the_relay_limit_is_refused_before_anything_is_written() {
    let w = World::new(1, 1);
    let limit = w.e(0).limits().max_blob_bytes;
    let src = w.nodes[0].dir.path().join("huge.bin");
    // Sparse file: costs nothing to create, one byte over what a blob can hold.
    let f = std::fs::File::create(&src).unwrap();
    f.set_len(limit + 1).unwrap();
    drop(f);
    let id = "00000000-0000-4000-8000-0000000000a1";
    let mut d = text("trop gros");
    d.id = Some(id.into());
    d.attachments.push(DraftAttachment {
        path: src.to_string_lossy().into_owned(),
        name: "huge.bin".into(),
        mime: "application/octet-stream".into(),
        thumbnail: None,
    });
    // The encrypted copy would go to `files/files/{id}_0.enc` (the store's files directory
    // is `files`). A directory sits there: creating the copy would fail with an I/O error,
    // so only a refusal made BEFORE the copy is created can give the size error below.
    let dest = w.nodes[0]
        .dir
        .path()
        .join("files")
        .join(crate::runtime::store::encrypted_file_name(id, 0));
    std::fs::create_dir_all(&dest).unwrap();
    let err = w.e(0).enqueue(d).unwrap_err();
    assert!(
        err.to_string().contains("larger than the relay limit"),
        "{err}"
    );
    assert!(w.e(0).list_items().unwrap().is_empty());
    // No encrypted copy was written anywhere under the files directory (recursively).
    let mut written = Vec::new();
    walk(&w.nodes[0].dir.path().join("files"), &mut written);
    assert!(written.is_empty(), "files written: {written:?}");
}

/// A draft with one file per size, written under the node's directory.
fn with_files(w: &World, node: usize, sizes: &[usize]) -> OutgoingDraft {
    let mut d = text("fichiers");
    for (i, size) in sizes.iter().enumerate() {
        let src = w.nodes[node].dir.path().join(format!("f{i}.bin"));
        std::fs::write(&src, vec![(i % 251) as u8; *size]).unwrap();
        d.attachments.push(DraftAttachment {
            path: src.to_string_lossy().into_owned(),
            name: format!("f{i}.bin"),
            mime: "application/octet-stream".into(),
            thumbnail: None,
        });
    }
    d
}

/// The refusal of `enqueue` for files over the relay's limits, and what it leaves behind: nothing.
fn assert_refused_and_nothing_left(w: &World, err: &crate::CoreError) {
    assert!(
        matches!(err, crate::CoreError::InvalidInput { reason } if reason.starts_with(crate::runtime::TOO_LARGE_FOR_RELAY)),
        "{err}"
    );
    assert!(w.e(0).list_items().unwrap().is_empty());
    assert!(w.e(0).store.read(|db| db.pending_ops()).unwrap().is_empty());
    let mut written = Vec::new();
    walk(&w.nodes[0].dir.path().join("files"), &mut written);
    assert!(written.is_empty(), "files written: {written:?}");
}

/// The relay announces new limits: the engine reads them when it opens its next session.
fn relay_limits(w: &World, change: impl FnOnce(&mut crate::runtime::transport::Limits)) {
    w.relay.with(|s| change(&mut s.limits));
    w.e(0).drop_session();
    w.e(0).ensure_session().unwrap();
}

#[test]
fn thirty_two_files_go_and_a_thirty_third_is_refused_before_anything_is_written() {
    let w = World::new(1, 1);
    w.e(0).sync().unwrap();
    assert_eq!(
        w.e(0).limits().max_blobs_per_item,
        crate::MAX_ITEM_FILES as u64
    );
    let err = w
        .e(0)
        .enqueue(with_files(&w, 0, &[10; crate::MAX_ITEM_FILES + 1]))
        .unwrap_err();
    assert_refused_and_nothing_left(&w, &err);
    let id = w
        .e(0)
        .enqueue(with_files(&w, 0, &[10; crate::MAX_ITEM_FILES]))
        .unwrap();
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::Sent);
    assert_eq!(w.relay.count("create_blob"), crate::MAX_ITEM_FILES);
}

#[test]
fn files_larger_in_all_than_the_relay_takes_are_refused_before_they_are_queued() {
    let w = World::new(1, 1);
    // A relay configured below the defaults: each file fits, both together do not.
    relay_limits(&w, |l| l.max_item_blob_bytes = 3_000);
    let err = w
        .e(0)
        .enqueue(with_files(&w, 0, &[2_000, 2_000]))
        .unwrap_err();
    assert_refused_and_nothing_left(&w, &err);
    assert_eq!(w.relay.count("create_blob"), 0);
    // What fits goes.
    let id = w.e(0).enqueue(with_files(&w, 0, &[2_000])).unwrap();
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::Sent);
}

/// Lengths of the blobs of an item, as the relay announces them.
fn blobs_on_the_relay(w: &World, node: usize, id: &str) -> Vec<u64> {
    let row = w.e(node).store.read(|db| db.item(id)).unwrap().unwrap();
    row.blobs.iter().map(|b| b.size).collect()
}

#[test]
fn the_relay_does_not_see_the_exact_size_of_the_files() {
    let w = World::new(2, 2);
    let sizes = [0, 1, 4_096, 5_000, 5_001, 70_000];
    let id = w.e(0).enqueue(with_files(&w, 0, &sizes)).unwrap();
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::Sent);
    w.e(1).sync().unwrap();
    let seen = blobs_on_the_relay(&w, 1, &id);
    assert_eq!(seen, vec![4_112, 4_112, 4_112, 5_136, 5_136, 71_712]);
    for (i, size) in sizes.iter().enumerate() {
        let idx = i as u32;
        let p = w.e(1).attachment_path(&id, idx).unwrap().unwrap();
        assert_eq!(
            std::fs::read(p).unwrap(),
            vec![(i % 251) as u8; *size],
            "{size}"
        );
        // Downloaded to the end: the requests do not tell where the file stops.
        let enc = w.e(1).store.file_path(&format!("files/{id}_{i}.enc"));
        assert_eq!(std::fs::metadata(enc).unwrap().len(), seen[i], "{size}");
        // The sender opens its own copy as well.
        let own = w.e(0).attachment_path(&id, idx).unwrap().unwrap();
        assert_eq!(std::fs::metadata(own).unwrap().len(), *size as u64);
    }
}

#[test]
fn files_that_fit_only_without_their_full_padding_still_leave() {
    let w = World::new(2, 2);
    // 70 000 bytes: 70 032 encrypted, 71 712 with the full padding.
    relay_limits(&w, |l| l.max_item_blob_bytes = 2 * 70_100);
    let id = w
        .e(0)
        .enqueue(with_files(&w, 0, &[70_000, 70_000]))
        .unwrap();
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::Sent);
    relay_limits(&w, |l| l.max_item_blob_bytes = 2 * 70_032);
    let exact = w
        .e(0)
        .enqueue(with_files(&w, 0, &[70_000, 70_000]))
        .unwrap();
    assert_eq!(w.e(0).dispatch(&exact).unwrap(), DispatchOutcome::Sent);
    w.e(1).sync().unwrap();
    let reduced = blobs_on_the_relay(&w, 1, &id);
    assert!(
        reduced.iter().all(|b| (70_033..=70_100).contains(b)),
        "{reduced:?}"
    );
    assert_eq!(blobs_on_the_relay(&w, 1, &exact), vec![70_032, 70_032]);
    for id in [&id, &exact] {
        let p = w.e(1).attachment_path(id, 1).unwrap().unwrap();
        assert_eq!(std::fs::read(p).unwrap(), vec![1u8; 70_000]);
    }
}

#[test]
fn a_relay_that_takes_more_files_than_the_default_gets_them() {
    let w = World::new(1, 1);
    relay_limits(&w, |l| l.max_blobs_per_item = 40);
    let id = w.e(0).enqueue(with_files(&w, 0, &[10; 40])).unwrap();
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::Sent);
    relay_limits(&w, |l| l.max_blobs_per_item = 2);
    let err = w.e(0).enqueue(with_files(&w, 0, &[10; 3])).unwrap_err();
    assert!(
        err.to_string()
            .contains(crate::runtime::TOO_LARGE_FOR_RELAY),
        "{err}"
    );
}

#[test]
fn an_item_queued_before_the_relay_lowered_its_limits_fails_without_uploading() {
    let w = World::new(1, 1);
    w.e(0).sync().unwrap();
    let id = w.e(0).enqueue(with_files(&w, 0, &[2_000, 2_000])).unwrap();
    relay_limits(&w, |l| l.max_item_blob_bytes = 3_000);
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::Failed);
    assert_eq!(w.relay.count("create_blob"), 0);
    assert_eq!(w.relay.count("post_item"), 0);
    // Kept in the feed as failed, out of the queue, its uploads forgotten.
    assert_eq!(
        w.e(0).get_item(&id).unwrap().unwrap().send_status,
        Some(SendStatus::Failed)
    );
    assert!(w.e(0).store.read(|db| db.pending_ops()).unwrap().is_empty());
}

#[test]
fn an_item_the_relay_refuses_as_too_large_is_marked_failed_and_leaves_the_queue() {
    // What the relay answers when the engine did not know its limits (an older build queued it).
    let w = World::new(1, 1);
    w.e(0).sync().unwrap();
    let id = w.e(0).enqueue(with_files(&w, 0, &[2_000, 2_000])).unwrap();
    w.relay.with(|s| s.limits.max_item_blob_bytes = 3_000);
    assert_eq!(w.e(0).dispatch(&id).unwrap(), DispatchOutcome::Failed);
    assert_eq!(w.relay.count("post_item"), 1);
    assert_eq!(
        w.e(0).get_item(&id).unwrap().unwrap().send_status,
        Some(SendStatus::Failed)
    );
    assert!(w.e(0).store.read(|db| db.pending_ops()).unwrap().is_empty());
    // Its blobs are released on the relay (they would be purged as orphans anyway).
    assert_eq!(w.relay.count("delete_blob"), 2);
}

#[path = "removal_tests.rs"]
mod attachment_removal;

#[path = "read_tests.rs"]
mod read_state;

#[path = "cleanup_tests.rs"]
mod automatic_cleanup;

#[path = "contacts_maintenance_tests.rs"]
mod contacts_maintenance;

#[path = "migration_tests.rs"]
mod relay_migration;

// ---------------------------------------------------------------------------
// Activity of the devices (`last_seen_at` of `GET /v1/devices`, api-v1 §4.3)
// ---------------------------------------------------------------------------

fn last_seen(e: &Engine, device_id: &str) -> Option<i64> {
    e.list_devices()
        .unwrap()
        .into_iter()
        .find(|d| d.id == device_id)
        .unwrap()
        .last_seen_at_ms
}

const ACTIVITY_REFRESH_MS: i64 = 5 * 60_000;

fn name_and_platform(e: &Engine, device_id: &str) -> (String, String) {
    let d = e
        .list_devices()
        .unwrap()
        .into_iter()
        .find(|d| d.id == device_id)
        .unwrap();
    (d.name, d.platform)
}

#[test]
fn a_member_the_pairing_did_not_name_gets_the_name_the_relay_lists() {
    // The relay serves a device the events since its arrival only: it never sees the
    // `device_added` of the members that were there before it.
    let w = World::new(3, 3);
    let (a, b) = (w.nodes[0].id.clone(), w.nodes[1].id.clone());
    w.e(2).sync().unwrap();
    assert_eq!(
        name_and_platform(w.e(2), &a),
        ("Appareil 0".to_owned(), "android".to_owned())
    );
    assert_eq!(
        name_and_platform(w.e(2), &b),
        ("Appareil 1".to_owned(), "android".to_owned())
    );
}

#[test]
fn the_relay_list_never_renames_a_member_that_has_a_name() {
    let w = World::new(2, 2);
    let id = w.nodes[1].id.clone();
    w.e(0).sync().unwrap();
    w.e(0)
        .apply_event(&Event {
            seq: w.relay.head() + 1,
            at_ms: T0,
            data: EventData::DeviceUpdated {
                device_id: id.clone(),
                name: "Tablette".into(),
            },
        })
        .unwrap();
    w.clock.advance(ACTIVITY_REFRESH_MS);
    w.e(0).refresh_devices().unwrap();
    assert_eq!(name_and_platform(w.e(0), &id).0, "Tablette");
}

#[test]
fn the_time_of_pairing_is_not_an_activity() {
    let w = World::new(2, 2);
    // Provisioned, never synced: nothing is known about anybody.
    for n in &w.nodes {
        assert_eq!(last_seen(w.e(0), &n.id), None);
    }
}

#[test]
fn last_seen_is_the_value_of_the_relay() {
    let w = World::new(2, 2);
    let seen = T0 - 3 * 86_400_000;
    w.relay
        .set_device_activity(&w.nodes[1].id, Some(seen), Some(true));
    w.e(0).sync().unwrap();
    assert_eq!(last_seen(w.e(0), &w.nodes[1].id), Some(seen));
    // A device that never connected: absent, not a made-up date.
    assert_eq!(w.relay.count("devices"), 1);
}

#[test]
fn an_absent_last_seen_replaces_an_older_value_when_the_relay_reports_activity() {
    let w = World::new(2, 2);
    let id = w.nodes[1].id.clone();
    w.relay
        .set_device_activity(&id, Some(T0 - 1_000), Some(true));
    w.e(0).sync().unwrap();
    assert_eq!(last_seen(w.e(0), &id), Some(T0 - 1_000));
    // The relay was reset: that device never connected to it.
    w.relay.set_device_activity(&id, None, Some(false));
    w.clock.advance(ACTIVITY_REFRESH_MS);
    w.e(0).sync().unwrap();
    assert_eq!(last_seen(w.e(0), &id), None);
}

#[test]
fn an_older_relay_that_reports_nothing_changes_nothing() {
    let w = World::new(2, 2);
    let id = w.nodes[1].id.clone();
    // Nothing known and nothing reported: still nothing, never the pairing time.
    w.relay.set_device_activity(&id, None, None);
    w.e(0).sync().unwrap();
    assert_eq!(w.relay.count("devices"), 1);
    assert_eq!(last_seen(w.e(0), &id), None);
    // A value learnt earlier is not erased by a relay that says nothing.
    w.relay
        .set_device_activity(&id, Some(T0 - 5_000), Some(true));
    w.clock.advance(ACTIVITY_REFRESH_MS);
    w.e(0).sync().unwrap();
    assert_eq!(last_seen(w.e(0), &id), Some(T0 - 5_000));
    w.relay.set_device_activity(&id, None, None);
    w.clock.advance(ACTIVITY_REFRESH_MS);
    w.e(0).sync().unwrap();
    assert_eq!(last_seen(w.e(0), &id), Some(T0 - 5_000));
}

#[test]
fn a_stale_value_is_replaced_at_the_next_refresh_and_not_before() {
    let w = World::new(2, 2);
    let id = w.nodes[1].id.clone();
    w.relay
        .set_device_activity(&id, Some(T0 - 60_000), Some(true));
    w.e(0).sync().unwrap();
    assert_eq!(last_seen(w.e(0), &id), Some(T0 - 60_000));

    // The device is used again: the relay moves on, this one reads it at its next turn only.
    w.relay
        .set_device_activity(&id, Some(T0 + 120_000), Some(true));
    w.clock.advance(ACTIVITY_REFRESH_MS - 1);
    w.e(0).sync().unwrap();
    assert_eq!(
        w.relay.count("devices"),
        1,
        "not asked again before the delay"
    );
    assert_eq!(last_seen(w.e(0), &id), Some(T0 - 60_000));

    w.clock.advance(1);
    w.e(0).sync().unwrap();
    assert_eq!(w.relay.count("devices"), 2);
    assert_eq!(last_seen(w.e(0), &id), Some(T0 + 120_000));
}

#[test]
fn the_apps_can_refresh_the_list_whenever_they_open_it() {
    let w = World::new(2, 2);
    let id = w.nodes[1].id.clone();
    w.relay.set_device_activity(&id, Some(T0 - 1), Some(true));
    w.e(0).sync().unwrap();
    w.relay
        .set_device_activity(&id, Some(T0 + 60_000), Some(true));
    w.e(0).refresh_devices().unwrap();
    assert_eq!(last_seen(w.e(0), &id), Some(T0 + 60_000));
}

#[test]
fn a_refresh_that_fails_does_not_fail_the_sync_and_is_tried_again_in_a_minute() {
    let w = World::new(2, 2);
    let id = w.nodes[1].id.clone();
    w.relay.set_device_activity(&id, Some(T0 - 1), Some(true));
    w.relay
        .fail_next("devices", RelayError::Network("coupure".into()));
    let r = w.e(0).sync().unwrap();
    assert!(!r.offline, "the events were fetched");
    assert_eq!(last_seen(w.e(0), &id), None);
    w.clock.advance(30_000);
    w.e(0).sync().unwrap();
    assert_eq!(w.relay.count("devices"), 1, "not before a minute");
    w.clock.advance(30_000);
    w.e(0).sync().unwrap();
    assert_eq!(last_seen(w.e(0), &id), Some(T0 - 1));
}

#[test]
fn a_full_resync_stores_the_activity_too() {
    let w = World::new(2, 2);
    let id = w.nodes[0].id.clone();
    w.e(1).sync().unwrap();
    send(&w, 0, text("manque"));
    let head = w.relay.head();
    send(&w, 0, text("apres"));
    w.relay.compact_to(head);
    w.relay
        .set_device_activity(&id, Some(T0 - 42_000), Some(true));
    // The activity is read before the schedule would do it: let the first refresh pass.
    w.clock.advance(1);
    let r = w.e(1).sync().unwrap();
    assert!(r.full_resync);
    assert_eq!(last_seen(w.e(1), &id), Some(T0 - 42_000));
}

#[test]
fn the_doorbell_loop_refreshes_the_activity_while_the_log_is_quiet() {
    let w = World::new(2, 2);
    let id = w.nodes[1].id.clone();
    w.relay.set_device_activity(&id, Some(T0 - 1), Some(true));
    w.e(0).sync().unwrap();
    w.relay
        .set_device_activity(&id, Some(T0 + 400_000), Some(true));
    let mut ticks = Ticks {
        clock: w.clock.clone(),
        left: 2,
        step_ms: ACTIVITY_REFRESH_MS + 1_000,
    };
    let stop = std::sync::atomic::AtomicBool::new(false);
    w.e(0).run_wake_source(&mut ticks, &stop);
    assert_eq!(last_seen(w.e(0), &id), Some(T0 + 400_000));
}

#[test]
fn an_event_never_sets_back_the_activity() {
    // A third device joins: its `device_added` snapshot and the known rows do not touch the
    // value the relay reported for the others.
    let w = World::new(3, 2);
    let id = w.nodes[1].id.clone();
    w.relay.set_device_activity(&id, Some(T0 + 5), Some(true));
    w.e(0).sync().unwrap();
    w.join(2);
    w.e(0).sync().unwrap();
    assert_eq!(last_seen(w.e(0), &id), Some(T0 + 5));
    assert_eq!(last_seen(w.e(0), &w.nodes[2].id), None);
}

#[test]
fn values_written_by_earlier_builds_are_dropped_once_then_replaced_by_the_relay() {
    let w = World::new(2, 2);
    let (me, other) = (w.nodes[0].id.clone(), w.nodes[1].id.clone());
    // The state of a database of an earlier build: the pairing time as "last seen", no marker.
    w.e(0)
        .store
        .tx(|db| {
            db.meta_delete(super::engine::LAST_SEEN_FROM_RELAY)?;
            db.set_device_last_seen(&me, Some(T0))?;
            db.set_device_last_seen(&other, Some(T0))
        })
        .unwrap();
    assert_eq!(last_seen(w.e(0), &other), Some(T0));

    // Reopened by this build, with a relay that reports nothing: the false value is gone.
    w.relay.set_device_activity(&other, None, None);
    let e = w.nodes[0].reopen(&w.relay, w.clock.clone());
    assert_eq!(last_seen(&e, &other), None);
    assert_eq!(last_seen(&e, &me), None);
    e.sync().unwrap();
    assert_eq!(
        last_seen(&e, &other),
        None,
        "an older relay cannot revive it"
    );

    // With a relay that reports the activity, the real value arrives.
    w.relay
        .set_device_activity(&other, Some(T0 - 86_400_000), Some(true));
    w.clock.advance(ACTIVITY_REFRESH_MS);
    e.sync().unwrap();
    assert_eq!(last_seen(&e, &other), Some(T0 - 86_400_000));

    // The cleanup happens once: what the relay said survives a new opening.
    drop(e);
    let e = w.nodes[0].reopen(&w.relay, w.clock.clone());
    assert_eq!(last_seen(&e, &other), Some(T0 - 86_400_000));
}

#[test]
fn the_push_services_of_the_relay_are_read_from_its_features_at_each_session() {
    let w = World::new(1, 1);
    let e = w.e(0);
    // A relay that does not announce its push services (older than the announcement): not known, so the app registers as before.
    w.relay
        .with(|s| s.features = vec!["attachment_tombstones".into()]);
    w.clock.advance(2 * 3_600_000);
    e.sync().unwrap();
    assert_eq!(e.relay_push_services(), None);

    // A relay with the list and no service: nothing to register with.
    w.relay.with(|s| {
        s.features = vec!["attachment_tombstones".into(), "push_listed".into()];
    });
    w.clock.advance(2 * 3_600_000);
    e.sync().unwrap();
    assert_eq!(e.relay_push_services(), Some(Vec::new()));

    // UnifiedPush switched on: the next session says so.
    w.relay.with(|s| {
        s.features = vec![
            "attachment_tombstones".into(),
            "push_listed".into(),
            "push_unifiedpush".into(),
        ];
    });
    w.clock.advance(2 * 3_600_000);
    e.sync().unwrap();
    assert_eq!(
        e.relay_push_services(),
        Some(vec!["unifiedpush".to_owned()])
    );
}

#[path = "backup_tests.rs"]
mod backup_export;
#[path = "support_tests.rs"]
mod support;
