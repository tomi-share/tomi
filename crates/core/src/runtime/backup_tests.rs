//! The portable encrypted backup (`docs/encrypted-backup.md`): engine export, then the offline
//! reader on the directory alone. A child of `tests`, so that it shares its `World` and helpers.

use std::path::{Path, PathBuf};

use super::*;
use crate::backup::extract_at;
use crate::{extract_backup, verify_backup, BackupSummary};

const DAY: i64 = 86_400_000;

fn file_of(w: &World, i: usize, name: &str, data: &[u8]) -> DraftAttachment {
    let src = w.nodes[i].dir.path().join(format!("src-{}", data.len()));
    std::fs::write(&src, data).unwrap();
    DraftAttachment {
        path: src.to_string_lossy().into_owned(),
        name: name.into(),
        mime: "application/octet-stream".into(),
        thumbnail: None,
    }
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8 ^ seed).collect()
}

/// Every file under `dir`, relative, with `/` separators, sorted.
fn tree(dir: &Path) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let rel = path.strip_prefix(root).unwrap();
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

/// No file of `dir` holds any of the `needles`.
fn assert_absent(dir: &Path, needles: &[&str]) {
    for file in tree(dir) {
        let bytes = std::fs::read(dir.join(&file)).unwrap();
        for n in needles {
            assert!(!contains(&bytes, n), "{n} in {file}");
            assert!(!file.contains(n), "{n} in the name {file}");
        }
    }
}

fn lines(out: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(out.join("items.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn blobs(backup: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(backup.join("blobs"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect()
}

/// A space where device 1 has received one plain item with three files and one hidden item
/// with a file, none of which it ever opened.
struct Sample {
    w: World,
    plain: String,
    secret: String,
    first: Vec<u8>,
    second: Vec<u8>,
    hidden: Vec<u8>,
}

fn sample() -> Sample {
    let w = World::new(2, 2);
    let first = pattern(200_000, 1);
    let second = pattern(70_000, 2);
    let hidden = pattern(1_234, 3);
    let mut d = text("PLAIN-BODY");
    d.title = Some("PLAIN-TITLE".into());
    d.attachments = vec![
        file_of(&w, 0, "../../EVILNAME.txt", &first),
        file_of(&w, 0, r"C:\x\evilname.TXT", &second),
        file_of(&w, 0, "removed-file.bin", b"gone"),
    ];
    let plain = send(&w, 0, d);
    let mut d = text("SECRET-BODY");
    d.title = Some("SECRET-TITLE".into());
    d.secret = true;
    d.attachments = vec![file_of(&w, 0, "SECRET-NAME.key", &hidden)];
    let secret = send(&w, 0, d);
    w.e(1).sync().unwrap();
    w.e(1).pin(&plain).unwrap();
    w.e(1).delete_attachment(&plain, 2, false).unwrap();
    Sample {
        w,
        plain,
        secret,
        first,
        second,
        hidden,
    }
}

#[test]
fn a_backup_is_exported_verified_and_extracted_without_the_engine() {
    let s = sample();
    let tmp = tempfile::tempdir().unwrap();
    let backup = tmp.path().join("backup");
    let made = s.w.e(1).export_backup(&backup).unwrap();
    assert_eq!((made.items_count, made.files_count), (2, 3));
    assert_eq!((made.files_unavailable, made.unreadable_skipped), (0, 0));
    assert!(!format!("{made:?}").contains(&*made.recovery_key));
    let key = made.recovery_key.clone();

    // The layout, and nothing readable in it.
    let files = tree(&backup);
    assert_eq!(files.len(), 5, "{files:?}");
    assert!(files.contains(&"manifest.json".into()));
    assert!(files.contains(&"parts/part-0000.enc".into()));
    assert_eq!(blobs(&backup).len(), 3);
    assert_absent(
        &backup,
        &[
            "PLAIN-BODY",
            "PLAIN-TITLE",
            "SECRET-",
            "EVILNAME",
            "Appareil",
            &s.w.space_id,
            &s.w.nodes[0].id,
            &s.plain,
            &s.secret,
        ],
    );
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(backup.join("manifest.json")).unwrap()).unwrap();
    let mut fields: Vec<&String> = manifest.as_object().unwrap().keys().collect();
    fields.sort();
    assert_eq!(
        fields,
        [
            "backup_id",
            "created_at_ms",
            "format",
            "part_count",
            "parts",
            "version"
        ]
    );

    let summary = verify_backup(&backup, &key).unwrap();
    assert_eq!(
        summary,
        BackupSummary {
            created_at_ms: T0 as u64,
            items: 2,
            secrets: 1,
            files: 3,
            ..BackupSummary::default()
        }
    );

    // Without the hidden items.
    let out = tmp.path().join("out");
    let summary = extract_backup(&backup, &key, &out, false).unwrap();
    assert_eq!(
        (
            summary.items_extracted,
            summary.files_extracted,
            summary.secrets_skipped
        ),
        (1, 2, 1)
    );
    assert_absent(&out, &["SECRET-"]);
    // The file names never leave `files/`, and do not collide.
    assert_eq!(
        tree(&out),
        [
            "files/EVILNAME.txt",
            "files/evilname (2).TXT",
            "items.jsonl"
        ]
    );
    assert!(!tmp.path().join("EVILNAME.txt").exists());
    assert_eq!(
        std::fs::read(out.join("files/EVILNAME.txt")).unwrap(),
        s.first
    );
    assert_eq!(
        std::fs::read(out.join("files/evilname (2).TXT")).unwrap(),
        s.second
    );
    let got = lines(&out);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0]["id"], s.plain.as_str());
    assert_eq!(got[0]["title"], "PLAIN-TITLE");
    assert_eq!(got[0]["text"]["plain"], "PLAIN-BODY");
    assert_eq!(got[0]["pinned"], true);
    assert_eq!(got[0]["source_device_name"], "Appareil 0");
    // The removed attachment is not listed.
    assert_eq!(got[0]["files"].as_array().unwrap().len(), 2);
    assert_eq!(got[0]["files"][0]["path"], "files/EVILNAME.txt");

    // Everything.
    let full = tmp.path().join("full");
    std::fs::create_dir(&full).unwrap();
    let summary = extract_backup(&backup, &key, &full, true).unwrap();
    assert_eq!(
        (
            summary.items_extracted,
            summary.files_extracted,
            summary.secrets_skipped
        ),
        (2, 3, 0)
    );
    assert_eq!(
        std::fs::read(full.join("files/SECRET-NAME.key")).unwrap(),
        s.hidden
    );
    let got = lines(&full);
    let hidden = got.iter().find(|i| i["id"] == s.secret.as_str()).unwrap();
    assert_eq!(hidden["secret"], true);
    assert_eq!(hidden["title"], "SECRET-TITLE");
    assert_eq!(hidden["text"]["plain"], "SECRET-BODY");

    // Never over existing content.
    assert_eq!(
        extract_backup(&backup, &key, &full, true)
            .unwrap_err()
            .code(),
        "invalid_input"
    );
}

#[test]
fn a_wrong_or_mistyped_key_opens_nothing() {
    let s = sample();
    let tmp = tempfile::tempdir().unwrap();
    let made = s.w.e(1).export_backup(&tmp.path().join("a")).unwrap();
    let other = s.w.e(1).export_backup(&tmp.path().join("b")).unwrap();
    assert_ne!(made.recovery_key, other.recovery_key);

    let out = tmp.path().join("out");
    let a = tmp.path().join("a");
    let wrong = verify_backup(&a, &other.recovery_key).unwrap_err();
    assert_eq!(wrong.code(), "decryption_failed");
    let wrong = extract_backup(&a, &other.recovery_key, &out, true).unwrap_err();
    assert_eq!(wrong.code(), "decryption_failed");

    let mut typo: Vec<char> = made.recovery_key.chars().collect();
    typo[0] = if typo[0] == 'A' { 'B' } else { 'A' };
    let typo: String = typo.into_iter().collect();
    let e = verify_backup(&a, &typo).unwrap_err();
    assert_eq!(e.code(), "invalid_input");
    assert!(e.to_string().contains("group 1"), "{e}");
    assert!(!out.exists());
}

/// Each change to the backup makes it fail, and nothing is written by the extraction.
#[test]
fn an_altered_backup_is_refused() {
    let s = sample();
    let tmp = tempfile::tempdir().unwrap();
    let backup = tmp.path().join("backup");
    let key = s.w.e(1).export_backup(&backup).unwrap().recovery_key;
    let out = tmp.path().join("out");

    let refused = |code: &str| {
        assert_eq!(verify_backup(&backup, &key).unwrap_err().code(), code);
        assert_eq!(
            extract_backup(&backup, &key, &out, true)
                .unwrap_err()
                .code(),
            code
        );
        assert!(!out.exists());
    };
    let altered = |path: &Path, change: &dyn Fn(&mut Vec<u8>), code: &str| {
        let original = std::fs::read(path).unwrap();
        let mut bytes = original.clone();
        change(&mut bytes);
        std::fs::write(path, &bytes).unwrap();
        refused(code);
        std::fs::write(path, original).unwrap();
    };

    let part = backup.join("parts/part-0000.enc");
    altered(&part, &|b| b[10] ^= 1, "decryption_failed");
    altered(&part, &|b| b.truncate(b.len() - 1), "decryption_failed");
    // The largest file: its first byte, its length.
    let blob = blobs(&backup)
        .into_iter()
        .max_by_key(|p| std::fs::metadata(p).unwrap().len())
        .unwrap();
    altered(&blob, &|b| b[0] ^= 1, "decryption_failed");
    altered(&blob, &|b| b.truncate(b.len() - 1), "stream_truncated");
    altered(&blob, &|b| b.push(0), "stream_trailing_data");

    let manifest = backup.join("manifest.json");
    let edit = |from: String, to: String, code: &str| {
        altered(
            &manifest,
            &move |b| {
                let s = String::from_utf8(b.clone()).unwrap();
                assert!(s.contains(&from), "{from}");
                *b = s.replace(&from, &to).into_bytes();
            },
            code,
        );
    };
    // The creation time is authenticated by the index.
    edit(T0.to_string(), (T0 + 1).to_string(), "malformed_payload");
    edit(
        "\"version\": 1".into(),
        "\"version\": 2".into(),
        "malformed_payload",
    );
    // A part name is never followed where it points.
    edit(
        "parts/part-0000.enc".into(),
        "../part-0000.enc".into(),
        "malformed_payload",
    );

    let kept = std::fs::read(&blob).unwrap();
    std::fs::remove_file(&blob).unwrap();
    refused("storage");
    std::fs::write(&blob, kept).unwrap();

    assert_eq!(verify_backup(&backup, &key).unwrap().files, 3);
}

#[test]
fn queued_items_are_kept_and_expired_ones_are_not() {
    let w = World::new(2, 2);
    let mut d = text("short lived");
    d.expires_at_ms = Some(T0 + DAY);
    send(&w, 0, d);
    let mut d = text("lasting");
    d.expires_at_ms = Some(T0 + 10 * DAY);
    send(&w, 0, d);
    w.relay.set_offline(true);
    w.e(0).enqueue(text("still queued")).unwrap();
    let tmp = tempfile::tempdir().unwrap();

    let made = w.e(0).export_backup(&tmp.path().join("now")).unwrap();
    assert_eq!(made.items_count, 3);

    // Its expiry passes after the backup was made: not written back.
    let out = tmp.path().join("out");
    let summary = extract_at(
        &tmp.path().join("now"),
        &made.recovery_key,
        &out,
        false,
        T0 + 2 * DAY,
    )
    .unwrap();
    assert_eq!((summary.items_extracted, summary.expired_skipped), (2, 1));
    assert_absent(&out, &["short lived"]);

    // Already expired on the device, not erased yet: not in the backup at all.
    w.clock.advance(2 * DAY);
    let made = w.e(0).export_backup(&tmp.path().join("later")).unwrap();
    assert_eq!(made.items_count, 2);
}

#[test]
fn a_file_that_cannot_be_fetched_fails_the_export_and_leaves_nothing() {
    let s = sample();
    let tmp = tempfile::tempdir().unwrap();
    s.w.relay.set_offline(true);
    let dest = tmp.path().join("backup");
    assert_eq!(s.w.e(1).export_backup(&dest).unwrap_err().code(), "network");
    assert!(!dest.exists());
    // A directory that was there stays, empty.
    std::fs::create_dir(&dest).unwrap();
    assert!(s.w.e(1).export_backup(&dest).is_err());
    assert!(tree(&dest).is_empty());
    assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 0);
}

#[test]
fn a_directory_that_holds_something_is_left_alone() {
    let w = World::new(1, 1);
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("keep.txt"), b"mine").unwrap();
    let e = w.e(0).export_backup(tmp.path()).unwrap_err();
    assert_eq!(e.code(), "invalid_input");
    assert_eq!(tree(tmp.path()), ["keep.txt"]);

    // An empty feed still makes a backup that reads back.
    let dest = tmp.path().join("empty");
    let made = w.e(0).export_backup(&dest).unwrap();
    assert_eq!((made.items_count, made.files_count), (0, 0));
    assert_eq!(verify_backup(&dest, &made.recovery_key).unwrap().items, 0);
}
