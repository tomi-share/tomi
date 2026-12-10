//! Contacts at runtime (`spec/contacts-v1.md`, `spec/api-v1.md` §4.15): the engine side of the
//! exchange, the device sets and the links. The pure rules are in [`crate::contacts`] and
//! [`crate::pairing::contact`]; the persistence is `runtime::store::contacts`. This module
//! orchestrates them over the relay.
//!
//! | what | entry point | file |
//! |------|-------------|------|
//! | availability of the feature | [`Engine::contacts_available`] | here |
//! | the exchange (invite / join) | [`Engine::start_contact_invite`], [`Engine::join_contact`] → [`ContactExchange`] | `exchange` |
//! | this person's device set, a contact's | [`Engine::publish_device_set`], [`Engine::refresh_contact_devices`] | `devices` |
//! | the contacts a person has | [`Engine::list_contacts`], [`Engine::remove_contact`]... | `links` |
//! | send files to a contact, follow and withdraw the offers | [`Engine::send_offer`], [`Engine::send_item_to_contact`], [`Engine::withdraw_offer`]... | `offers` |
//! | receive the offers of the contacts: read the inbox, list the requests | [`Engine::sync_inbox`], [`Engine::list_requests`], [`Engine::request`] | `inbox` |
//! | accept or refuse a request (two-phase accept, recovery) | [`Engine::accept_offer`], [`Engine::refuse_offer`] | `accept` |
//! | where an accepted item came from | [`Engine::item_provenance`] | `provenance` |
//! | the records the person's devices share | applied by [`Engine::sync`] | `records` |
//!
//! ## The feature
//!
//! Every contact call first checks that the relay lists `contacts` in its `features`
//! ([`Engine::contacts_available`], read at the last session) and otherwise refuses with
//! `contacts_unavailable`, **without touching the relay**. On such a relay [`Engine::sync`] does
//! exactly what it did: the records of the contacts are item states, applied (or kept raw) like any
//! other. On a relay that has them, a sync is followed by a refresh of the contacts that need it
//! ([`Engine::refresh_contacts`], at most once an hour, at once for a link that needs verification).
//!
//! ## Locks
//!
//! `contacts_lock` is taken **after** `transfer_lock` and **before** `inner` (`departure`, `sync`,
//! `dispatch`, `transfer`, `contacts`, `inner`, store). It serialises the contact writes of the API
//! and the local end of an exchange. It is never taken by `sync`, whose application of a record is one
//! database transaction. It is held across **single, short relay requests** only (the reads and puts
//! of a device set, the removal of a link half, one device-set fetch per contact), never across a long
//! poll, a wait for the other person, or the registration of a new link: the long polls of an exchange
//! hold no engine lock at all, and the end of an exchange does its relay calls (withdrawals, the half)
//! before it takes the lock for the local write. Nothing holds `sync_lock` across any of it.

use std::sync::Arc;

use crate::error::{ContactError, CoreError, Result};
use crate::runtime::engine::{blocked_err, Active, Blocked, Engine, FEATURES_KEY};

mod accept;
mod devices;
mod exchange;
mod inbox;
mod links;
mod offers;
mod provenance;
mod records;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(crate) use accept::AcceptStep;
pub use exchange::{ContactConfirm, ContactExchange, ExchangePhase};
pub use inbox::{InboxReport, RequestContact, RequestPreview, RequestStatus, RequestView};
pub(crate) use links::republish_links;
pub use links::{ContactDeviceView, ContactState, ContactView};
pub use offers::{OfferDraft, OutgoingOfferView};

/// Capability of the relay: the routes of `api-v1.md` §4.15.
pub(crate) const FEATURE_CONTACTS: &str = "contacts";
/// Capability of the relay: an offer may carry no blob, a message alone (`api-v1.md` §4.15.3).
pub(crate) const FEATURE_CONTACT_MESSAGES: &str = "contact_messages";

/// Whether this build can **receive** offers, which is what the contact-capable bit of the device
/// set announces (`contacts-v1.md` §3.2, `api-v1.md` §4.15.6). It does (`inbox`, `accept`), so the bit
/// is set for this device when it publishes its set and senders may seal offers to it. The bits of the
/// sibling devices are carried forward as they were published. An engine can be told otherwise in a
/// test (`Engine::set_offers_capable`).
pub(crate) const CAN_RECEIVE_OFFERS: bool = true;

/// A space id as the API writes it, read as 16 bytes.
pub(crate) fn peer_bytes(peer: &str) -> Result<[u8; 16]> {
    crate::crypto::parse_uuid(peer, "contact space id")
}

pub(crate) fn peer_string(peer: &[u8; 16]) -> String {
    crate::crypto::format_uuid(peer)
}

impl Engine {
    /// Whether the contact-capable bit is set for this device when it publishes.
    pub(crate) fn can_receive_offers(&self) -> bool {
        self.offers_capable
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Test override of [`CAN_RECEIVE_OFFERS`] for this engine.
    #[cfg(test)]
    pub(crate) fn set_offers_capable(&self, capable: bool) {
        self.offers_capable
            .store(capable, std::sync::atomic::Ordering::SeqCst);
    }

    /// Whether the relay offers contacts: its `features` listed `contacts` at the last session.
    /// `false` until a session has told (a device that never reached its relay, a relay without
    /// the feature). Reads the database only.
    pub fn contacts_available(&self) -> bool {
        self.relay_feature(FEATURE_CONTACTS)
    }

    /// Whether the relay listed `feature` at the last session (reads the database only).
    pub(crate) fn relay_feature(&self, feature: &str) -> bool {
        self.store
            .read(|db| db.meta_get(FEATURES_KEY))
            .ok()
            .flatten()
            .and_then(|b| serde_json::from_slice::<Vec<String>>(&b).ok())
            .is_some_and(|f| f.iter().any(|s| s == feature))
    }

    /// The device can use the contacts without the relay: provisioned, and the relay offers them
    /// (`contacts_unavailable` otherwise).
    pub(crate) fn require_contacts_local(&self) -> Result<Arc<Active>> {
        let active = self.active()?;
        if !self.contacts_available() {
            return Err(CoreError::Contact(ContactError::ContactsUnavailable));
        }
        Ok(active)
    }

    /// [`require_contacts_local`](Self::require_contacts_local) for a call that uses the relay: the
    /// device is not blocked, and, when no session ever told which features the relay has, one is
    /// opened to learn them.
    pub(crate) fn require_contacts(&self) -> Result<Arc<Active>> {
        let active = self.active()?;
        if self.departure_pending() {
            return Err(CoreError::input("a departure is pending"));
        }
        match self.blocked() {
            None | Some(Blocked::NotFound) => {}
            Some(b) => return Err(blocked_err(&format!("{b:?}"))),
        }
        let known = self
            .store
            .read(|db| db.meta_get(FEATURES_KEY))
            .ok()
            .flatten()
            .is_some();
        if !known {
            self.ensure_session()?;
        }
        if !self.contacts_available() {
            return Err(CoreError::Contact(ContactError::ContactsUnavailable));
        }
        Ok(active)
    }
}
