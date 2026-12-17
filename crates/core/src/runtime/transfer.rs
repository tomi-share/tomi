//! History transfer tasks: export and import (`api-v1.md` §7.8, `format-v1.md` §8.7).
//!
//! Both sides are persistent state machines in the `transfers` table, advanced by
//! [`Engine::step_transfers`] (called at the end of every sync and after a user action),
//! so that a crash, a cut connection or a restart resumes where it stopped:
//!
//! ```text
//! export:  building -> uploading -> posted -> done | failed | cancelled
//! import:  received -> (accepted) -> verifying -> downloading -> importing -> files
//!          -> finishing -> done | failed | declined
//! ```
//!
//! * `building` is restartable from scratch (nothing is on the relay yet): the index is
//!   written to a temporary file encrypted with a throw-away key, cut into encrypted
//!   parts, and every attached file present locally is re-encrypted under a fresh key.
//! * `uploading` resumes every blob from the relay's `upload_offset`.
//! * `downloading` resumes every part with `Range`; `importing` re-reads the parts from
//!   the start and is idempotent (an item already present is skipped, its pin and archive merged).

use std::collections::HashMap;
use std::io::Write;
use std::net::SocketAddr;
use std::path::Path;

use zeroize::Zeroizing;

use crate::crypto::{new_blob_id, new_uuid, parse_uuid};
use crate::error::{CoreError, Result};
use crate::format::{PaddingLevel, CHUNK_CIPHERTEXT_SIZE};
use crate::history::{
    HistoryDevice, HistoryEntry, HistoryHeader, HistoryIndexReader, HistoryIndexWriter,
    HistoryItem, HistoryPart, HistoryPartDecryptor, HistoryPartEncryptor, HistoryTransfer,
    TransferredFile,
};
use crate::item::Attachment;
use crate::runtime::actions::{local_attachment, read_full};
use crate::runtime::engine::{fill_readable, is_final_state, is_transfer_id, lock, Engine};
use crate::runtime::lan_transfer::{
    local_lan_candidates, LanBlobClient, LanBlobServer, LanServerHandle, LanSessionKey,
    DEFAULT_CONNECT_TIMEOUT,
};
use crate::runtime::metered::{forget_allowance, held_on_metered, is_bulk_phase, paused_error};
use crate::runtime::outbox::{answer_proves_nothing, StepErr};
use crate::runtime::padding::{open_stream, pad_copy};
use crate::runtime::store::{
    BlobUpload, Db, DeviceRow, DeviceState, FileRow, FileState, ItemOrigin, ItemRow, ItemStatus,
    TransferRow,
};
use crate::runtime::transport::{PostTransfer, RelayError};
use crate::stream::{ChunkDecryptor, ChunkEncryptor};
use crate::{
    encrypted_attachment_len, history_part_capacity, history_part_count, HistoryKey,
    UnreadableReason,
};

/// A transfer task as the apps show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferView {
    pub transfer_id: String,
    /// `export` or `import`.
    pub role: String,
    pub peer_device_id: String,
    pub peer_name: String,
    pub state: String,
    pub items_total: u64,
    pub items_done: u64,
    pub files_total: u64,
    pub files_done: u64,
    pub outcome: Option<String>,
    pub error: Option<String>,
    pub finished: bool,
    /// Waiting for a network that is not metered (`runtime::metered`): offer "Continue on
    /// mobile data" ([`Engine::allow_transfer_on_metered`]).
    pub paused_metered: bool,
}

const TEMP_INDEX_ATTACHMENT: u32 = u32::MAX;

/// Most candidate addresses kept for one transfer.
const MAX_LAN_PEERS: usize = 8;
/// Where the server of a transfer listens. The tests stay on the loopback (no firewall prompt).
const LAN_BIND: &str = if cfg!(test) {
    "127.0.0.1:0"
} else {
    "0.0.0.0:0"
};

/// The LAN side of the history transfers, in memory only.
#[derive(Default)]
pub(crate) struct LanState {
    /// Exports being served, by transfer id.
    servers: HashMap<String, LanServerHandle>,
    /// Addresses to try for an import, by transfer id.
    peers: HashMap<String, LanPeers>,
}

struct LanPeers {
    addrs: Vec<SocketAddr>,
    /// The LAN failed during the current attempt: the relay only until the next one.
    failed: bool,
}

/// What an attempt at an import needs to ask the sender directly.
pub(crate) struct LanSource {
    transfer_id: String,
    key: LanSessionKey,
}

/// Records the export of the whole feed to `to_device_id` under `transfer_id`, as a task in the
/// `building` state. The recipient must be a verified member and the log must have caught up
/// with its arrival (`cursor >= joined_seq`): the snapshot is taken at the cursor.
pub(crate) fn new_export_row(
    db: &Db<'_>,
    to_device_id: &str,
    transfer_id: &str,
    now_ms: i64,
) -> Result<()> {
    let peer = db
        .device(to_device_id)?
        .filter(|d| d.state == DeviceState::Verified)
        .ok_or_else(|| CoreError::input("recipient is not a verified member"))?;
    if peer.joined_seq > db.cursor()? {
        return Err(CoreError::input(
            "not synchronised up to the recipient's arrival",
        ));
    }
    let mut t = TransferRow::new(transfer_id, "export", to_device_id, "building", now_ms);
    t.as_of_seq = db.cursor()?;
    db.put_transfer(&t)
}

impl Engine {
    /// Tasks, oldest first.
    pub fn transfers(&self) -> Result<Vec<TransferView>> {
        let metered = self.is_network_metered();
        self.store.read(|db| {
            let devices = db.devices()?;
            db.transfers()?
                .into_iter()
                .map(|t| {
                    Ok(TransferView {
                        peer_name: devices
                            .iter()
                            .find(|d| d.device_id == t.peer_device_id)
                            .map_or_else(|| "Appareil".into(), |d| d.name.clone()),
                        finished: is_final_state(&t.state),
                        paused_metered: metered
                            && is_bulk_phase(&t.role, &t.state)
                            && held_on_metered(db, &t.transfer_id)?,
                        transfer_id: t.transfer_id,
                        role: t.role,
                        peer_device_id: t.peer_device_id,
                        state: t.state,
                        items_total: t.items_total,
                        items_done: t.items_done,
                        files_total: t.files_total,
                        files_done: t.files_done,
                        outcome: t.outcome,
                        error: t.error,
                    })
                })
                .collect()
        })
    }

    /// Sends the whole feed (secrets and files included) to `to_device_id`, a verified
    /// member. Synchronises first (`cursor >= joined_seq` of the recipient), and is refused
    /// while another synchronisation runs: this device may not have caught up. Returns the
    /// transfer id; progress and completion are visible through [`transfers`](Self::transfers).
    pub fn start_export(&self, to_device_id: &str) -> Result<String> {
        let active = self.active()?;
        let me = active.device_id.clone();
        if to_device_id == me {
            return Err(CoreError::input("cannot transfer history to oneself"));
        }
        if self.limits().transfer_max_open.is_none() {
            return Err(CoreError::input(
                "the relay does not support history transfer",
            ));
        }
        let report = self.sync()?;
        if report.offline {
            return Err(CoreError::Network {
                reason: "offline".into(),
            });
        }
        if report.already_running {
            return Err(CoreError::input(
                "a synchronisation is running, try again when it is done",
            ));
        }
        let now = self.clock.now_ms();
        let tid = new_uuid()?;
        // Erased during the sync: nothing is written into the emptied store.
        self.live_tx(&active, |db| new_export_row(db, to_device_id, &tid, now))?;
        self.step_transfers()?;
        Ok(tid)
    }

    /// Lets a waiting incoming transfer run (when `auto_import` is off).
    pub fn accept_import(&self, transfer_id: &str) -> Result<()> {
        let active = self.active()?;
        self.live_tx(&active, |db| {
            let mut t = db
                .transfer(transfer_id)?
                .filter(|t| t.role == "import" && t.state == "received")
                .ok_or_else(|| CoreError::input("no such incoming transfer"))?;
            t.state = "accepted".into();
            t.updated_at_ms = self.clock.now_ms();
            db.put_transfer(&t)
        })?;
        self.step_transfers()
    }

    /// Refuses an incoming transfer (the relay is told `declined`).
    pub fn decline_import(&self, transfer_id: &str) -> Result<()> {
        self.close_transfer(transfer_id, "declined", "declined")
    }

    /// Cancels a running export or import.
    pub fn cancel_transfer(&self, transfer_id: &str) -> Result<()> {
        self.close_transfer(transfer_id, "cancelled", "cancelled")
    }

    fn close_transfer(&self, transfer_id: &str, state: &str, outcome: &str) -> Result<()> {
        let _g = self.serial(&self.transfer_lock);
        let Some(mut t) = self.store.read(|db| db.transfer(transfer_id))? else {
            return Ok(());
        };
        if is_final_state(&t.state) {
            return Ok(());
        }
        if t.state != "received" || t.role == "import" {
            let _ = self.authed(|| self.transport.delete_transfer(transfer_id, outcome));
        }
        t.state = state.into();
        t.outcome = Some(outcome.into());
        t.updated_at_ms = self.clock.now_ms();
        self.finish_transfer_row(&t)?;
        self.notify();
        Ok(())
    }

    // -----------------------------------------------------------------------
    // LAN shortcut (`docs/lan-history-transfer.md`)
    // -----------------------------------------------------------------------

    /// Serves the blobs of an export on the local network and returns the `ip:port` strings to
    /// hand to the recipient **through an end-to-end encrypted channel** (never in clear
    /// through the relay). The list is empty when this device has no private address.
    ///
    /// The export must be ready (its blobs built, the LAN enabled then) and not finished. The
    /// server stops with [`stop_transfer_lan_server`](Self::stop_transfer_lan_server), when the
    /// transfer ends and when the engine is dropped. Calling it again returns the same server.
    pub fn start_transfer_lan_server(&self, transfer_id: &str) -> Result<Vec<String>> {
        if !self.cfg.lan_transfer_enabled {
            return Err(CoreError::input("LAN transfer is disabled"));
        }
        self.active()?;
        let port = {
            // Held from the look at the row to the insertion: a transfer that ends meanwhile
            // drops the server after it is here.
            let mut lan = lock(&self.lan)?;
            if let Some(server) = lan.servers.get(transfer_id) {
                server.local_addr().port()
            } else {
                let server = self.serve_export(transfer_id)?;
                let port = server.local_addr().port();
                lan.servers.insert(transfer_id.to_owned(), server);
                port
            }
        };
        // The listener is IPv4: an IPv6 address would lead nowhere.
        Ok(local_lan_candidates(port)
            .into_iter()
            .filter(SocketAddr::is_ipv4)
            .map(|a| a.to_string())
            .collect())
    }

    fn serve_export(&self, transfer_id: &str) -> Result<LanServerHandle> {
        let (t, uploads) = self.store.read(|db| {
            let t = db
                .transfer(transfer_id)?
                .filter(|t| {
                    t.role == "export" && matches!(t.state.as_str(), "uploading" | "posted")
                })
                .ok_or_else(|| CoreError::input("no export ready to serve"))?;
            if db
                .device(&t.peer_device_id)?
                .is_none_or(|d| d.state != DeviceState::Verified)
            {
                return Err(CoreError::input("recipient is not a verified member"));
            }
            Ok((t, db.blob_uploads("transfer", transfer_id)?))
        })?;
        let key = LanSessionKey::derive(&self.history_key_of(&t)?, transfer_id)?;
        let mut blobs = HashMap::with_capacity(uploads.len());
        for b in uploads {
            blobs.insert(
                parse_uuid(&b.blob_id, "blob id")?,
                self.store.file_path(&b.path),
            );
        }
        let bind = LAN_BIND.parse().map_err(|_| CoreError::Internal {
            reason: "lan bind address".into(),
        })?;
        LanBlobServer::start(bind, key, blobs)
    }

    /// Stops serving an export on the local network. Nothing happens if it was not served.
    pub fn stop_transfer_lan_server(&self, transfer_id: &str) -> Result<()> {
        // Joining the threads of the server does not keep the lock.
        let server = lock(&self.lan)?.servers.remove(transfer_id);
        drop(server);
        Ok(())
    }

    /// The `ip:port` candidates of the sender of an incoming transfer, as
    /// [`start_transfer_lan_server`](Self::start_transfer_lan_server) returned them there. Kept
    /// in memory, at most 8, replaced by each call (an empty list forgets them). Blobs not yet
    /// downloaded are asked there first, then to the relay: set them before
    /// [`accept_import`](Self::accept_import) when `auto_import` is off.
    pub fn set_transfer_lan_peers(&self, transfer_id: &str, addrs: Vec<String>) -> Result<()> {
        if !self.cfg.lan_transfer_enabled {
            return Err(CoreError::input("LAN transfer is disabled"));
        }
        let mut parsed = Vec::new();
        for a in &addrs {
            let a: SocketAddr = a
                .parse()
                .ok()
                .filter(|a: &SocketAddr| {
                    a.port() != 0 && crate::runtime::lan_transfer::is_local_peer(a.ip())
                })
                .ok_or_else(|| CoreError::input("not a local ip:port address"))?;
            if parsed.len() < MAX_LAN_PEERS && !parsed.contains(&a) {
                parsed.push(a);
            }
        }
        let mut lan = lock(&self.lan)?;
        self.store
            .read(|db| db.transfer(transfer_id))?
            .filter(|t| t.role == "import" && !is_final_state(&t.state))
            .ok_or_else(|| CoreError::input("no such incoming transfer"))?;
        if parsed.is_empty() {
            lan.peers.remove(transfer_id);
        } else {
            lan.peers.insert(
                transfer_id.to_owned(),
                LanPeers {
                    addrs: parsed,
                    failed: false,
                },
            );
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn lan_server_port(&self, transfer_id: &str) -> Option<u16> {
        let lan = lock(&self.lan).ok()?;
        lan.servers.get(transfer_id).map(|s| s.local_addr().port())
    }

    /// Stops every server and forgets every peer (the identity is being erased).
    pub(crate) fn lan_clear(&self) {
        let old = lock(&self.lan).map(|mut lan| std::mem::take(&mut *lan));
        drop(old);
    }

    /// Drops the servers and peers of the transfers that are over, and the servers whose
    /// recipient is not a verified member any more.
    pub(crate) fn lan_prune(&self) {
        let mut stopped = Vec::new();
        {
            let Ok(mut lan) = lock(&self.lan) else {
                return;
            };
            if lan.servers.is_empty() && lan.peers.is_empty() {
                return;
            }
            // `None`: over, or unreadable. `Some(false)`: the other end may not be served.
            let state = |tid: &str| {
                self.store
                    .read(|db| {
                        let Some(t) = db.transfer(tid)?.filter(|t| !is_final_state(&t.state))
                        else {
                            return Ok(None);
                        };
                        let peer = db.device(&t.peer_device_id)?;
                        Ok(Some(peer.is_some_and(|d| d.state == DeviceState::Verified)))
                    })
                    .unwrap_or(None)
            };
            lan.peers.retain(|tid, _| state(tid).is_some());
            let over: Vec<String> = lan
                .servers
                .keys()
                .filter(|tid| state(tid) != Some(true))
                .cloned()
                .collect();
            for tid in over {
                stopped.extend(lan.servers.remove(&tid));
            }
        }
        drop(stopped);
    }

    /// A new attempt at an import tries the LAN again.
    fn lan_new_attempt(&self, transfer_id: &str) {
        if let Ok(mut state) = lock(&self.lan) {
            if let Some(p) = state.peers.get_mut(transfer_id) {
                p.failed = false;
            }
        }
    }

    /// The way to the sender of an import, if the LAN is enabled.
    fn lan_source(&self, t: &TransferRow) -> Option<LanSource> {
        if !self.cfg.lan_transfer_enabled {
            return None;
        }
        let key = LanSessionKey::derive(&self.history_key_of(t).ok()?, &t.transfer_id).ok()?;
        Some(LanSource {
            transfer_id: t.transfer_id.clone(),
            key,
        })
    }

    /// No more LAN until the next attempt or new addresses.
    pub(crate) fn lan_give_up(&self, lan: &LanSource) {
        if let Ok(mut state) = lock(&self.lan) {
            if let Some(p) = state.peers.get_mut(&lan.transfer_id) {
                p.failed = true;
            }
        }
    }

    /// [`fetch_blob`](Self::fetch_blob), after asking the sender on the local network. Whatever
    /// goes wrong there, the relay takes over from the bytes already staged.
    pub(crate) fn fetch_blob_lan_first(
        &self,
        lan: Option<&LanSource>,
        blob_id: &str,
        total: u64,
        staging: &Path,
        go: &dyn Fn() -> bool,
    ) -> std::result::Result<(), StepErr> {
        if let Some(lan) = lan {
            if self.fetch_from_lan(lan, blob_id, total, staging).is_err() {
                self.lan_give_up(lan);
            }
        }
        self.fetch_blob(blob_id, total, staging, go)
    }

    /// Appends to `staging` what the sender serves of the blob. Nothing to do (`Ok`) without a
    /// usable address.
    fn fetch_from_lan(
        &self,
        lan: &LanSource,
        blob_id: &str,
        total: u64,
        staging: &Path,
    ) -> Result<()> {
        let mut have = std::fs::metadata(staging).map(|m| m.len()).unwrap_or(0);
        if have >= total {
            return Ok(());
        }
        let addrs = match lock(&self.lan)?.peers.get(&lan.transfer_id) {
            Some(p) if !p.failed => p.addrs.clone(),
            _ => return Ok(()),
        };
        let id = parse_uuid(blob_id, "blob id")?;
        let mut client =
            LanBlobClient::connect_first(&addrs, lan.key.clone(), DEFAULT_CONNECT_TIMEOUT)?;
        // The address that answered goes first: the next blob does not wait for the others.
        if let Some(p) = lock(&self.lan)?.peers.get_mut(&lan.transfer_id) {
            if let Some(i) = p.addrs.iter().position(|a| *a == client.peer_addr()) {
                p.addrs[..=i].rotate_right(1);
            }
        }
        if let Some(dir) = staging.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(staging)?;
        while have < total {
            // `NotFound` leaves the LAN shortcut enabled for other blobs (e.g. a leftover remote
            // file from an earlier transfer not in this server's allowlist) and falls back to the
            // relay for this blob only.
            let Some(data) = client.get_blob_range(id, have, total - have)? else {
                break;
            };
            file.write_all(&data)?;
            have += data.len() as u64;
        }
        file.sync_all()?;
        Ok(())
    }

    /// Whether the staged part `index` is authentic and whole.
    fn part_opens(
        &self,
        hk: &HistoryKey,
        m: &HistoryTransfer,
        index: u32,
        path: &Path,
    ) -> Result<bool> {
        let dec = HistoryPartDecryptor::new(hk, m, index)?;
        let mut f = std::fs::File::open(path)?;
        let mut buf = vec![0u8; CHUNK_CIPHERTEXT_SIZE];
        loop {
            let k = read_full(&mut f, &mut buf)?;
            if k == 0 {
                break;
            }
            match dec.update(&buf[..k]) {
                Ok(plain) => drop(Zeroizing::new(plain)),
                Err(_) => return Ok(false),
            }
        }
        Ok(dec.finalize().map(Zeroizing::new).is_ok())
    }

    /// Persists a final state and erases the staging area and the history key.
    fn finish_transfer_row(&self, t: &TransferRow) -> Result<()> {
        let mut t = t.clone();
        t.history_key_sealed = None;
        t.temp_key_sealed = None;
        self.store.tx(|db| {
            db.delete_blob_uploads("transfer", &t.transfer_id)?;
            forget_allowance(db, &t.transfer_id)?;
            db.put_transfer(&t)
        })?;
        // Before the files it serves go.
        self.lan_prune();
        // Never a directory named by anything but a transfer id (a row stored by an older build
        // from a relay event could carry `..`).
        if is_transfer_id(&t.transfer_id) {
            for sub in ["export", "import"] {
                let _ = std::fs::remove_dir_all(
                    self.store.file_path(&format!("{sub}/{}", t.transfer_id)),
                );
            }
        }
        Ok(())
    }

    fn fail_transfer(&self, t: &mut TransferRow, code: &str, tell_relay: bool) -> Result<()> {
        if tell_relay {
            let _ = self.authed(|| self.transport.delete_transfer(&t.transfer_id, "failed"));
        }
        t.state = "failed".into();
        t.error = Some(code.into());
        t.updated_at_ms = self.clock.now_ms();
        self.finish_transfer_row(t)
    }

    pub(crate) fn step_transfers_quiet(&self) {
        if self.step_transfers().is_ok() {
            self.notify();
        }
    }

    /// Advances every unfinished task as far as possible. A task that cannot go further
    /// now (offline, relay limit, metered network: `runtime::metered`) is left as is and
    /// retried at the next call.
    pub fn step_transfers(&self) -> Result<()> {
        // A recipient removed without an event of the log (the list of the relay).
        self.lan_prune();
        let Some(_g) = self.try_serial(&self.transfer_lock) else {
            return Ok(());
        };
        // Exports announced at pairing become tasks as soon as the log has caught up with the
        // new device (`pairing-v1.md` §9 step 4).
        self.promote_announced_exports()?;
        let rows = self.store.read(|db| db.transfers())?;
        for t in rows.into_iter().filter(|t| !is_final_state(&t.state)) {
            let id = t.transfer_id.clone();
            if !is_transfer_id(&id) {
                // Stored by a build that took the relay's id as it came: ended here, without a
                // request and without touching a path made from it.
                let mut t = t;
                t.state = "failed".into();
                t.error = Some("transfer id".into());
                t.updated_at_ms = self.clock.now_ms();
                self.finish_transfer_row(&t)?;
                continue;
            }
            let result = if t.role == "export" {
                self.step_export(t)
            } else {
                self.step_import(t)
            };
            match result {
                Ok(()) => {}
                // Not reachable now, or the disk is too full: keep the task, try again later.
                Err(
                    CoreError::Network { .. }
                    | CoreError::Blocked { .. }
                    | CoreError::InsufficientSpace,
                ) => {}
                // The relay cannot answer for this task now (overloaded, rate limit, no space
                // mounted, session to renew): same, the task waits.
                Err(CoreError::Relay { status, ref code })
                    if status >= 500 || status == 429 || answer_proves_nothing(code) => {}
                Err(e) => {
                    // A local failure ends this task, not the others.
                    if let Some(mut t) = self.store.read(|db| db.transfer(&id))? {
                        if !is_final_state(&t.state) {
                            self.fail_transfer(&mut t, e.code(), true)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn step_transfer_relay<T>(&self, r: std::result::Result<T, StepErr>) -> Result<T> {
        match r {
            Ok(v) => Ok(v),
            Err(StepErr::Relay(e)) => Err(e.into()),
            Err(StepErr::Local(e)) => Err(e),
        }
    }

    // -----------------------------------------------------------------------
    // Export
    // -----------------------------------------------------------------------

    fn step_export(&self, mut t: TransferRow) -> Result<()> {
        loop {
            if is_bulk_phase(&t.role, &t.state) && self.transfer_deferred(&t.transfer_id) {
                return Ok(());
            }
            match t.state.as_str() {
                "building" => {
                    if let Err(e) = self.export_build(&mut t) {
                        // Built again from scratch later: what was written must not keep the
                        // disk full meanwhile.
                        if e == CoreError::InsufficientSpace && is_transfer_id(&t.transfer_id) {
                            let _ = std::fs::remove_dir_all(
                                self.store.file_path(&format!("export/{}", t.transfer_id)),
                            );
                        }
                        return Err(e);
                    }
                }
                "uploading" => {
                    self.ensure_session()?;
                    let uploads = self
                        .store
                        .read(|db| db.blob_uploads("transfer", &t.transfer_id))?;
                    let go = || !self.transfer_deferred(&t.transfer_id);
                    for b in &uploads {
                        match self.upload_blob_while(b, &go) {
                            Ok(()) => {}
                            Err(StepErr::Relay(RelayError::Api(p)))
                                if p.status < 500
                                    && p.status != 429
                                    && !answer_proves_nothing(&p.code) =>
                            {
                                return self.fail_transfer(&mut t, &p.code, false);
                            }
                            Err(e) => return self.step_transfer_relay(Err(e)),
                        }
                    }
                    let post = PostTransfer {
                        transfer_id: t.transfer_id.clone(),
                        manifest: t.manifest.clone().unwrap_or_default(),
                        blob_ids: uploads.iter().map(|b| b.blob_id.clone()).collect(),
                    };
                    match self.authed(|| self.transport.post_transfer(&post)) {
                        Ok(_) => {
                            t.state = "posted".into();
                            t.updated_at_ms = self.clock.now_ms();
                            self.store.tx(|db| db.put_transfer(&t))?;
                        }
                        // Too many open transfers to that device: wait.
                        Err(RelayError::Api(p)) if p.code == "transfer_limit" => return Ok(()),
                        Err(RelayError::Api(p))
                            if p.status < 500
                                && p.status != 429
                                && !answer_proves_nothing(&p.code) =>
                        {
                            let code = if p.code == "payload_too_large" {
                                "too_large"
                            } else {
                                &p.code
                            };
                            return self.fail_transfer(&mut t, code, false);
                        }
                        Err(e) => return Err(e.into()),
                    }
                }
                // Waiting for `history_transfer_closed`; the files can go.
                _ => return Ok(()),
            }
            self.notify();
        }
    }

    fn export_build(&self, t: &mut TransferRow) -> Result<()> {
        let a = self.active()?;
        let limits = self.limits();
        let tid = t.transfer_id.clone();
        let dir_rel = format!("export/{tid}");
        let dir = self.store.file_path(&dir_rel);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;

        let hk = HistoryKey::generate()?;
        let (rows, devices, pins, archives, reads, recipient_ed, skipped) =
            self.read_crypto(|c, _| {
                self.store.read(|db| {
                    let mut rows: Vec<ItemRow> = Vec::new();
                    let mut skipped = 0u64;
                    for r in db.items()? {
                        match r.status {
                            ItemStatus::Readable
                                if r.send_status.is_none_or(|s| {
                                    s == crate::runtime::store::SendStatus::Sent
                                }) =>
                            {
                                rows.push(r);
                            }
                            // Still in the outbox: it will reach the recipient through the log.
                            ItemStatus::Readable => {}
                            ItemStatus::Unreadable(_) => skipped += 1,
                        }
                    }
                    rows.sort_by_key(|r| (r.seq, r.created_at_ms));
                    let devices = db.devices()?;
                    let peer = c
                        .trust
                        .members()
                        .into_iter()
                        .find(|m| m.device_id().is_ok_and(|id| id == t.peer_device_id))
                        .ok_or_else(|| CoreError::input("recipient is not a trusted member"))?;
                    Ok((
                        rows,
                        devices,
                        c.pins.clone(),
                        c.archives.clone(),
                        c.reads.clone(),
                        peer.ed25519,
                        skipped,
                    ))
                })
            })?;

        // 1. Index, written through a temporary encryption (no plaintext index on disk).
        let header = HistoryHeader {
            space_id: a.space_id.clone(),
            transfer_id: tid.clone(),
            as_of_seq: t.as_of_seq,
            source_device: a.device_id.clone(),
        };
        let mut writer = HistoryIndexWriter::new(&header)?;
        let temp = ChunkEncryptor::new(&tid, TEMP_INDEX_ATTACHMENT)?;
        let temp_path = dir.join("index.tmp");
        let mut temp_file = std::fs::File::create(&temp_path)?;
        let mut push = |line: Vec<u8>| -> Result<()> {
            let line = Zeroizing::new(line);
            temp_file.write_all(&temp.update(&line)?)?;
            Ok(())
        };
        push(writer.header_line()?)?;
        for d in &devices {
            push(writer.device_line(&HistoryDevice {
                device_id: d.device_id.clone(),
                name: d.name.clone(),
                platform: d.platform.clone(),
                revoked: matches!(d.state, DeviceState::Revoked | DeviceState::RevokedByRelay),
            })?)?;
        }
        // The padding of the files (spec §6.7) is settled before the first line is written, since
        // the lines carry the lengths. The index comes on top of the files: its size is estimated
        // from the sealed items, generously.
        let sizes = self.store.read(|db| db.all_file_sizes())?;
        let index_estimate = rows
            .iter()
            .map(|r| r.sealed.as_ref().map_or(0, Vec::len) as u64 + 1_024)
            .sum::<u64>()
            + 512 * sizes.len() as u64
            + (1 << 20);
        let padding = PaddingLevel::fitting(
            &sizes,
            limits.max_blob_bytes,
            limits
                .max_transfer_bytes
                .unwrap_or(u64::MAX)
                .saturating_sub(index_estimate),
        );
        // What gets written here: the index twice (temporary, then in parts) and a copy of each
        // available file of the exported items (skipping `unavailable` files so long-purged
        // attachments do not block an export that fits). Downloading a `Remote` file is counted
        // once more so we do not run out of space midway through rebuilding the export.
        let guard_bytes = self.store.read(|db| {
            let mut total = index_estimate.saturating_mul(2);
            for row in &rows {
                if row.sealed.is_none() {
                    continue;
                }
                for f in db.files(&row.item_id)? {
                    match f.state {
                        FileState::Done => {
                            total = total.saturating_add(padding.blob_len(f.size));
                        }
                        FileState::Remote => {
                            let blen = f.blob_size.unwrap_or_else(|| padding.blob_len(f.size));
                            total = total
                                .saturating_add(blen)
                                .saturating_add(padding.blob_len(f.size));
                        }
                        FileState::Unavailable => {}
                    }
                }
            }
            Ok(total)
        })?;
        self.ensure_free_space(guard_bytes)?;
        let mut file_uploads: Vec<BlobUpload> = Vec::new();
        let mut items_total = 0u64;
        let mut files_total = 0u64;
        for row in &rows {
            let Some(sealed) = &row.sealed else { continue };
            let item = a.lsk.open_item(sealed, &row.item_id)?;
            // Removed attachments are exported as removed, whatever the scope (spec §8.10.5).
            let removed = self
                .store
                .read(|db| crate::runtime::removal::removed_slots(db, &item, &[]))?;
            let mut files = Vec::with_capacity(item.attachments.len());
            for (i, att) in item.attachments.iter().enumerate() {
                let idx = u32::try_from(i).map_err(|_| CoreError::input("too many attachments"))?;
                if removed.contains(&idx) {
                    files.push(None);
                    continue;
                }
                // A file this device never opened is still on the relay: it is fetched now
                // (the new device must not get it as "unavailable" for good). A network
                // failure fails this step, which is retried; only a file gone everywhere
                // is exported as unavailable.
                let go = || !self.transfer_deferred(&tid);
                let src = self.local_encrypted_copy(row, &item, idx, &go)?;
                files.push(match src {
                    None => None,
                    Some((file, src)) => {
                        let blob_id = new_blob_id()?;
                        let rel = format!("{dir_rel}/{blob_id}");
                        let dest = self.store.file_path(&rel);
                        let fin = reencrypt_file(
                            &src,
                            &local_attachment(att, &file),
                            &dest,
                            &row.item_id,
                            idx,
                        )?;
                        let blob_size = pad_copy(&dest, padding.blob_len(fin.size))?;
                        file_uploads.push(BlobUpload {
                            blob_id: blob_id.clone(),
                            size: blob_size.unwrap_or(encrypted_attachment_len(fin.size)),
                            path: rel,
                        });
                        files_total += 1;
                        Some(TransferredFile {
                            blob_id,
                            file_key: fin.file_key.to_vec(),
                            nonce_prefix: fin.nonce_prefix,
                            blob_size,
                        })
                    }
                });
            }
            let entry = HistoryItem {
                item,
                origin_seq: row.seq,
                received_at_ms: row.received_at_ms,
                read: row.read,
                kept: row.kept,
                files,
                removed_attachments: removed.iter().copied().collect(),
                pin: pins.state(&row.item_id),
                archive: archives.state(&row.item_id),
                read_at_ms: reads.state(&row.item_id).map(|s| s.at_ms),
            };
            push(writer.item_line(&entry)?)?;
            items_total += 1;
        }
        push(writer.end_line(skipped)?)?;
        let fin = temp.finalize()?;
        temp_file.write_all(&fin.ciphertext)?;
        temp_file.sync_all()?;
        drop(temp_file);

        // 2. Cut into encrypted parts.
        let n = history_part_count(fin.size, limits.max_blob_bytes)?;
        let cap = history_part_capacity(limits.max_blob_bytes)?;
        let mut parts = PartSink {
            hk: &hk,
            tid: &tid,
            n,
            cap,
            dir_rel: &dir_rel,
            store: &self.store,
            current: None,
            out: Vec::new(),
        };
        let reader_att = Attachment {
            blob_id: tid.clone(),
            name: String::new(),
            mime: String::new(),
            size: fin.size,
            file_key: fin.file_key.to_vec(),
            nonce_prefix: fin.nonce_prefix.clone(),
            thumbnail: None,
            blob_size: None,
        };
        let dec = ChunkDecryptor::new(&tid, TEMP_INDEX_ATTACHMENT, &reader_att)?;
        let mut src = std::fs::File::open(&temp_path)?;
        let mut buf = vec![0u8; CHUNK_CIPHERTEXT_SIZE];
        loop {
            let k = read_full(&mut src, &mut buf)?;
            if k == 0 {
                break;
            }
            let plain = Zeroizing::new(dec.update(&buf[..k])?);
            parts.push(&plain)?;
        }
        dec.finalize()?;
        let part_sink = parts.finish()?;
        drop(src);
        let _ = std::fs::remove_file(&temp_path);
        if u32::try_from(part_sink.len()) != Ok(n) {
            return Err(CoreError::Internal {
                reason: "history part count mismatch".into(),
            });
        }

        // 3. Signed manifest.
        let manifest = self.read_crypto(|c, a| {
            let history_parts: Vec<HistoryPart> =
                part_sink.iter().map(|(p, _)| p.clone()).collect();
            c.trust.create_history_transfer(
                &a.keys,
                &recipient_ed,
                &tid,
                t.as_of_seq,
                u64::try_from(self.clock.now_ms()).unwrap_or(0),
                &hk,
                &history_parts,
            )
        })?;
        // The sender keeps the history key (sealed) only to serve this export on the local
        // network; it goes with the end of the transfer.
        if self.cfg.lan_transfer_enabled {
            let bytes = Zeroizing::new(hk.to_bytes());
            t.history_key_sealed = Some(
                self.store
                    .read(|db| db.seal_secret(&format!("history_key:{tid}"), &bytes))?,
            );
        }
        t.manifest = Some(manifest.to_bytes()?);
        t.index_len = fin.size;
        t.items_total = items_total;
        t.skipped_unreadable = skipped;
        t.files_total = files_total;
        t.state = "uploading".into();
        t.updated_at_ms = self.clock.now_ms();
        self.store.tx(|db| {
            db.delete_blob_uploads("transfer", &tid)?;
            for (_, b) in &part_sink {
                db.put_blob_upload("transfer", &tid, b)?;
            }
            for b in &file_uploads {
                db.put_blob_upload("transfer", &tid, b)?;
            }
            db.put_transfer(t)
        })
    }

    // -----------------------------------------------------------------------
    // Import
    // -----------------------------------------------------------------------

    fn step_import(&self, mut t: TransferRow) -> Result<()> {
        self.lan_new_attempt(&t.transfer_id);
        loop {
            match t.state.as_str() {
                "received" if !self.cfg.auto_import => return Ok(()),
                "received" | "accepted" => {
                    t.state = "verifying".into();
                    self.store.tx(|db| db.put_transfer(&t))?;
                }
                "verifying" => {
                    self.ensure_session()?;
                    let info = match self.authed(|| self.transport.get_transfer(&t.transfer_id)) {
                        Ok(i) => i,
                        Err(RelayError::Api(p)) if p.status == 404 => {
                            return self.fail_transfer(&mut t, "expired", false);
                        }
                        Err(e) => return Err(e.into()),
                    };
                    let verified = HistoryTransfer::from_bytes(&info.manifest).and_then(|m| {
                        if m.transfer_id != t.transfer_id {
                            return Err(CoreError::statement("manifest of another transfer"));
                        }
                        let hk =
                            self.read_crypto(|c, a| c.trust.verify_history_transfer(&m, &a.keys))?;
                        Ok((m, hk))
                    });
                    let (m, hk) = match verified {
                        Ok(v) => v,
                        Err(e) => return self.fail_transfer(&mut t, e.code(), true),
                    };
                    t.manifest = Some(info.manifest.clone());
                    t.as_of_seq = m.as_of_seq;
                    t.state = "downloading".into();
                    t.updated_at_ms = self.clock.now_ms();
                    let sealed = self.store.read(|db| {
                        db.seal_secret(&format!("history_key:{}", t.transfer_id), &hk.to_bytes())
                    })?;
                    t.history_key_sealed = Some(sealed);
                    self.store.tx(|db| db.put_transfer(&t))?;
                }
                // `files` is held inside `import_files`, so that a transfer without any file
                // left to fetch ends.
                "downloading" if self.transfer_deferred(&t.transfer_id) => return Ok(()),
                "downloading" => {
                    let m = self.manifest_of(&t)?;
                    let info = match self.authed(|| self.transport.get_transfer(&t.transfer_id)) {
                        Ok(i) => i,
                        Err(RelayError::Api(p)) if p.status == 404 => {
                            return self.fail_transfer(&mut t, "expired", false);
                        }
                        Err(e) => return Err(e.into()),
                    };
                    let max_part = self.limits().max_blob_bytes;
                    let lan = self.lan_source(&t);
                    for (i, part) in m.parts.iter().enumerate() {
                        let Some(b) = info.blobs.iter().find(|b| b.blob_id == part.blob_id) else {
                            return self.fail_transfer(&mut t, "part_missing", true);
                        };
                        // The size comes from the relay: never download more than a blob
                        // may hold.
                        if b.size > max_part {
                            return self.fail_transfer(&mut t, "part_too_large", true);
                        }
                        let path = self
                            .store
                            .file_path(&format!("import/{}/part-{i}", t.transfer_id));
                        let have = std::fs::metadata(&path).map_or(0, |m| m.len());
                        if have < b.size {
                            self.ensure_free_space(b.size - have)?;
                        }
                        let go = || !self.transfer_deferred(&t.transfer_id);
                        self.step_transfer_relay(self.fetch_blob_lan_first(
                            lan.as_ref(),
                            &b.blob_id,
                            b.size,
                            &path,
                            &go,
                        ))?;
                        // A part that does not open would end the transfer at the import: if
                        // the local network may have written it, the relay is asked again.
                        if let Some(lan) = &lan {
                            let hk = self.history_key_of(&t)?;
                            let index =
                                u32::try_from(i).map_err(|_| CoreError::input("too many parts"))?;
                            if !self.part_opens(&hk, &m, index, &path)? {
                                self.lan_give_up(lan);
                                std::fs::remove_file(&path)?;
                                self.step_transfer_relay(
                                    self.fetch_blob(&b.blob_id, b.size, &path, &go),
                                )?;
                            }
                        }
                    }
                    t.state = "importing".into();
                    self.store.tx(|db| db.put_transfer(&t))?;
                }
                "importing" => {
                    let m = self.manifest_of(&t)?;
                    let hk = self.history_key_of(&t)?;
                    if let Err(e) = self.import_index(&mut t, &m, &hk) {
                        return self.fail_transfer(&mut t, e.code(), true);
                    }
                    t.state = "files".into();
                    t.updated_at_ms = self.clock.now_ms();
                    self.store.tx(|db| db.put_transfer(&t))?;
                    let _ = std::fs::remove_dir_all(
                        self.store.file_path(&format!("import/{}", t.transfer_id)),
                    );
                }
                "files" => {
                    self.import_files(&mut t)?;
                    t.state = "finishing".into();
                    self.store.tx(|db| db.put_transfer(&t))?;
                }
                "finishing" => {
                    self.ensure_session()?;
                    match self.authed(|| self.transport.delete_transfer(&t.transfer_id, "imported"))
                    {
                        Ok(()) => {}
                        Err(RelayError::Api(p)) if p.status == 404 => {}
                        Err(e) => return Err(e.into()),
                    }
                    t.state = "done".into();
                    t.outcome = Some("imported".into());
                    t.updated_at_ms = self.clock.now_ms();
                    self.finish_transfer_row(&t)?;
                    self.notify();
                    return Ok(());
                }
                _ => return Ok(()),
            }
            self.notify();
        }
    }

    fn manifest_of(&self, t: &TransferRow) -> Result<HistoryTransfer> {
        HistoryTransfer::from_bytes(
            t.manifest
                .as_deref()
                .ok_or_else(|| CoreError::input("transfer without manifest"))?,
        )
    }

    fn history_key_of(&self, t: &TransferRow) -> Result<HistoryKey> {
        let sealed = t
            .history_key_sealed
            .as_deref()
            .ok_or_else(|| CoreError::input("transfer without key"))?;
        let bytes = self
            .store
            .read(|db| db.open_secret(&format!("history_key:{}", t.transfer_id), sealed))?;
        HistoryKey::from_bytes(&bytes)
    }

    /// Decrypts the staged parts in order and imports the entries (idempotent).
    fn import_index(
        &self,
        t: &mut TransferRow,
        m: &HistoryTransfer,
        hk: &HistoryKey,
    ) -> Result<()> {
        let mut reader = HistoryIndexReader::new(m)?;
        let n = u32::try_from(m.parts.len()).map_err(|_| CoreError::input("too many parts"))?;
        for p in 0..n {
            let dec = HistoryPartDecryptor::new(hk, m, p)?;
            let path = self
                .store
                .file_path(&format!("import/{}/part-{p}", t.transfer_id));
            let mut f = std::fs::File::open(path)?;
            let mut buf = vec![0u8; CHUNK_CIPHERTEXT_SIZE];
            loop {
                let k = read_full(&mut f, &mut buf)?;
                if k == 0 {
                    break;
                }
                let plain = Zeroizing::new(dec.update(&buf[..k])?);
                let entries = reader.feed(&plain)?;
                self.import_entries(t, entries)?;
            }
            let tail = Zeroizing::new(dec.finalize()?);
            let entries = reader.feed(&tail)?;
            self.import_entries(t, entries)?;
        }
        let summary = reader.finish()?;
        t.items_total = summary.items;
        t.skipped_unreadable = summary.skipped_unreadable;
        Ok(())
    }

    fn import_entries(&self, t: &mut TransferRow, entries: Vec<HistoryEntry>) -> Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        let tid = t.transfer_id.clone();
        let as_of_seq = t.as_of_seq;
        let done = self.with_crypto(|c, db, a| {
            let mut done = 0u64;
            for e in entries {
                match e {
                    HistoryEntry::Device(d) => {
                        if db.device(&d.device_id)?.is_none() {
                            db.put_device(&DeviceRow {
                                device_id: d.device_id,
                                name: d.name,
                                platform: d.platform,
                                ed25519: None,
                                x25519: None,
                                state: if d.revoked {
                                    DeviceState::Revoked
                                } else {
                                    DeviceState::Unverified
                                },
                                joined_seq: 0,
                                last_seen_at_ms: None,
                            })?;
                        }
                    }
                    HistoryEntry::Item(h) => {
                        let id = h.item.id.clone();
                        if db.is_tombstoned(&id)? {
                            continue;
                        }
                        // The pin converges even when the item is already here.
                        if let Some(pin) = h.pin {
                            if c.pins.merge(&id, pin)? {
                                if let Some(s) = c.pins.state(&id) {
                                    db.put_pin(&id, s)?;
                                }
                            }
                        }
                        // So does the archive state (spec §8.9.4).
                        if let Some(archive) = h.archive {
                            if c.archives.merge(&id, archive)? {
                                if let Some(s) = c.archives.state(&id) {
                                    db.put_archive(&id, s)?;
                                }
                            }
                        }
                        // The sender said what it knows of the pin and the archive: an item held out of
                        // the cleanup since a full resync is no longer, unless the sender was behind
                        // that resync (spec §8.8.6).
                        db.release_cleanup_hold(&id, as_of_seq)?;
                        // And the read state (spec §8.11.4), when the sender knew a decision.
                        let exists = db.item_exists(&id)?;
                        let mut resolved_read = None;
                        if let Some(at_ms) = h.read_at_ms {
                            let read = crate::ReadState {
                                read: h.read,
                                at_ms,
                            };
                            if c.reads.merge(&id, read)? {
                                if exists {
                                    db.put_read(&id, read)?;
                                } else {
                                    db.put_read_record(&id, read)?;
                                }
                                resolved_read = Some(read.read);
                            }
                        }
                        if exists {
                            continue;
                        }
                        // The decision this device knows wins over how the sender showed it.
                        let read = match resolved_read {
                            Some(r) => r,
                            None => c.reads.state(&id).map_or(h.read, |s| s.read),
                        };
                        let mut row = ItemRow {
                            item_id: id.clone(),
                            seq: h.origin_seq,
                            origin: ItemOrigin::Imported,
                            sender_device_id: h.item.source_device.clone(),
                            created_at_ms: h.item.created_at_ms,
                            received_at_ms: h.received_at_ms,
                            relay_expires_at_ms: None,
                            key_epoch: 0,
                            status: ItemStatus::Unreadable(UnreadableReason::Undecryptable),
                            sealed: None,
                            raw_envelope: None,
                            payload_expires_at_ms: None,
                            secret: false,
                            read_policy: "until_expiry".into(),
                            read,
                            kept: h.kept,
                            blobs: Vec::new(),
                            ring: false,
                            send_status: None,
                        };
                        // A removed attachment is emptied before the item is sealed: it never
                        // existed here (spec §8.10.5).
                        let removed = crate::runtime::removal::removed_slots(
                            db,
                            &h.item,
                            &h.removed_attachments,
                        )?;
                        let imported = crate::runtime::removal::emptied(&h.item, &removed)?;
                        fill_readable(&mut row, &imported, a)?;
                        db.put_item(&row)?;
                        for (i, att) in imported.attachments.iter().enumerate() {
                            let idx =
                                u32::try_from(i).map_err(|_| CoreError::input("attachments"))?;
                            if removed.contains(&idx) {
                                continue;
                            }
                            let file = match h.files.get(i).and_then(Option::as_ref) {
                                Some(f) => FileRow {
                                    item_id: id.clone(),
                                    idx,
                                    blob_id: Some(f.blob_id.clone()),
                                    size: att.size,
                                    key: Some(f.file_key.clone()),
                                    nonce_prefix: Some(f.nonce_prefix.clone()),
                                    blob_size: f.blob_size,
                                    state: FileState::Remote,
                                    path: None,
                                },
                                None => FileRow {
                                    item_id: id.clone(),
                                    idx,
                                    blob_id: None,
                                    size: att.size,
                                    key: None,
                                    nonce_prefix: None,
                                    blob_size: None,
                                    state: FileState::Unavailable,
                                    path: None,
                                },
                            };
                            db.put_file(&file)?;
                        }
                        done += 1;
                    }
                }
            }
            if let Some(mut row) = db.transfer(&tid)? {
                row.items_done += done;
                row.updated_at_ms = self.clock.now_ms();
                db.put_transfer(&row)?;
            }
            Ok(done)
        })?;
        t.items_done += done;
        self.notify();
        Ok(())
    }

    /// Downloads the files of the imported items while the transfer still exists.
    fn import_files(&self, t: &mut TransferRow) -> Result<()> {
        let a = self.active()?;
        let pending: Vec<(ItemRow, FileRow)> = self.store.read(|db| {
            let mut out = Vec::new();
            for row in db.items()? {
                if row.origin != ItemOrigin::Imported || row.status != ItemStatus::Readable {
                    continue;
                }
                for f in db.files(&row.item_id)? {
                    if f.state == FileState::Remote && f.key.is_some() {
                        out.push((row.clone(), f));
                    }
                }
            }
            Ok(out)
        })?;
        t.files_total = t.files_done + u64::try_from(pending.len()).unwrap_or(0);
        let tid = t.transfer_id.clone();
        if !pending.is_empty() {
            // Persist the total before downloading so a pause mid-file still shows it on screen.
            // Written on the row as it is now: the relay may have closed the transfer meanwhile.
            self.store.tx(
                |db| match db.transfer(&tid)?.filter(|r| !is_final_state(&r.state)) {
                    Some(mut r) if r.files_total != t.files_total => {
                        r.files_total = t.files_total;
                        db.put_transfer(&r)
                    }
                    _ => Ok(()),
                },
            )?;
        }
        let go = || !self.transfer_deferred(&tid);
        let lan = self.lan_source(t);
        for (row, file) in pending {
            if !go() {
                return Err(paused_error().into());
            }
            let Some(sealed) = &row.sealed else { continue };
            let item = a.lsk.open_item(sealed, &row.item_id)?;
            let Some(base) = item.attachments.get(file.idx as usize) else {
                continue;
            };
            let att = Attachment {
                blob_id: file.blob_id.clone().unwrap_or_default(),
                file_key: file.key.clone().unwrap_or_default(),
                nonce_prefix: file.nonce_prefix.clone().unwrap_or_default(),
                blob_size: file.blob_size,
                ..base.clone()
            };
            // Kept encrypted under FK' (sealed in `item_files`), decrypted on demand.
            let result =
                self.download_encrypted_via(&row.item_id, file.idx, &att, lan.as_ref(), &go);
            let new_state = match result {
                Ok(rel) => FileRow {
                    state: FileState::Done,
                    path: Some(rel),
                    ..file.clone()
                },
                // Purged / unknown on the relay, or corrupted: shown as unavailable.
                Err(StepErr::Relay(RelayError::Api(p))) if p.status == 404 => FileRow {
                    state: FileState::Unavailable,
                    ..file.clone()
                },
                Err(StepErr::Local(CoreError::DecryptionFailed | CoreError::StreamTruncated)) => {
                    FileRow {
                        state: FileState::Unavailable,
                        ..file.clone()
                    }
                }
                Err(StepErr::Relay(e)) => return Err(e.into()),
                Err(StepErr::Local(e)) => return Err(e),
            };
            t.files_done += 1;
            let kept = self.store.tx(|db| {
                // Removed while it downloaded: the row stays gone, the file goes.
                // (Its item erased meanwhile — deleted, read "after reading", expired — is the
                // same case: a row for it would have no item to belong to.)
                let gone = !db.item_exists(&row.item_id)?
                    || db.attachment_removal(&row.item_id, file.idx)?.is_some();
                if !gone {
                    db.put_file(&new_state)?;
                }
                db.put_transfer(t)?;
                Ok(!gone)
            })?;
            if !kept {
                if let Some(p) = &new_state.path {
                    let _ = std::fs::remove_file(self.store.file_path(p));
                }
            }
            self.notify();
        }
        Ok(())
    }
}

/// Re-encrypts the local encrypted copy `src` (opened with `src_att`) under a fresh key for
/// the transfer (`api-v1.md` §7.8). The plaintext only exists in memory, chunk by chunk.
pub(crate) fn reencrypt_file(
    src: &std::path::Path,
    src_att: &Attachment,
    dest: &std::path::Path,
    item_id: &str,
    idx: u32,
) -> Result<crate::stream::FinalizedAttachment> {
    let dec = ChunkDecryptor::new(item_id, idx, src_att)?;
    let enc = ChunkEncryptor::new(item_id, idx)?;
    let mut input = open_stream(src, src_att)?;
    let mut out = std::fs::File::create(dest)?;
    let mut buf = vec![0u8; CHUNK_CIPHERTEXT_SIZE];
    loop {
        let n = read_full(&mut input, &mut buf)?;
        if n == 0 {
            break;
        }
        let plain = Zeroizing::new(dec.update(&buf[..n])?);
        out.write_all(&enc.update(&plain)?)?;
    }
    dec.finalize()?;
    let fin = enc.finalize()?;
    out.write_all(&fin.ciphertext)?;
    out.sync_all()?;
    Ok(fin)
}

/// Writes the plaintext index as encrypted parts of at most `cap` bytes each.
struct PartSink<'a> {
    hk: &'a HistoryKey,
    tid: &'a str,
    n: u32,
    cap: u64,
    dir_rel: &'a str,
    store: &'a crate::runtime::store::Store,
    current: Option<(HistoryPartEncryptor, std::fs::File, String, String, u64)>,
    out: Vec<(HistoryPart, BlobUpload)>,
}

impl PartSink<'_> {
    fn open(&mut self) -> Result<()> {
        let idx = u32::try_from(self.out.len()).map_err(|_| CoreError::input("parts"))?;
        let enc = HistoryPartEncryptor::new(self.hk, self.tid, idx, self.n)?;
        let blob_id = new_blob_id()?;
        let rel = format!("{}/{blob_id}", self.dir_rel);
        let file = std::fs::File::create(self.store.file_path(&rel))?;
        self.current = Some((enc, file, blob_id, rel, 0));
        Ok(())
    }

    fn push(&mut self, mut data: &[u8]) -> Result<()> {
        while !data.is_empty() {
            if self.current.is_none() {
                self.open()?;
            }
            let cap = self.cap;
            let Some((enc, file, _, _, written)) = self.current.as_mut() else {
                break;
            };
            let take =
                usize::try_from((cap - *written).min(data.len() as u64)).unwrap_or(data.len());
            file.write_all(&enc.update(&data[..take])?)?;
            *written += take as u64;
            data = &data[take..];
            if *written == cap && !data.is_empty() {
                self.close()?;
            }
        }
        Ok(())
    }

    fn close(&mut self) -> Result<()> {
        if let Some((enc, mut file, blob_id, rel, _)) = self.current.take() {
            file.write_all(&enc.finalize()?)?;
            file.sync_all()?;
            let size = file.metadata()?.len();
            self.out.push((
                HistoryPart {
                    blob_id: blob_id.clone(),
                    nonce_prefix: enc.nonce_prefix(),
                },
                BlobUpload {
                    blob_id,
                    size,
                    path: rel,
                },
            ));
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Vec<(HistoryPart, BlobUpload)>> {
        if self.current.is_none() && self.out.is_empty() {
            self.open()?;
        }
        self.close()?;
        Ok(self.out)
    }
}
