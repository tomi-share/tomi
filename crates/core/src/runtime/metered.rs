//! Holding back the bulk of the history transfers on a metered network.
//!
//! The app says whether the network it is on is metered ([`Engine::set_network_metered`], in
//! memory: the core cannot know it) and the person chooses, once for this device, whether
//! transfers wait for another one ([`Engine::set_defer_transfers_on_metered`], off by default).
//! While both are true the bulk phases of the history transfers do not move: an export in
//! `building` (it may fetch files never opened here) or `uploading`, an import in `downloading`
//! or `files`. The task is not failed and resumes where it stopped, like one that is offline.
//! Everything else (items, states, keys, contacts, the outbox, files the user opens) is not
//! concerned.
//!
//! [`Engine::allow_transfer_on_metered`] lets one transfer through ("Continue on mobile data");
//! that answer is kept until the transfer ends. Note: because `import_files` fetches all remote
//! files of imported items together, allowing one import while another is also in `files` can
//! download the other import's remaining files too.

use std::sync::atomic::Ordering;

use crate::error::Result;
use crate::runtime::engine::{is_final_state, Engine};
use crate::runtime::store::Db;
use crate::runtime::transport::RelayError;

/// `meta` key: present when transfers wait while the network is metered.
const DEFER_KEY: &str = "defer_transfers_on_metered";

/// `meta` key: present when the user let this transfer run on a metered network.
fn allow_key(transfer_id: &str) -> String {
    format!("metered_allowed:{transfer_id}")
}

/// Whether a metered network would hold this transfer back: the setting is on and the user did
/// not let this one through.
pub(crate) fn held_on_metered(db: &Db<'_>, transfer_id: &str) -> Result<bool> {
    Ok(db.meta_get(DEFER_KEY)?.is_some() && db.meta_get(&allow_key(transfer_id))?.is_none())
}

/// Whether `state` moves the bulk of a transfer of this `role`.
pub(crate) fn is_bulk_phase(role: &str, state: &str) -> bool {
    match role {
        "export" => matches!(state, "building" | "uploading"),
        _ => matches!(state, "downloading" | "files"),
    }
}

/// Forgets the permission given to a transfer that ended.
pub(crate) fn forget_allowance(db: &Db<'_>, transfer_id: &str) -> Result<()> {
    db.meta_delete(&allow_key(transfer_id))
}

/// What a transfer loop returns when it stops for a metered network: to the task runner it is a
/// network that cannot be used now, so the task is kept and tried again later.
pub(crate) fn paused_error() -> RelayError {
    RelayError::Network("paused on a metered network".into())
}

impl Engine {
    /// Tells the core whether the current network is metered (mobile data, a hotspot). Not
    /// stored: `false` at every start. Does no network call; after going back to `false`, call
    /// [`sync`](Self::sync) so that waiting transfers resume now.
    pub fn set_network_metered(&self, metered: bool) {
        if self.network_metered.swap(metered, Ordering::SeqCst) != metered {
            self.notify();
        }
    }

    /// The last value given to [`set_network_metered`](Self::set_network_metered).
    pub fn is_network_metered(&self) -> bool {
        self.network_metered.load(Ordering::SeqCst)
    }

    /// The setting of this device: whether history transfers wait while the network is metered.
    /// Off until an app turns it on.
    pub fn defer_transfers_on_metered(&self) -> Result<bool> {
        self.store.read(|db| Ok(db.meta_get(DEFER_KEY)?.is_some()))
    }

    /// Changes [`defer_transfers_on_metered`](Self::defer_transfers_on_metered).
    pub fn set_defer_transfers_on_metered(&self, defer: bool) -> Result<()> {
        self.store.tx(|db| {
            if defer {
                db.meta_set(DEFER_KEY, b"1")
            } else {
                db.meta_delete(DEFER_KEY)
            }
        })?;
        self.notify();
        Ok(())
    }

    /// Lets this transfer run on a metered network, until it ends (kept through a restart), and
    /// advances it now (or at the next sync if another transfer step is already running):
    /// **blocks** on the network. Without effect on an unknown or finished transfer.
    pub fn allow_transfer_on_metered(&self, transfer_id: &str) -> Result<()> {
        let active = self.active()?;
        self.live_tx(&active, |db| {
            if db
                .transfer(transfer_id)?
                .is_some_and(|t| !is_final_state(&t.state))
            {
                db.meta_set(&allow_key(transfer_id), b"1")?;
            }
            Ok(())
        })?;
        self.notify();
        self.step_transfers()
    }

    /// Whether this transfer must not move bulk data now. A store that cannot be read counts as
    /// "wait": the doubt must not cost the user's data plan.
    pub(crate) fn transfer_deferred(&self, transfer_id: &str) -> bool {
        self.is_network_metered()
            && self
                .store
                .read(|db| held_on_metered(db, transfer_id))
                .unwrap_or(true)
    }
}
