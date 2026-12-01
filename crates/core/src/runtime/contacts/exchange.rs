//! The contact exchange over the relay (`spec/contacts-v1.md` §4): the orchestration that drives the
//! pure machines of [`crate::pairing::contact`] across `/v1/contacts/channels`, and creates the link
//! when both people confirmed.
//!
//! | role | entry point | handle |
//! |------|-------------|--------|
//! | inviter (shows the code) | [`Engine::start_contact_invite`] | [`ContactExchange`] |
//! | joiner (types or scans it) | [`Engine::join_contact`] | [`ContactExchange`] |
//!
//! Both are devices that **already belong to a space** on the same relay, with a live session. The
//! joiner keeps its own space: the exchange ends with two pins, never with a key. One exchange runs on a
//! device at a time ([`ContactError::ExchangeBusy`]).
//!
//! ```text
//! start_contact_invite / join_contact    the device set is published, the channel opened or claimed
//! wait_for_peer()                        the codes to compare: SAS, safety code, the name presented
//! confirm(ContactConfirm)                the user compared; remote re-verification: the full code too
//! wait_done()                            both confirmed: the half is registered, the link is stored
//! cancel()                               at any time: the channel is closed, the secrets wiped
//! ```
//!
//! A session is driven like a pairing one (`runtime::pairing`): blocking waits made of one
//! [`poll`](ContactExchange::poll) each, an engine that never spawns a thread, a lock that serialises
//! the calls driving the session and is not needed by `cancel`, `phase` or `prompt`.
//!
//! **What stays secret on the screen.** In [`VerificationMode::Remote`] the session exposes the code
//! (it is read aloud) but **no link and no QR code** ([`ContactExchange::link`],
//! [`ContactExchange::qr`] are `None`): nothing in the API lets the code leave the screen
//! (`contacts-v1.md` §4.6).
//!
//! **The relay never sees more than frames.** The link is registered only after both confirm frames
//! were sent and received, and a link half is written by **this** device only (§5).

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::Instant;

use zeroize::Zeroizing;

use crate::contacts::{LinkState, LinkTrust};
use crate::crypto::format_uuid;
use crate::error::{ContactError, CoreError, Result};
use crate::pairing::contact::{
    ContactEvent, ContactInviter, ContactInviterParams, ContactJoiner, ContactJoinerParams,
    ContactOutcome, ContactPhase, ContactPresentation, ContactPrompt, ContactStep, ExistingLink,
    VerificationMode,
};
use crate::pairing::{LinkPurpose, PairingCode};
use crate::runtime::contact_transport::{ContactFailure, ContactLinkRequest, ContactLinkState};
use crate::runtime::engine::Engine;
use crate::runtime::pairing::{
    guard, idle_pause, is_transient, Cursor, Link, Role, LONG_POLL_SECS,
};
use crate::runtime::store::ContactLinkRow;
use crate::runtime::transport::{ChannelState, RelayError};

use super::links::{
    check_petname, save_link, set_unverified, view_of, withdraw_local_offers, ContactView,
};
use super::peer_string;

/// `meta` key: the name this person presents themselves as in an exchange.
const PRESENTED_NAME_KEY: &str = "contact_presented_name";
/// Longest wait, in seconds, before the single retry of a claim refused with 429.
const CLAIM_RETRY_MAX_SECS: u64 = 5;

/// Where an exchange is, for the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExchangePhase {
    /// The code is shown, or the channel is claimed; the other person has not said hello yet.
    AwaitPeer,
    /// The codes can be compared ([`ContactExchange::prompt`]): [`confirm`](ContactExchange::confirm)
    /// or [`cancel`](ContactExchange::cancel).
    Verify,
    /// This side confirmed; waiting for the other person's confirmation.
    AwaitConfirmation,
    /// Both confirmed: the link is being registered and stored.
    Completing,
    /// The contact is linked ([`ContactExchange::wait_done`]).
    Done,
    /// Cancelled, here or by the other person, or the channel expired.
    Cancelled,
    /// Failed (wrong code, a refusal of the relay...). Read the error of the call that failed.
    Failed,
}

/// What the user decides at the end of the comparison (`contacts-v1.md` §4.6).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContactConfirm {
    /// What this person calls the contact; the name it presented, if `None`.
    pub petname: Option<String>,
    /// The user compared the **full** safety code with the other person. Required
    /// (`full_code_required`) for a remote re-verification, ignored otherwise.
    pub full_code_compared: bool,
}

/// The one exchange of the device: held from the start of a call until the exchange ends.
struct Slot {
    engine: Arc<Engine>,
    held: std::sync::atomic::AtomicBool,
}

impl Slot {
    fn take(engine: &Arc<Engine>) -> Result<Slot> {
        if engine
            .contact_exchange
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(CoreError::Contact(ContactError::ExchangeBusy));
        }
        Ok(Slot {
            engine: engine.clone(),
            held: std::sync::atomic::AtomicBool::new(true),
        })
    }

    /// Gives the device back to the next exchange (once).
    fn release(&self) {
        if self.held.swap(false, Ordering::SeqCst) {
            self.engine.contact_exchange.store(false, Ordering::SeqCst);
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.release();
    }
}

enum Machine {
    Inviter(Box<ContactInviter>),
    Joiner(Box<ContactJoiner>),
}

impl Machine {
    fn phase(&self) -> ContactPhase {
        match self {
            Machine::Inviter(m) => m.phase(),
            Machine::Joiner(m) => m.phase(),
        }
    }

    fn prompt(&self) -> Option<&ContactPrompt> {
        match self {
            Machine::Inviter(m) => m.prompt(),
            Machine::Joiner(m) => m.prompt(),
        }
    }

    fn receive(&mut self, frame: &[u8]) -> Result<ContactStep> {
        match self {
            Machine::Inviter(m) => m.receive(frame),
            Machine::Joiner(m) => m.receive(frame),
        }
    }

    fn confirm(&mut self, full_code_compared: bool) -> Result<ContactStep> {
        match self {
            Machine::Inviter(m) => m.confirm(full_code_compared),
            Machine::Joiner(m) => m.confirm(full_code_compared),
        }
    }

    fn finish(&mut self) -> Result<ContactOutcome> {
        match self {
            Machine::Inviter(m) => m.finish(),
            Machine::Joiner(m) => m.finish(),
        }
    }

    fn cancel(&mut self) {
        match self {
            Machine::Inviter(m) => m.cancel(),
            Machine::Joiner(m) => m.cancel(),
        }
    }
}

struct Shared {
    machine: Machine,
    /// The user of this device confirmed.
    confirmed: bool,
    petname: Option<String>,
    done: Option<ContactView>,
    failure: Option<CoreError>,
}

struct Driver {
    cur: Cursor,
    /// The result of the machine, taken once both confirmed and kept until the link is stored: a
    /// transient failure of the registration is retried by the next call.
    outcome: Option<ContactOutcome>,
}

/// One contact exchange, from the code to the link. See the module documentation.
///
/// Call [`cancel`](ContactExchange::cancel) when the screen closes: dropping the handle closes no
/// channel (no network call is made on a drop) but gives the device back to the next exchange.
pub struct ContactExchange {
    wire: Link,
    engine: Arc<Engine>,
    mode: VerificationMode,
    inviter: bool,
    /// Authority of the relay of this device, for the link the screen shows.
    authority: String,
    expires_at_ms: i64,
    slot: Slot,
    shared: Mutex<Shared>,
    driver: Mutex<Driver>,
}

impl std::fmt::Debug for ContactExchange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContactExchange")
            .field("channel_id", &self.wire.channel_id)
            .field("phase", &self.phase())
            .finish_non_exhaustive()
    }
}

// ---------------------------------------------------------------------------------------------
// Starting
// ---------------------------------------------------------------------------------------------

impl Engine {
    /// The name this person presents themselves as in an exchange (`contacts-v1.md` §4.4, tag
    /// `0x03`): the one set with [`set_presented_name`](Self::set_presented_name). There is no
    /// default: without one an exchange does not start (`presented_name_required`).
    pub fn presented_name(&self) -> Result<String> {
        self.require_contacts_local()?;
        // Never the name of a device (`contacts-v1.md` §3.2): it would tell a contact what the
        // person calls their phone. A stored value is checked again as it is read.
        match self
            .store
            .read(|db| db.meta_get_string(PRESENTED_NAME_KEY))?
        {
            Some(n) if crate::pairing::contact::is_valid_presented_name(&n) => Ok(n),
            _ => Err(CoreError::Contact(ContactError::PresentedNameRequired)),
        }
    }

    /// Sets the name this person presents in an exchange (1 to 64 characters, no control character).
    pub fn set_presented_name(&self, name: &str) -> Result<()> {
        self.require_contacts_local()?;
        let name = name.trim();
        if !crate::pairing::contact::is_valid_presented_name(name) {
            return Err(CoreError::input(
                "invalid name (1 to 64 characters, no control character)",
            ));
        }
        self.store
            .tx(|db| db.meta_set(PRESENTED_NAME_KEY, name.as_bytes()))
    }

    /// Starts an exchange as the inviter: this device shows a code (and, in person, a link or QR code)
    /// that the other person types or scans on their own device, which already belongs to a space on
    /// this relay. `mode` is what this person declares about how the comparison is made
    /// ([`VerificationMode::Remote`]: a live call, no link and no QR).
    ///
    /// Synchronises, publishes this person's device set (the statement the exchange presents), opens a
    /// channel and deposits the engagement of the PAKE. Errors: `contacts_unavailable`, `exchange_busy`;
    /// not provisioned, blocked or offline; `Relay { 409, "channel_limit" }` when two exchanges are
    /// already open. Nothing is stored: a failure leaves the device as it was.
    pub fn start_contact_invite(
        self: &Arc<Self>,
        mode: VerificationMode,
    ) -> Result<Arc<ContactExchange>> {
        let active = self.require_contacts()?;
        let presented_name = self.presented_name()?;
        let slot = Slot::take(self)?;
        let presentation = self.contact_presentation(mode, presented_name)?;
        let authority = self.relay_authority()?;
        let channel = self
            .authed(|| self.transport.contact_create_channel())
            .map_err(CoreError::from)?;
        let wire = Link::new_contact(
            self.clone(),
            channel.channel_id.clone(),
            Role::Inviter,
            Link::limit_from(self),
        );
        let machine = match ContactInviter::start(
            ContactInviterParams {
                relay_authority: authority.clone(),
                channel_id: channel.channel_id,
                presentation,
            },
            &active.keys,
        ) {
            Ok(m) => m,
            Err(e) => {
                wire.close();
                return Err(e);
            }
        };
        let mut cur = Cursor::default();
        // The code is not shown before the engagement is deposited (`pairing-v1.md` §4.2).
        cur.outbox.push_back(machine.commit_frame().to_vec());
        if let Err(e) = wire.flush(&mut cur) {
            wire.close();
            return Err(e);
        }
        Ok(Arc::new(ContactExchange::new(
            self.clone(),
            wire,
            Machine::Inviter(Box::new(machine)),
            mode,
            true,
            authority,
            channel.expires_at_ms,
            slot,
            cur,
        )))
    }

    /// Starts an exchange as the joiner: reads the code or link the other person shows (a typed code,
    /// `https://<relay>/l/contact#<code>` or `tomi-share://contact#<code>`) and claims the channel.
    /// The device keeps its own space and its own relay: a link that names another relay, or is not a
    /// contact link, is refused locally (`invalid_input`) before anything is consumed. `PairingExpired`
    /// for a code that ran out, `PairingTaken` for one another device already used.
    pub fn join_contact(
        self: &Arc<Self>,
        code_or_link: &str,
        mode: VerificationMode,
    ) -> Result<Arc<ContactExchange>> {
        let active = self.require_contacts()?;
        let authority = self.relay_authority()?;
        // Read locally first: a typo costs nothing and consumes nothing.
        let code = PairingCode::read_for(LinkPurpose::Contact, code_or_link, &authority)?;
        let presented_name = self.presented_name()?;
        let slot = Slot::take(self)?;
        let presentation = self.contact_presentation(mode, presented_name)?;
        let channel_id = code.channel_id().to_owned();
        let machine = ContactJoiner::new(
            ContactJoinerParams {
                relay_authority: authority.clone(),
                code,
                presentation,
            },
            &active.keys,
        )?;
        // The claim comes last: a refusal after it would waste the code. One retry on 429.
        let claimed = match self.transport.contact_claim_channel(&channel_id) {
            Err(RelayError::Api(p)) if p.status == 429 => {
                let wait = p
                    .retry_after_secs
                    .unwrap_or(1)
                    .clamp(1, CLAIM_RETRY_MAX_SECS);
                std::thread::sleep(std::time::Duration::from_secs(wait));
                self.transport.contact_claim_channel(&channel_id)
            }
            other => other,
        };
        let claim = match claimed {
            Ok(c) => c,
            Err(RelayError::Api(p)) => {
                return Err(match (p.status, p.code.as_str()) {
                    (404, _) | (409, "channel_closed") => CoreError::PairingExpired,
                    (409, "channel_claimed") => CoreError::PairingTaken,
                    _ => CoreError::Relay {
                        status: p.status,
                        code: p.code.clone(),
                    },
                })
            }
            Err(e) => return Err(e.into()),
        };
        let wire = Link::new_contact(
            self.clone(),
            channel_id,
            Role::Joiner(Zeroizing::new(claim.pairing_token)),
            Link::limit_from(self),
        );
        Ok(Arc::new(ContactExchange::new(
            self.clone(),
            wire,
            Machine::Joiner(Box::new(machine)),
            mode,
            false,
            authority,
            claim.expires_at_ms,
            slot,
            Cursor::default(),
        )))
    }

    /// What this person presents (`contacts-v1.md` §4.4): a device set published **now** and signed by
    /// this device (the anchor), built from the stored space and the own `TrustStore`, the name, the
    /// declared mode, and the links this device already has (a suspended one, or one pinned to
    /// another anchor, makes the exchange a re-verification).
    fn contact_presentation(
        &self,
        mode: VerificationMode,
        presented_name: String,
    ) -> Result<ContactPresentation> {
        let active = self.active()?;
        // Current members, and the session the statement is published with.
        if self.sync()?.offline {
            return Err(CoreError::Network {
                reason: "offline".into(),
            });
        }
        let device_set = {
            let _g = self.serial(&self.contacts_lock);
            self.publish_own_set(&active)?
        };
        let existing_links = self.store.read(|db| {
            let mut out = Vec::new();
            for row in db.contact_links(&active.lsk)? {
                if row.status == LinkState::Removed {
                    continue;
                }
                let suspended = row.status == LinkState::Suspended
                    || db
                        .link_trust(&row.peer_space)?
                        .is_none_or(|t| t.is_suspended());
                out.push(ExistingLink {
                    peer_space_id: row.peer_space,
                    peer_anchor: row.peer_anchor,
                    suspended,
                });
            }
            Ok(out)
        })?;
        Ok(ContactPresentation {
            device_set,
            presented_name,
            mode,
            reverify: false,
            existing_links,
        })
    }
}

// ---------------------------------------------------------------------------------------------
// The session
// ---------------------------------------------------------------------------------------------

impl ContactExchange {
    #[allow(clippy::too_many_arguments)]
    fn new(
        engine: Arc<Engine>,
        wire: Link,
        machine: Machine,
        mode: VerificationMode,
        inviter: bool,
        authority: String,
        expires_at_ms: i64,
        slot: Slot,
        cur: Cursor,
    ) -> Self {
        Self {
            wire,
            engine,
            mode,
            inviter,
            authority,
            expires_at_ms,
            slot,
            shared: Mutex::new(Shared {
                machine,
                confirmed: false,
                petname: None,
                done: None,
                failure: None,
            }),
            driver: Mutex::new(Driver { cur, outcome: None }),
        }
    }

    /// The code to show, `4821-crayon-renard`; `None` for the joiner, and once the session is over.
    /// Secret: shown, never logged. In [`VerificationMode::Remote`] it is read aloud; there is no
    /// link and no QR code.
    pub fn code(&self) -> Option<String> {
        match &guard(&self.shared).machine {
            Machine::Inviter(m) => m.code().map(PairingCode::to_code_string),
            Machine::Joiner(_) => None,
        }
    }

    /// The link of the QR code, `https://<relay>/l/contact#<code>`. **`None` in remote mode** (no
    /// copy, no share, no QR: `contacts-v1.md` §4.6), for the joiner, and once the session is over.
    pub fn link(&self) -> Option<String> {
        if self.mode == VerificationMode::Remote || !self.inviter {
            return None;
        }
        match &guard(&self.shared).machine {
            Machine::Inviter(m) => m
                .code()
                .map(|c| c.link_for(LinkPurpose::Contact, &self.authority)),
            Machine::Joiner(_) => None,
        }
    }

    /// What the app draws as a QR code: exactly [`link`](Self::link) (`None` in remote mode).
    pub fn qr(&self) -> Option<String> {
        self.link()
    }

    /// The mode this side declared.
    pub fn mode(&self) -> VerificationMode {
        self.mode
    }

    /// Identifier of the channel (not secret).
    pub fn channel_id(&self) -> &str {
        &self.wire.channel_id
    }

    /// When the relay drops the channel, on the relay clock.
    pub fn expires_at_ms(&self) -> i64 {
        self.expires_at_ms
    }

    /// Where the exchange is.
    pub fn phase(&self) -> ExchangePhase {
        let sh = guard(&self.shared);
        if sh.done.is_some() {
            return ExchangePhase::Done;
        }
        if let Some(e) = &sh.failure {
            return if *e == CoreError::PairingCancelled {
                ExchangePhase::Cancelled
            } else {
                ExchangePhase::Failed
            };
        }
        match sh.machine.phase() {
            ContactPhase::AwaitShare
            | ContactPhase::AwaitJoinerHello
            | ContactPhase::AwaitCommit
            | ContactPhase::AwaitReveal => ExchangePhase::AwaitPeer,
            ContactPhase::AwaitConfirmations if !sh.confirmed => ExchangePhase::Verify,
            ContactPhase::AwaitConfirmations => ExchangePhase::AwaitConfirmation,
            ContactPhase::Done => ExchangePhase::Completing,
            ContactPhase::Cancelled => ExchangePhase::Cancelled,
            ContactPhase::Failed => ExchangePhase::Failed,
        }
    }

    /// What to compare, from the moment the other person's hello was verified: the six digits, the
    /// safety code, the name they present ([`ContactPrompt::display_name`]), the level, whether this is
    /// a re-verification and whether the full code must be compared.
    pub fn prompt(&self) -> Option<ContactPrompt> {
        guard(&self.shared).machine.prompt().cloned()
    }

    /// Blocks until the codes can be compared. Long polls of 25 s; returns at once if that is
    /// already the case. Errors end the exchange, except a transient one (no network):
    /// `PairingExpired` when the code ran out, `PairingCancelled` when the other device closed the
    /// channel (a wrong code looks like that from here), `PairingFailed`, `PairingUnsupported`,
    /// `self_link`, `device_set_too_large`, `contact_blocked`.
    pub fn wait_for_peer(&self) -> Result<ContactPrompt> {
        loop {
            if let Some(p) = self.prompt() {
                return Ok(p);
            }
            self.ensure_running()?;
            self.wait_step()?;
        }
    }

    /// The user compared the codes and confirmed (§4.6). Valid once the other person said hello.
    /// Nothing is sent but this side's confirm frame; the link exists only when both confirmed
    /// ([`wait_done`](Self::wait_done)). A remote re-verification fails with `full_code_required`,
    /// and the session stays usable, unless [`ContactConfirm::full_code_compared`] is set.
    pub fn confirm(&self, confirm: ContactConfirm) -> Result<()> {
        let petname = confirm.petname.as_deref().map(check_petname).transpose()?;
        let mut d = self.begin()?;
        {
            let mut sh = guard(&self.shared);
            if sh.confirmed {
                return Ok(());
            }
            let step = sh.machine.confirm(confirm.full_code_compared)?;
            sh.confirmed = true;
            sh.petname = petname;
            if let Some(frame) = step.send {
                d.cur.outbox.push_back(frame);
            }
        }
        self.wire.flush(&mut d.cur).map_err(|e| self.settle(e))
    }

    /// Blocks until the link is stored: both people confirmed, this device's half is registered at the
    /// relay, the accepted device set is stored and the record is queued for the person's other
    /// devices. Call after [`confirm`](Self::confirm).
    pub fn wait_done(&self) -> Result<ContactView> {
        loop {
            if let Some(v) = guard(&self.shared).done.clone() {
                return Ok(v);
            }
            self.ensure_running()?;
            if !guard(&self.shared).confirmed {
                return Err(CoreError::input("confirm the verification code first"));
            }
            self.wait_step()?;
        }
    }

    /// One long poll of a blocking wait. A relay that answers at once with nothing new is not asked
    /// again at once.
    fn wait_step(&self) -> Result<()> {
        let started = Instant::now();
        let (_, progressed) = self.step(LONG_POLL_SECS)?;
        if !progressed {
            idle_pause(started, &self.wire.cancelled);
        }
        Ok(())
    }

    /// One step: deposits what waits, reads the channel (waiting up to `wait_secs`, 0 to 25, for a
    /// frame), feeds the machine and, once both confirmed, stores the link. At most one round trip to
    /// the relay for the channel, plus the registration. A transient error (no network, `429`, `5xx`)
    /// leaves the session as it was: call again. Any other error ends it.
    pub fn poll(&self, wait_secs: u32) -> Result<ExchangePhase> {
        self.step(wait_secs).map(|(phase, _)| phase)
    }

    fn step(&self, wait_secs: u32) -> Result<(ExchangePhase, bool)> {
        let mut d = self.begin()?;
        match self.advance(&mut d, wait_secs) {
            Ok(progressed) => Ok((self.phase(), progressed)),
            Err(e) => Err(self.settle(e)),
        }
    }

    /// The user refused (the codes differ, "Cancel", back) or left the screen: closes the channel at
    /// the relay, wipes the secrets of the session and gives the device back. Nothing is stored unless
    /// the link already is.
    pub fn cancel(&self) {
        self.wire.cancelled.store(true, Ordering::SeqCst);
        // The device is given back only if no call is driving the session: one that is (the end of
        // an exchange registering its half, say) releases it itself when it ends, so that a new
        // exchange never runs beside it.
        let idle = match self.driver.try_lock() {
            Ok(g) => Some(g),
            Err(TryLockError::Poisoned(p)) => Some(p.into_inner()),
            Err(TryLockError::WouldBlock) => None,
        };
        {
            let mut sh = guard(&self.shared);
            if sh.done.is_some() || sh.failure.is_some() {
                return;
            }
            sh.failure = Some(CoreError::PairingCancelled);
            sh.machine.cancel();
        }
        self.wire.close();
        if idle.is_some() {
            self.slot.release();
        }
    }

    // -----------------------------------------------------------------------

    fn ensure_running(&self) -> Result<()> {
        let sh = guard(&self.shared);
        match (&sh.failure, &sh.done) {
            (Some(e), _) => Err(e.clone()),
            (None, Some(_)) => Err(CoreError::input("the exchange is already over")),
            (None, None) => Ok(()),
        }
    }

    /// Takes the right to drive the session: only one call at a time reads the channel.
    fn begin(&self) -> Result<MutexGuard<'_, Driver>> {
        if let Some(e) = &guard(&self.shared).failure {
            return Err(e.clone());
        }
        match self.driver.try_lock() {
            Ok(g) => Ok(g),
            Err(TryLockError::Poisoned(p)) => Ok(p.into_inner()),
            Err(TryLockError::WouldBlock) => {
                Err(CoreError::input("another call is running on this exchange"))
            }
        }
    }

    /// Ends the session on an error that is not transient (closing the channel, wiping the secrets,
    /// giving the device back), and returns it. A transient error leaves everything as it is.
    fn settle(&self, e: CoreError) -> CoreError {
        if is_transient(&e) {
            return e;
        }
        {
            let mut sh = guard(&self.shared);
            if sh.failure.is_none() && sh.done.is_none() {
                sh.failure = Some(e.clone());
            }
            sh.machine.cancel();
        }
        // A channel that expired or was closed is already gone at the relay.
        if !matches!(e, CoreError::PairingExpired | CoreError::PairingCancelled) {
            self.wire.close();
        }
        self.slot.release();
        e
    }

    /// Returns whether something happened (a frame was read, the link was stored).
    fn advance(&self, d: &mut Driver, wait_secs: u32) -> Result<bool> {
        if guard(&self.shared).done.is_some() {
            return Ok(false);
        }
        // Both confirmed: what is left is storing the link, whatever else fails in this call (the
        // result of the machine is taken once).
        self.take_outcome(d)?;
        if d.outcome.is_some() {
            self.complete(d)?;
            return Ok(true);
        }
        let pumped = self.wire.pump(&mut d.cur, wait_secs)?;
        let progressed = !pumped.frames.is_empty();
        for frame in &pumped.frames {
            if self.wire.is_cancelled() {
                return Err(CoreError::PairingCancelled);
            }
            let step = guard(&self.shared).machine.receive(frame)?;
            if let Some(send) = step.send {
                d.cur.outbox.push_back(send);
            }
            if step.event == ContactEvent::PeerHello {
                self.refuse_if_blocked()?;
            }
        }
        let done = guard(&self.shared).machine.phase() == ContactPhase::Done;
        match pumped.state {
            // The other side left (or the relay says so) before the exchange was complete.
            ChannelState::Closed if !done => return Err(CoreError::PairingCancelled),
            // Nobody completes a contact channel.
            ChannelState::Completed if !done => return Err(CoreError::PairingFailed),
            _ => {}
        }
        // The frames this side produced (the confirm frame included) leave before anything else.
        self.wire.flush(&mut d.cur)?;
        self.take_outcome(d)?;
        if d.outcome.is_some() {
            self.complete(d)?;
        }
        Ok(progressed)
    }

    /// Takes the result of the machine, once both confirm frames were sent and received.
    fn take_outcome(&self, d: &mut Driver) -> Result<()> {
        if d.outcome.is_none() {
            let mut sh = guard(&self.shared);
            if sh.machine.phase() == ContactPhase::Done {
                d.outcome = Some(sh.machine.finish()?);
            }
        }
        Ok(())
    }

    /// The other person is one this device blocked (their anchor, or their space): the exchange ends
    /// before anything is compared (`contacts-v1.md` §4.6 and the decision "block = remove + flag").
    fn refuse_if_blocked(&self) -> Result<()> {
        let Some(p) = self.prompt() else {
            return Ok(());
        };
        let a = self.engine.active()?;
        let blocked = self.engine.store.read(|db| {
            Ok(db.contact_anchor_blocked(&p.peer_anchor)?
                || db
                    .contact_link(&a.lsk, &p.peer_space_id)?
                    .is_some_and(|r| r.blocked))
        })?;
        if blocked {
            return Err(CoreError::Contact(ContactError::ContactBlocked));
        }
        Ok(())
    }

    /// Both people confirmed: registers this side's half, stores the link, queues the record.
    fn complete(&self, d: &mut Driver) -> Result<()> {
        let Some(outcome) = d.outcome.as_ref() else {
            return Ok(());
        };
        let petname = guard(&self.shared).petname.clone();
        let view = self.engine.finish_contact_exchange(outcome, petname)?;
        d.outcome = None;
        guard(&self.shared).done = Some(view);
        self.slot.release();
        Ok(())
    }
}

impl Drop for ContactExchange {
    /// An abandoned exchange gives the device back (the slot does it); the channel is left to the
    /// relay's deadline, like an abandoned pairing.
    fn drop(&mut self) {
        self.slot.release();
    }
}
// ---------------------------------------------------------------------------------------------
// The end of an exchange
// ---------------------------------------------------------------------------------------------

/// A link generation as the record holds it (`u32`): an out-of-range value, from the relay or from
/// the arithmetic, is an error and is never sent.
fn check_generation(generation: u64) -> Result<u32> {
    u32::try_from(generation).map_err(|_| CoreError::input("link generation out of range"))
}

impl Engine {
    /// Creates or re-pins the link after both people confirmed (`contacts-v1.md` §4.7, §4.6): this
    /// device's half is registered at the relay with a generation above every one it knows (the
    /// local row's and the relay's), then the link, its accepted device set (every entry confirmed
    /// by the exchange) and the signed record for the person's other devices are written in one
    /// transaction. A re-pin (another anchor) withdraws the offers still waiting first (§4.6). The
    /// ledger is kept. The relay calls (the withdrawals, the reads of the halves, the registration)
    /// are made **without** `contacts_lock`; only the local write holds it.
    ///
    /// A `409 link_conflict` is read once more against the relay's halves: a half of a higher
    /// generation raises ours above it; one the relay refuses for another reason (the same anchor
    /// under another space, too many links) is the end of the exchange, with nothing stored.
    pub(crate) fn finish_contact_exchange(
        &self,
        o: &ContactOutcome,
        petname: Option<String>,
    ) -> Result<ContactView> {
        let a = self.active()?;
        let peer = o.peer_space_id;
        let peer_id = peer_string(&peer);
        let own_anchor = a.keys.ed_public();
        let petname = match petname {
            Some(p) => p,
            None => check_petname(&o.display_name())?,
        };
        let prior = self.store.read(|db| db.contact_link(&a.lsk, &peer))?;
        if prior.as_ref().is_some_and(|p| p.blocked)
            || self
                .store
                .read(|db| db.contact_anchor_blocked(&o.peer_anchor))?
        {
            return Err(CoreError::Contact(ContactError::ContactBlocked));
        }
        let repin = prior
            .as_ref()
            .is_some_and(|p| p.status != LinkState::Removed && p.peer_anchor != o.peer_anchor);
        if repin {
            // The offers of the old link leave before it is replaced (best effort: the relay
            // refuses a withdrawal after a claim, and the recipient decides then).
            let waiting = self
                .store
                .read(|db| db.outgoing_offers(&a.lsk, Some(&peer)))?;
            for offer in waiting {
                if matches!(
                    offer.state,
                    crate::contacts::OfferState::Uploading | crate::contacts::OfferState::Pending
                ) {
                    let _ = self.authed(|| {
                        self.transport
                            .contact_withdraw_offer(&peer_id, &format_uuid(&offer.offer_id))
                    });
                }
            }
        }
        // Every exchange raises the generation: the highest this person knows, plus one.
        let known = prior.as_ref().map_or(0, |p| u64::from(p.generation));
        let relay = self.relay_half(&peer)?.unwrap_or(0);
        let mut generation = known.max(relay).saturating_add(1);
        let mut raised = false;
        loop {
            // Refused before the relay is asked: a generation the link record cannot hold.
            check_generation(generation)?;
            let request = ContactLinkRequest {
                own_anchor,
                peer_anchor: o.peer_anchor,
                generation,
                state: ContactLinkState::Registered,
            };
            match self.authed(|| self.transport.contact_put_link(&peer_id, &request)) {
                Ok(_) => break,
                Err(e) if !raised && e.contact_failure() == Some(ContactFailure::LinkConflict) => {
                    raised = true;
                    let seen = self.relay_half(&peer)?.unwrap_or(0);
                    if seen < generation {
                        return Err(e.into());
                    }
                    generation = seen.saturating_add(1);
                }
                Err(e) => return Err(e.into()),
            }
        }
        let generation = check_generation(generation)?;
        let now = self.clock.now_ms();
        // The relay calls are done: only the local write is under the lock.
        let _g = self.serial(&self.contacts_lock);
        let view = self.with_crypto(|c, db, a| {
            let prior = db.contact_link(&a.lsk, &peer)?;
            // A record merged meanwhile raised the generation above the one the relay now holds.
            if prior.as_ref().is_some_and(|p| p.generation >= generation) {
                return Err(CoreError::Relay {
                    status: 409,
                    code: "link_conflict".into(),
                });
            }
            if repin {
                withdraw_local_offers(c, db, a, &peer, now)?;
            }
            let row = ContactLinkRow {
                peer_space: peer,
                peer_anchor: o.peer_anchor,
                own_anchor,
                petname,
                presented_name: o.display_name(),
                status: LinkState::Active,
                generation,
                at_ms: 0,
                level: Some(o.level),
                favourite: prior.as_ref().is_some_and(|p| p.favourite),
                last_used_ms: prior.as_ref().and_then(|p| p.last_used_ms),
                blocked: false,
                statement: None,
            };
            let trust = LinkTrust::Active(o.accepted_set.clone());
            let row = save_link(c, db, a, now, row, Some(&trust))?;
            set_unverified(db, &peer, false)?;
            Ok(view_of(
                &row,
                Some(&trust),
                &c.trust.space_id_bytes(),
                false,
            ))
        })?;
        self.notify();
        Ok(view)
    }
}
