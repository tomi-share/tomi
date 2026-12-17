//! What a person can hand to support: [`Engine::diagnostic_report`].
//!
//! **Nothing in it is content or identifies anything**: no title, text, file name, device name,
//! URL, path, key, token or id of an item, device, space, blob or transfer. Two things keep it so:
//!
//! * the events kept in memory ([`EventRing`]) only take `&'static str` codes, so that nothing
//!   read at run time can get in;
//! * the `diagnostics` table only takes text made of lowercase words and short numbers
//!   ([`safe_text`]), applied when a row is written and again when the report reads it.

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::path::Path;

use crate::error::{CoreError, Result};
use crate::runtime::engine::{is_final_state, lock, Blocked, Engine};
use crate::runtime::store::{DeviceState, SCHEMA_VERSION};
use crate::FORMAT_MAX;

/// Most events kept in memory; the oldest are dropped. Never written to disk.
pub const EVENT_CAPACITY: usize = 200;

const MINUTE_MS: i64 = 60_000;

/// Part of the core an event comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Domain {
    Sync,
    Outbox,
    Doorbell,
    Pairing,
    Contacts,
    Rotation,
    Disk,
}

impl Domain {
    pub fn as_str(self) -> &'static str {
        match self {
            Domain::Sync => "sync",
            Domain::Outbox => "outbox",
            Domain::Doorbell => "doorbell",
            Domain::Pairing => "pairing",
            Domain::Contacts => "contacts",
            Domain::Rotation => "rotation",
            Domain::Disk => "disk",
        }
    }
}

/// Something that happened: when (to the minute), where, and a fixed code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiagnosticEvent {
    pub at_ms: i64,
    pub domain: Domain,
    pub code: &'static str,
}

/// The last [`EVENT_CAPACITY`] events of this process.
#[derive(Debug, Default)]
pub(crate) struct EventRing(VecDeque<DiagnosticEvent>);

impl EventRing {
    /// Adds an event, unless it repeats the previous one within the same minute.
    pub(crate) fn push(&mut self, at_ms: i64, domain: Domain, code: &'static str) {
        let event = DiagnosticEvent {
            at_ms: to_minute(at_ms),
            domain,
            code,
        };
        if self.0.back() == Some(&event) {
            return;
        }
        if self.0.len() >= EVENT_CAPACITY {
            self.0.pop_front();
        }
        self.0.push_back(event);
    }

    /// Adds an event only when `code` is not already the last one of its domain: for what says
    /// the same at every turn (`sync ok`) and would push everything else out.
    pub(crate) fn push_change(&mut self, at_ms: i64, domain: Domain, code: &'static str) {
        if self
            .0
            .iter()
            .rev()
            .find(|e| e.domain == domain)
            .is_some_and(|e| e.code == code)
        {
            return;
        }
        self.push(at_ms, domain, code);
    }

    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }

    pub(crate) fn snapshot(&self) -> Vec<DiagnosticEvent> {
        self.0.iter().copied().collect()
    }
}

/// `text` if it is made of lowercase words (`a-z`, `_`) and numbers of at most 12 digits,
/// separated by spaces, `:` or `,`; `redacted` otherwise. An id, a path, a URL or a name with a
/// capital never passes, whoever wrote it (a relay chooses some of the codes stored).
pub(crate) fn safe_text(text: &str) -> &str {
    let token = |t: &str| {
        t.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
            || (t.len() <= 12 && t.bytes().all(|b| b.is_ascii_digit()))
    };
    if text.len() <= 96 && text.split([' ', ':', ',']).all(token) {
        text
    } else {
        "redacted"
    }
}

/// The detail of a row of the `diagnostics` table as the report (and the table itself) may hold
/// it. `item_too_old` held the id of the item in earlier builds.
pub(crate) fn safe_detail<'a>(kind: &str, detail: &'a str) -> &'a str {
    if kind == "item_too_old" {
        "expired_window"
    } else {
        safe_text(detail)
    }
}

pub(crate) fn blocked_code(b: &Blocked) -> &'static str {
    match b {
        Blocked::UpdateRequired { .. } => "update_required",
        Blocked::FormatUnsupported { .. } => "format_unsupported",
        Blocked::Revoked => "revoked",
        Blocked::NotFound => "not_found",
    }
}

fn to_minute(at_ms: i64) -> i64 {
    at_ms.saturating_sub(at_ms.rem_euclid(MINUTE_MS))
}

/// The one of `known` that `value` is, so that the report never carries a string of the database
/// as it is.
fn known(value: &str, known: &[&'static str]) -> &'static str {
    known
        .iter()
        .find(|k| **k == value)
        .copied()
        .unwrap_or("other")
}

const OP_KINDS: [&str; 6] = [
    "send_item",
    "tombstone",
    "ack",
    "read",
    "item_state",
    "attachment_tombstone",
];

const TRANSFER_STATES: [&str; 10] = [
    "building",
    "uploading",
    "posted",
    "received",
    "accepted",
    "verifying",
    "downloading",
    "importing",
    "files",
    "finishing",
];

/// Operations of one kind waiting in the outbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxCount {
    pub kind: &'static str,
    pub pending: u64,
    /// Among them, those already tried at least once.
    pub retried: u64,
}

/// A history transfer that is not over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferSummary {
    /// `export` or `import`.
    pub role: &'static str,
    pub state: &'static str,
    pub items_done: u64,
    pub items_total: u64,
    pub files_done: u64,
    pub files_total: u64,
}

/// Rows of the `diagnostics` table of one kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticSummary {
    pub kind: String,
    pub count: u64,
    pub last_at_ms: i64,
    /// Detail of the latest row.
    pub detail: String,
}

/// State of the core, safe to send to somebody else. See the module documentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticReport {
    /// To the minute, like every time of the report.
    pub generated_at_ms: i64,
    pub core_version: &'static str,
    pub format_max: u32,
    pub schema_version: i64,
    pub paired: bool,
    /// Why the relay cannot be used, if so.
    pub blocked: Option<&'static str>,
    pub departure_pending: bool,
    pub verified_devices: u64,
    pub revoked_devices: u64,
    pub key_epoch: Option<u32>,
    pub rotation_stalled: bool,
    pub key_unsettled: bool,
    pub outbox: Vec<OutboxCount>,
    /// Items that will never be sent (refused, or expired first).
    pub unsent_items: u64,
    pub transfers: Vec<TransferSummary>,
    pub files_remote: u64,
    pub files_done: u64,
    pub files_unavailable: u64,
    /// Size of the partial downloads (`dl/`).
    pub partial_download_bytes: u64,
    /// Size of the attachments on this device (`files/`, decrypted cache included).
    pub attachment_bytes: u64,
    /// `None` when it cannot be read.
    pub free_disk_bytes: Option<u64>,
    pub min_free_disk_bytes: u64,
    pub diagnostics: Vec<DiagnosticSummary>,
    /// Oldest first.
    pub events: Vec<DiagnosticEvent>,
}

/// `2026-01-31T12:34Z`.
fn utc(at_ms: i64) -> String {
    match time::OffsetDateTime::from_unix_timestamp(at_ms.div_euclid(1_000)) {
        Ok(t) => format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}Z",
            t.year(),
            u8::from(t.month()),
            t.day(),
            t.hour(),
            t.minute()
        ),
        Err(_) => "?".into(),
    }
}

impl DiagnosticReport {
    /// The report as text, the same for the same values.
    pub fn render(&self) -> String {
        let mut out = String::new();
        // Writing to a `String` cannot fail.
        let _ = self.write_to(&mut out);
        out
    }

    fn write_to(&self, out: &mut String) -> std::fmt::Result {
        let yes = |b: bool| if b { "yes" } else { "no" };
        writeln!(out, "Tomi diagnostic report")?;
        writeln!(out, "generated: {}", utc(self.generated_at_ms))?;
        writeln!(
            out,
            "core: {} (format_max {}, schema {})",
            self.core_version, self.format_max, self.schema_version
        )?;
        writeln!(
            out,
            "state: paired={} blocked={} departure_pending={}",
            yes(self.paired),
            self.blocked.unwrap_or("no"),
            yes(self.departure_pending)
        )?;
        writeln!(
            out,
            "devices: verified={} revoked={}",
            self.verified_devices, self.revoked_devices
        )?;
        let epoch = self.key_epoch.map_or_else(|| "-".into(), |e| e.to_string());
        writeln!(
            out,
            "key: epoch={epoch} rotation_stalled={} unsettled={}",
            yes(self.rotation_stalled),
            yes(self.key_unsettled)
        )?;
        writeln!(out, "outbox: unsent_items={}", self.unsent_items)?;
        for o in &self.outbox {
            writeln!(
                out,
                "  {}: pending={} retried={}",
                o.kind, o.pending, o.retried
            )?;
        }
        writeln!(out, "transfers: {}", self.transfers.len())?;
        for t in &self.transfers {
            writeln!(
                out,
                "  {} {}: items={}/{} files={}/{}",
                t.role, t.state, t.items_done, t.items_total, t.files_done, t.files_total
            )?;
        }
        writeln!(
            out,
            "files: remote={} done={} unavailable={}",
            self.files_remote, self.files_done, self.files_unavailable
        )?;
        let free = self
            .free_disk_bytes
            .map_or_else(|| "unknown".into(), |b| b.to_string());
        writeln!(
            out,
            "bytes: partial_downloads={} attachments={} disk_free={free} min_free={}",
            self.partial_download_bytes, self.attachment_bytes, self.min_free_disk_bytes
        )?;
        writeln!(out, "diagnostics:")?;
        for d in &self.diagnostics {
            writeln!(
                out,
                "  {}: count={} last={} detail={}",
                d.kind,
                d.count,
                utc(d.last_at_ms),
                d.detail
            )?;
        }
        writeln!(out, "events:")?;
        for e in &self.events {
            writeln!(out, "  {} {} {}", utc(e.at_ms), e.domain.as_str(), e.code)?;
        }
        Ok(())
    }
}

/// Total size of the files under `dir`; links are not followed.
fn dir_bytes(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_bytes(&e.path()),
            Ok(t) if t.is_file() => e.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .fold(0, u64::saturating_add)
}

impl Engine {
    /// Records an event in memory. Takes no other lock: callable from anywhere.
    pub(crate) fn note(&self, domain: Domain, code: &'static str) {
        let now = self.clock.now_ms();
        if let Ok(mut ring) = lock(&self.events) {
            ring.push(now, domain, code);
        }
    }

    /// [`note`](Self::note), only when the domain says something else than the last time.
    pub(crate) fn note_change(&self, domain: Domain, code: &'static str) {
        let now = self.clock.now_ms();
        if let Ok(mut ring) = lock(&self.events) {
            ring.push_change(now, domain, code);
        }
    }

    /// The code of a failure, telling apart why the device is blocked.
    pub(crate) fn failure_code(&self, e: &CoreError) -> &'static str {
        match (e, self.blocked()) {
            (CoreError::Blocked { .. }, Some(b)) => blocked_code(&b),
            _ => e.code(),
        }
    }

    /// The state of the core for support: versions, counts, sizes and recent events. No network
    /// call, and nothing that is content or identifies anything (module documentation). Works on
    /// a device that is in no space.
    pub fn diagnostic_report(&self) -> Result<DiagnosticReport> {
        let now = self.clock.now_ms();
        let paired = self.is_provisioned();
        let blocked = self.blocked().map(|b| blocked_code(&b));
        let departure_pending = self.departure_pending();
        let key_epoch = self.read_crypto(|c, _| Ok(c.trust.key_epoch())).ok();
        let rotation_stalled = self.rotation_stalled();
        let key_unsettled = self.space_key_unsettled()?;
        let free = self.free_disk_bytes();

        let mut report = self.store.read(|db| {
            let devices = db.devices()?;
            let count = |wanted: &[DeviceState]| {
                devices.iter().filter(|d| wanted.contains(&d.state)).count()
            };
            let files: BTreeMap<String, u64> = db.file_state_counts()?.into_iter().collect();
            let files_in = |state: &str| files.get(state).copied().unwrap_or(0);

            let mut diagnostics: BTreeMap<String, DiagnosticSummary> = BTreeMap::new();
            for (at_ms, kind, detail) in db.diagnostics()? {
                let kind = safe_text(&kind).to_owned();
                let detail = safe_detail(&kind, &detail).to_owned();
                let entry = diagnostics
                    .entry(kind.clone())
                    .or_insert(DiagnosticSummary {
                        kind,
                        count: 0,
                        last_at_ms: 0,
                        detail: String::new(),
                    });
                entry.count += 1;
                // Rows come in the order they were written.
                entry.last_at_ms = to_minute(at_ms);
                entry.detail = detail;
            }

            Ok(DiagnosticReport {
                generated_at_ms: to_minute(now),
                core_version: env!("CARGO_PKG_VERSION"),
                format_max: FORMAT_MAX,
                schema_version: SCHEMA_VERSION,
                paired,
                blocked,
                departure_pending,
                verified_devices: count(&[DeviceState::Verified]) as u64,
                revoked_devices: count(&[DeviceState::Revoked, DeviceState::RevokedByRelay]) as u64,
                key_epoch,
                rotation_stalled,
                key_unsettled,
                outbox: db
                    .outbox_counts()?
                    .into_iter()
                    .map(|(kind, pending, retried)| OutboxCount {
                        kind: known(&kind, &OP_KINDS),
                        pending,
                        retried,
                    })
                    .collect(),
                unsent_items: db.unsent_item_count()?,
                transfers: db
                    .transfers()?
                    .into_iter()
                    .filter(|t| !is_final_state(&t.state))
                    .map(|t| TransferSummary {
                        role: known(&t.role, &["export", "import"]),
                        state: known(&t.state, &TRANSFER_STATES),
                        items_done: t.items_done,
                        items_total: t.items_total,
                        files_done: t.files_done,
                        files_total: t.files_total,
                    })
                    .collect(),
                files_remote: files_in("remote"),
                files_done: files_in("done"),
                files_unavailable: files_in("unavailable"),
                partial_download_bytes: 0,
                attachment_bytes: 0,
                free_disk_bytes: (free != u64::MAX).then_some(free),
                min_free_disk_bytes: self.cfg.min_free_disk_bytes,
                diagnostics: diagnostics.into_values().collect(),
                events: Vec::new(),
            })
        })?;
        // The directories are walked without the database lock.
        report.partial_download_bytes = dir_bytes(&self.store.file_path("dl"));
        report.attachment_bytes = dir_bytes(&self.store.file_path("files"));
        report.events = lock(&self.events)?.snapshot();
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_keeps_the_latest_events() {
        let mut ring = EventRing::default();
        for i in 0..(EVENT_CAPACITY as i64 + 50) {
            ring.push(i * MINUTE_MS + 59_999, Domain::Sync, "ok");
        }
        let events = ring.snapshot();
        assert_eq!(events.len(), EVENT_CAPACITY);
        // Rounded down to the minute, the oldest 50 dropped.
        assert_eq!(events[0].at_ms, 50 * MINUTE_MS);
        assert_eq!(
            events[EVENT_CAPACITY - 1].at_ms,
            (EVENT_CAPACITY as i64 + 49) * MINUTE_MS
        );
    }

    #[test]
    fn the_ring_merges_repetitions() {
        let mut ring = EventRing::default();
        ring.push(1_000, Domain::Outbox, "offline");
        ring.push(2_000, Domain::Outbox, "offline");
        assert_eq!(ring.snapshot().len(), 1, "same minute");
        ring.push(MINUTE_MS, Domain::Outbox, "offline");
        assert_eq!(ring.snapshot().len(), 2, "another minute");

        let mut ring = EventRing::default();
        ring.push_change(0, Domain::Sync, "ok");
        ring.push_change(MINUTE_MS, Domain::Doorbell, "connected");
        ring.push_change(2 * MINUTE_MS, Domain::Sync, "ok");
        assert_eq!(ring.snapshot().len(), 2, "sync had already said ok");
        ring.push_change(3 * MINUTE_MS, Domain::Sync, "offline");
        ring.push_change(4 * MINUTE_MS, Domain::Sync, "ok");
        assert_eq!(ring.snapshot().len(), 4);
        ring.clear();
        assert!(ring.snapshot().is_empty());
    }

    #[test]
    fn only_words_and_short_numbers_are_kept() {
        for ok in [
            "",
            "transfer id",
            "epoch 3: malformed_statement",
            "relay at 2, this device at 4",
            "malformed:item",
            "expired_window",
        ] {
            assert_eq!(safe_text(ok), ok);
        }
        for no in [
            "11111111-2222-4333-8444-555555555555",
            "3f9a0c4b7d2e1a6f8b5c9d0e1f2a3b4c",
            "Phone of Alex",
            "https://relay.example.org",
            "/home/alex/file",
            "c:\\users\\alex",
            "photo.jpg",
            "1234567890123",
        ] {
            assert_eq!(safe_text(no), "redacted", "{no}");
        }
        assert_eq!(safe_text(&"a".repeat(97)), "redacted");
        assert_eq!(safe_detail("item_too_old", "anything"), "expired_window");
    }

    #[test]
    fn the_rendering_is_stable() {
        let report = DiagnosticReport {
            generated_at_ms: 1_793_836_800_000,
            core_version: "9.9.9",
            format_max: 1,
            schema_version: 8,
            paired: true,
            blocked: None,
            departure_pending: false,
            verified_devices: 2,
            revoked_devices: 1,
            key_epoch: Some(3),
            rotation_stalled: false,
            key_unsettled: true,
            outbox: vec![OutboxCount {
                kind: "send_item",
                pending: 2,
                retried: 1,
            }],
            unsent_items: 0,
            transfers: vec![TransferSummary {
                role: "import",
                state: "files",
                items_done: 4,
                items_total: 4,
                files_done: 1,
                files_total: 2,
            }],
            files_remote: 1,
            files_done: 2,
            files_unavailable: 0,
            partial_download_bytes: 10,
            attachment_bytes: 20,
            free_disk_bytes: None,
            min_free_disk_bytes: 100,
            diagnostics: vec![DiagnosticSummary {
                kind: "item_too_old".into(),
                count: 2,
                last_at_ms: 1_793_836_800_000,
                detail: "expired_window".into(),
            }],
            events: vec![DiagnosticEvent {
                at_ms: 1_793_836_860_000,
                domain: Domain::Rotation,
                code: "posted",
            }],
        };
        assert_eq!(
            report.render(),
            "Tomi diagnostic report\n\
             generated: 2026-11-05T00:00Z\n\
             core: 9.9.9 (format_max 1, schema 8)\n\
             state: paired=yes blocked=no departure_pending=no\n\
             devices: verified=2 revoked=1\n\
             key: epoch=3 rotation_stalled=no unsettled=yes\n\
             outbox: unsent_items=0\n\
             \x20 send_item: pending=2 retried=1\n\
             transfers: 1\n\
             \x20 import files: items=4/4 files=1/2\n\
             files: remote=1 done=2 unavailable=0\n\
             bytes: partial_downloads=10 attachments=20 disk_free=unknown min_free=100\n\
             diagnostics:\n\
             \x20 item_too_old: count=2 last=2026-11-05T00:00Z detail=expired_window\n\
             events:\n\
             \x20 2026-11-05T00:01Z rotation posted\n"
        );
    }
}
