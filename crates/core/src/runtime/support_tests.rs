//! The support bundle, the temporary files of the core and the free disk space guard.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::*;
use crate::runtime::engine::BlobGate;
use crate::CoreError;

const FLOOR: u64 = DEFAULT_MIN_FREE_DISK_BYTES;

/// Replaces the engine of node `i` by one on the same files, with a disk the test controls.
fn with_disk(w: &mut World, i: usize) -> Arc<FixedDisk> {
    let disk = Arc::new(FixedDisk::new(u64::MAX));
    let n = &w.nodes[i];
    let store = Store::open(&n.db_path(), &n.dir.path().join("files"), &[9u8; 32]).unwrap();
    let engine = Engine::open(
        EngineConfig {
            platform: "android".into(),
            disk: disk.clone(),
            ..EngineConfig::default()
        },
        store,
        w.relay.transport(),
        w.clock.clone(),
    )
    .unwrap();
    w.nodes[i].engine = Arc::new(engine);
    disk
}

fn with_file(w: &World, name: &str, data: &[u8]) -> OutgoingDraft {
    let src = w.nodes[0].dir.path().join(name);
    std::fs::write(&src, data).unwrap();
    let mut d = text("avec fichier");
    d.attachments.push(DraftAttachment {
        path: src.to_string_lossy().into_owned(),
        name: name.into(),
        mime: "application/octet-stream".into(),
        thumbnail: None,
    });
    d
}

fn blob_of(w: &World, i: usize, item_id: &str) -> String {
    let rows = w.e(i).store.read(|db| db.files(item_id)).unwrap();
    rows[0].blob_id.clone().unwrap()
}

fn files_dir(w: &World, i: usize, sub: &str) -> PathBuf {
    w.nodes[i].dir.path().join("files").join(sub)
}

fn put_file(dir: &Path, name: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, b"partial").unwrap();
    path
}

fn has_event(e: &Engine, domain: Domain, code: &str) -> bool {
    let report = e.diagnostic_report().unwrap();
    report
        .events
        .iter()
        .any(|ev| ev.domain == domain && ev.code == code)
}

// ---------------------------------------------------------------------------
// Diagnostic report
// ---------------------------------------------------------------------------

#[test]
fn the_report_carries_no_content_and_no_identifier() {
    let w = World::new(2, 2);
    let mut d = with_file(&w, "NOM-SECRET.bin", b"OCTETS-SECRETS");
    d.title = Some("TITRE-SECRET".into());
    d.text.as_mut().unwrap().plain = "CONTENU-SECRET".into();
    let first = send(&w, 0, d);
    let mut d = text("MOT-DE-PASSE-SECRET");
    d.title = Some("TITRE-CACHE-SECRET".into());
    d.secret = true;
    let second = send(&w, 0, d);
    w.e(1).sync().unwrap();
    w.e(1).attachment_path(&first, 0).unwrap().unwrap();
    w.e(1).sync().unwrap();
    let blob = blob_of(&w, 1, &first);

    // Rows as earlier builds wrote them.
    w.e(1)
        .store
        .read(|db| {
            db.conn_exec(&format!(
                "INSERT INTO diagnostics (at_ms, kind, detail) VALUES \
                 ({T0}, 'item_too_old', '{first}'), \
                 ({T0}, 'outbox_dropped', 'SendItem: {second}')"
            ))
        })
        .unwrap();

    let report = w.e(1).diagnostic_report().unwrap();
    assert!(report.paired);
    assert_eq!(report.blocked, None);
    assert_eq!(report.verified_devices, 2);
    assert_eq!(report.key_epoch, Some(1));
    assert_eq!(report.files_done, 1);
    assert!(report.attachment_bytes > 0);
    assert!(report.events.iter().any(|e| e.code == "ok"));

    let forbidden = [
        first.clone(),
        second.clone(),
        blob,
        w.nodes[0].id.clone(),
        w.nodes[1].id.clone(),
        w.space_id.clone(),
        w.nodes[1].dir.path().to_string_lossy().into_owned(),
        "SECRET".into(),
        "Appareil".into(),
        "avec fichier".into(),
        "http".into(),
    ];
    for shown in [report.render(), format!("{report:?}")] {
        for secret in &forbidden {
            assert!(!shown.contains(secret.as_str()), "{secret} in {shown}");
        }
        assert!(shown.contains("expired_window"), "{shown}");
        assert!(shown.contains("redacted"), "{shown}");
    }

    // The next start rewrites the rows themselves.
    let engine = w.nodes[1].reopen(&w.relay, w.clock.clone());
    let rows = engine.store.read(|db| db.diagnostics()).unwrap();
    assert!(rows
        .iter()
        .all(|(_, _, detail)| !detail.contains(&first) && !detail.contains(&second)));
}

#[test]
fn a_new_diagnostic_row_never_keeps_an_identifier() {
    let w = World::new(1, 1);
    let id = "11111111-2222-4333-8444-555555555555";
    w.e(0)
        .store
        .read(|db| db.diag(T0, "event_malformed", id))
        .unwrap();
    let rows = w.e(0).store.read(|db| db.diagnostics()).unwrap();
    assert_eq!(rows.last().unwrap().2, "redacted");
}

#[test]
fn the_events_tell_what_happened() {
    let w = World::new(2, 2);
    w.e(0).sync().unwrap();
    assert!(has_event(w.e(0), Domain::Sync, "ok"));
    w.relay.set_offline(true);
    w.clock.advance(60_000);
    w.e(0).sync().unwrap();
    assert!(has_event(w.e(0), Domain::Sync, "offline"));
    w.relay.set_offline(false);
    w.clock.advance(60_000);
    w.e(0).revoke_device(&w.nodes[1].id).unwrap();
    assert!(has_event(w.e(0), Domain::Rotation, "posted"));
    let report = w.e(0).diagnostic_report().unwrap();
    assert_eq!(report.revoked_devices, 1);
    assert_eq!(report.key_epoch, Some(2));
}

// ---------------------------------------------------------------------------
// Temporary files
// ---------------------------------------------------------------------------

#[test]
fn partial_downloads_nothing_waits_for_are_swept() {
    let w = World::new(2, 2);
    let id = send(&w, 0, with_file(&w, "a.bin", &[1u8; 1_000]));
    w.e(1).sync().unwrap();
    let blob = blob_of(&w, 1, &id);
    let dl = files_dir(&w, 1, "dl");
    let wanted = put_file(&dl, &format!("{blob}.part"));
    let orphan_blob = "0123456789abcdef0123456789abcdef";
    let orphan = put_file(&dl, &format!("{orphan_blob}.part"));

    // A download going on is left alone, whatever the database says.
    {
        let _downloading = BlobGate::enter(&w.e(1).downloading, orphan_blob);
        w.e(1).sweep_temporary_files().unwrap();
        assert!(wanted.exists() && orphan.exists());
    }
    w.e(1).maintenance().unwrap();
    assert!(wanted.exists(), "a file of the feed still waits for it");
    assert!(!orphan.exists());

    // Nothing written to it for more than a day: dropped, wanted or not.
    File::options()
        .write(true)
        .open(&wanted)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(25 * 3_600))
        .unwrap();
    w.e(1).sweep_temporary_files().unwrap();
    assert!(!wanted.exists());

    // And when the engine opens, or once the item is gone.
    let orphan = put_file(&dl, &format!("{orphan_blob}.part"));
    let _engine = w.nodes[1].reopen(&w.relay, w.clock.clone());
    assert!(!orphan.exists());
    let wanted = put_file(&dl, &format!("{blob}.part"));
    w.e(1)
        .store
        .tx(|db| db.delete_item(&id).map(|_| ()))
        .unwrap();
    w.e(1).sweep_temporary_files().unwrap();
    assert!(!wanted.exists());
}

#[test]
fn staging_of_no_running_transfer_is_swept() {
    let (w, _ids, _) = world_with_history();
    // The upload is cut: the export keeps its staging.
    w.relay
        .fail_next("put_blob_part", RelayError::Network("cut".into()));
    let tid = w.e(0).start_export(&w.nodes[1].id).unwrap();
    let export = files_dir(&w, 0, "export");
    let import = files_dir(&w, 0, "import");
    assert!(export.join(&tid).is_dir());
    let gone = "99999999-9999-4999-8999-999999999999";
    put_file(&export.join(gone), "index.bin");
    put_file(&import.join(gone), "part-0");
    // A running export does not make an import directory of the same name live.
    put_file(&import.join(&tid), "part-0");
    let loose = put_file(&export, "loose.tmp");

    w.e(0).sweep_temporary_files().unwrap();
    assert!(export.join(&tid).is_dir());
    assert!(!export.join(gone).exists());
    assert!(!import.join(gone).exists());
    assert!(!import.join(&tid).exists());
    assert!(!loose.exists());
}

// ---------------------------------------------------------------------------
// Free disk space
// ---------------------------------------------------------------------------

#[test]
fn a_nearly_full_disk_holds_back_downloads_and_decrypted_copies() {
    let mut w = World::new(2, 2);
    let data = vec![3u8; 200_000];
    let id = send(&w, 0, with_file(&w, "a.bin", &data));
    let disk = with_disk(&mut w, 1);
    w.e(1).sync().unwrap();

    disk.set(FLOOR + 1_000);
    assert_eq!(
        w.e(1).attachment_path(&id, 0).unwrap_err(),
        CoreError::InsufficientSpace
    );
    assert_eq!(w.relay.count("get_blob_range"), 0, "nothing was fetched");
    assert!(has_event(w.e(1), Domain::Disk, "insufficient_space"));

    disk.set(FLOOR + 1_000_000);
    let path = w.e(1).attachment_path(&id, 0).unwrap().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), data);

    // The encrypted copy is there; the decrypted one needs room again.
    std::fs::remove_file(&path).unwrap();
    disk.set(FLOOR + 1_000);
    assert_eq!(
        w.e(1).attachment_path(&id, 0).unwrap_err(),
        CoreError::InsufficientSpace
    );
    assert!(!path.exists());
    disk.set(u64::MAX);
    assert!(w.e(1).attachment_path(&id, 0).unwrap().is_some());
}

#[test]
fn a_full_disk_does_not_hold_back_small_operations() {
    let mut w = World::new(2, 2);
    let disk = with_disk(&mut w, 0);
    disk.set(0);
    assert!(!w.e(0).sync().unwrap().offline);
    let id = send(&w, 0, text("petit"));
    w.e(1).sync().unwrap();
    assert!(w.e(1).get_item(&id).unwrap().is_some());
    let reply = send(&w, 1, text("retour"));
    w.e(0).sync().unwrap();
    assert!(w.e(0).get_item(&reply).unwrap().is_some());
    w.e(0).revoke_device(&w.nodes[1].id).unwrap();
}

#[test]
fn a_history_transfer_waits_for_room_on_both_sides() {
    let (mut w, ids, _) = world_with_history();
    let sender = with_disk(&mut w, 0);
    let receiver = with_disk(&mut w, 1);

    sender.set(FLOOR);
    let tid = w.e(0).start_export(&w.nodes[1].id).unwrap();
    assert_eq!(w.e(0).transfers().unwrap()[0].state, "building");
    assert!(!files_dir(&w, 0, "export").join(&tid).exists());
    assert_eq!(w.relay.count("post_transfer"), 0);

    sender.set(u64::MAX);
    w.e(0).step_transfers().unwrap();
    assert_eq!(w.e(0).transfers().unwrap()[0].state, "posted");

    receiver.set(FLOOR);
    w.e(1).sync().unwrap();
    assert_eq!(w.e(1).transfers().unwrap()[0].state, "downloading");
    assert!(w.e(1).list_items().unwrap().is_empty());

    receiver.set(u64::MAX);
    w.e(1).sync().unwrap();
    assert_eq!(w.e(1).transfers().unwrap()[0].state, "done");
    assert_eq!(w.e(1).list_items().unwrap().len(), ids.len());
}

#[cfg(feature = "ffi")]
#[test]
fn the_apps_see_a_storage_error() {
    let e = crate::ffi::TomiError::from(CoreError::InsufficientSpace);
    assert!(
        matches!(&e, crate::ffi::TomiError::Storage { reason } if reason == "insufficient_space"),
        "{e:?}"
    );
}
