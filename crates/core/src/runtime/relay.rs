//! The relay of the device (`spec/pairing-v1.md` §4.4, §10).
//!
//! A device talks to **one** relay: the one of its space. Until the device is provisioned the
//! relay is not settled: it may come from the build (a default for development, none in a release
//! build), from a link or a QR code, or from a field the user filled. Whatever the source, a relay
//! that was *read* is not trustworthy by itself (whoever shows the QR code chooses it): the
//! application shows it to the user, and **nothing about it is kept for good before the pairing
//! or the creation succeeds**. What is written earlier is the *pending* relay
//! (`meta.pending_relay_url`), in the transaction that seals a record only a stop could lose
//! (the verified batch of a pairing, the keys of a founder); it is forgotten when that record is.
//!
//! | what | where |
//! |------|-------|
//! | the relay of a provisioned device | `meta.relay_url`, written in the transaction of the provisioning; never changes afterwards |
//! | a relay chosen with [`Engine::set_relay`] | `meta.relay_url` (a device that is not provisioned; or, once, a provisioned device that has none: see below) |
//! | the relay of a pairing or a creation under way | the transport only (in memory) until the pairing seals its batch (new device) or the founder seals its keys; then `meta.pending_relay_url` as well, so that a stop does not lose the relay the pending record belongs to |
//!
//! At opening the relay is, in this order: the one of the pending record, `meta.relay_url`, the
//! default of the build ([`EngineConfig::default_relay_url`], or the one the transport was made
//! with), or none. A pairing or a creation that fails, is cancelled or expires puts the relay
//! back; a provisioned device never changes relay, **except by a migration of its whole
//! space** (`docs/relay-migration.md`): [`Engine::start_relay_migration`],
//! [`Engine::confirm_relay_migration`] and [`Engine::switch_relay_emergency`], each one a
//! decision of the user. A declaration received from another device never moves this one.
//!
//! **One exception, once:** a device provisioned *before* the relay was kept (`meta.relay_url`
//! absent) and opened by a build that has no default relay has none: it could neither sync nor
//! ring the doorbell, and nothing else could give it one. [`Engine::set_relay`] then accepts one
//! relay, which becomes its own for good (the next call is refused like for any provisioned
//! device).
//!
//! ## The gate
//!
//! Every decision about the relay is taken with [`Engine::relay_gate`] held: the start of a
//! session (the checks and the switch of the transport it allows, and the count), the end of a
//! session and the settling that follows, `set_relay`, and the passage of a founder to the relay
//! of its pending keys ([`Engine::exclusive_relay`]). Two sessions at the same relay may overlap;
//! one that needs another relay, or `set_relay`, finds the gate taken by a session and fails
//! with `InvalidInput`. A session is held by a [`RelayHold`], which gives it back on **every**
//! path (an error, a drop, a panic).
//!
//! ## What is not closed
//!
//! The relay a session talks to is a property of the shared transport, not of each request: a
//! call that was started by a thread of the app *while* the session ends (`cancel()` from another
//! thread) can leave after the transport went back to the relay the device keeps, and carry the
//! `pairing_token` of the session there. That relay is the one the device keeps (its own, or none),
//! or, if another session at another relay began right after, the relay that session was started
//! for (one the user typed or scanned). The token only opens a channel that is being closed. Closing it would take a
//! relay per request in the transport, which is out of the scope of this lot.

use std::ops::Deref;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{MutexGuard, PoisonError};

use zeroize::Zeroizing;

use crate::crypto::new_uuid;
use crate::error::{CoreError, Result};
use crate::migration::{canonical_relay_url, RelayMigration};
use crate::pin::seal_item_state;
use crate::relay_url::{check_base_url, check_relay_url};
use crate::runtime::engine::{
    lock, Blocked, Engine, Flags, Serial, SyncReport, FEATURES_KEY, ROTATION_STALLED_KEY,
    SPACE_KEY_RETRY_KEY, UNKNOWN_PLATFORM, UNNAMED_DEVICE,
};
use crate::runtime::pairing::{FOUNDER_PENDING, JOINER_PENDING};
use crate::runtime::store::{Db, DeviceState};
use crate::runtime::transport::{AdoptDevice, AdoptSpace, ClientInfo, RelayError, SessionRequest};
use crate::{device_id_from_ed25519, FORMAT_MAX, FORMAT_MIN};

/// `meta` key: the relay of the device (normalised base URL).
pub(crate) const RELAY_URL_KEY: &str = "relay_url";
/// `meta` key: the relay of the pending record (a sealed batch, or the keys of a founder).
pub(crate) const PENDING_RELAY_KEY: &str = "pending_relay_url";

/// `meta` key: the highest `migration_epoch` this device applied (decimal).
pub(crate) const MIGRATION_EPOCH_KEY: &str = "relay_migration_epoch";
/// `meta` key: the highest `migration_epoch` the user dismissed (decimal).
pub(crate) const DISMISSED_MIGRATION_EPOCH_KEY: &str = "dismissed_relay_migration_epoch";
/// `meta` key: the verified declaration that waits for the user (wire bytes).
pub(crate) const PENDING_MIGRATION_KEY: &str = "pending_relay_migration";
/// Maximum seconds a `migration_epoch` may sit ahead of this device's own clock (7 days).
pub(crate) const MAX_MIGRATION_EPOCH_AHEAD_SECS: u64 = 7 * 24 * 3600;
/// `meta` key: present after a change of relay until the devices of the new one were read.
pub(crate) const ROSTER_DUE_KEY: &str = "relay_roster_due";
/// How many epochs behind its own a device recreates a space on a new relay. The restore
/// machinery then signs the missing rotations there (`api-v1.md` §7.5.1), so that a device that
/// had not seen the last rotations of the old relay can still follow: without them it would
/// never accept a later one (`format-v1.md` §8.3, strictly the next epoch). 24 monthly
/// rotations are about two years.
pub(crate) const ADOPT_EPOCH_REWIND: u32 = 24;

/// A relay migration declared by another device of the space, waiting for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingMigration {
    /// The whole address of the new relay: show it before asking for the confirmation.
    pub new_relay_url: String,
    pub migration_epoch: u32,
    pub issued_at_ms: u64,
    pub issued_by_device_id: String,
    pub issued_by_name: String,
}

pub(crate) fn applied_migration_epoch(db: &Db<'_>) -> Result<u32> {
    Ok(db
        .meta_get_string(MIGRATION_EPOCH_KEY)?
        .and_then(|s| s.parse().ok())
        .unwrap_or(0))
}

pub(crate) fn dismissed_migration_epoch(db: &Db<'_>) -> Result<u32> {
    Ok(db
        .meta_get_string(DISMISSED_MIGRATION_EPOCH_KEY)?
        .and_then(|s| s.parse().ok())
        .unwrap_or(0))
}

pub(crate) fn highest_migration_epoch(db: &Db<'_>) -> Result<u32> {
    Ok(applied_migration_epoch(db)?.max(dismissed_migration_epoch(db)?))
}

/// The relay kept for this device, in its normalised form.
pub(crate) fn kept_relay(db: &Db<'_>) -> Result<Option<String>> {
    Ok(db
        .meta_get_string(RELAY_URL_KEY)?
        .and_then(|u| normalised(&u)))
}

/// The install token as sent: a secret, wiped with the value.
fn install_token_of(token: &str) -> Result<Zeroizing<String>> {
    let token = token.trim();
    if token.is_empty() {
        return Err(CoreError::input("the installation token is missing"));
    }
    Ok(Zeroizing::new(token.to_owned()))
}

/// Everything a change of relay holds: nothing else syncs, sends or rotates meanwhile, and no
/// pairing starts. Fields drop in this order: the gate first, then the serialising locks.
struct Moving<'a> {
    _gate: ExclusiveRelay<'a>,
    _locks: [Serial<'a>; 6],
}

/// What the relay gate guards.
#[derive(Debug, Default)]
pub(crate) struct RelayState {
    /// Pairings and creations holding the relay: while there is one, the relay does not change.
    sessions: u32,
    /// A founder moves the transport to the relay of its pending keys and back
    /// ([`Engine::exclusive_relay`]): no other decision about the relay is taken meanwhile.
    exclusive: bool,
}

/// The normalised form of a relay URL, `None` if it is not one.
fn normalised(url: &str) -> Option<String> {
    check_base_url(url).ok().map(|b| b.url)
}

fn authority_of(url: &str) -> Option<String> {
    check_base_url(url).ok().map(|b| b.relay_authority())
}

/// A pairing or a creation holding the relay of the device (`engine` is `&Engine` or
/// `Arc<Engine>`). The hold ends with [`release`](Self::release) or when the value is dropped,
/// whichever comes first, exactly once.
pub(crate) struct RelayHold<E: Deref<Target = Engine>> {
    engine: E,
    held: AtomicBool,
}

impl<E: Deref<Target = Engine>> RelayHold<E> {
    /// Starts a session at a relay: see [`Engine::begin_relay_session`].
    pub(crate) fn begin(
        engine: E,
        explicit: Option<&str>,
        from_link: Option<&str>,
    ) -> Result<Self> {
        engine.begin_relay_session(explicit, from_link)?;
        Ok(Self {
            engine,
            held: AtomicBool::new(true),
        })
    }

    /// The session is over, whatever the way: the device goes back to the relay it keeps unless
    /// it is provisioned, a sealed record needs this one, or another session holds it.
    /// Idempotent.
    pub(crate) fn release(&self) {
        if self.held.swap(false, Ordering::SeqCst) {
            self.engine.end_relay_session();
        }
    }
}

impl<E: Deref<Target = Engine>> Drop for RelayHold<E> {
    fn drop(&mut self) {
        self.release();
    }
}

/// Proof that no other decision about the relay is taken: the holder may move the transport.
/// Given back on drop.
pub(crate) struct ExclusiveRelay<'a>(&'a Engine);

impl Drop for ExclusiveRelay<'_> {
    fn drop(&mut self) {
        self.0.gate().exclusive = false;
    }
}

impl Engine {
    // ---------------------------------------------------------------------------------------
    // Migration of the space to another relay (`docs/relay-migration.md`)
    // ---------------------------------------------------------------------------------------

    /// Moves the space to another relay, the current one being reachable: recreates the space
    /// there with all its devices (`install_token`: an unused invitation of the new relay), tells
    /// the other devices through the current one, then moves this device. They only move once
    /// their user confirms ([`confirm_relay_migration`](Self::confirm_relay_migration)).
    ///
    /// `InvalidInput` for a URL that is not an `https` relay, or the current one. If it fails,
    /// this device stays where it is; calling it again with the same values finishes the job,
    /// also when the space was already created on the new relay. Blocks.
    ///
    /// The application asks for a fresh strong authentication before calling it.
    pub fn start_relay_migration(&self, new_relay_url: &str, install_token: &str) -> Result<()> {
        let target = canonical_relay_url(new_relay_url)?;
        let token = install_token_of(install_token)?;
        {
            let _moving = self.hold_for_move()?;
            let current = self
                .transport
                .relay_url()
                .ok_or(CoreError::RelayNotConfigured)?;
            if normalised(&current).as_deref() == Some(target.as_str()) {
                return Err(CoreError::input("this is already the relay of the space"));
            }
            // What the other devices did up to now first: the keys, the members and the
            // revocations the new relay starts from.
            self.catch_up_with_the_relay()?;
            self.check_can_move()?;
            self.adopt_or_join(&target, token)?;
            let epoch = self.announce_migration(&target)?;
            self.move_to_relay(&target, Some(epoch))?;
        }
        // Brings the new relay up to the current key. A failure is left for the next sync.
        let _ = self.sync();
        Ok(())
    }

    /// The migration another device declared and that waits for the user, if any. Never moves
    /// anything. Show the whole URL, then pass both `new_relay_url` and `migration_epoch` back to
    /// [`confirm_relay_migration`](Self::confirm_relay_migration).
    pub fn pending_relay_migration(&self) -> Result<Option<PendingMigration>> {
        if !self.is_provisioned() {
            return Ok(None);
        }
        Ok(self.waiting_migration()?.map(|(pending, _)| pending))
    }

    /// Moves this device to the relay of the pending migration, on the user's confirmation.
    /// `InvalidInput` when nothing is pending, or when the stored declaration does not match the
    /// `new_relay_url` and `migration_epoch` the user was shown (so a newer declaration arriving
    /// while a prompt is open can never be confirmed by mistake). What the old relay still holds
    /// is read first, when it can be reached. Blocks.
    ///
    /// The application asks for a fresh strong authentication before calling it.
    pub fn confirm_relay_migration(&self, new_relay_url: &str, migration_epoch: u32) -> Result<()> {
        let expected = canonical_relay_url(new_relay_url)?;
        let _moving = self.hold_for_move()?;
        // Best effort: the old relay may be gone.
        let _ = self.catch_up_with_the_relay();
        self.check_can_move()?;
        let Some((pending, _)) = self.waiting_migration()? else {
            return Err(CoreError::input("no relay migration is pending"));
        };
        if pending.new_relay_url != expected || pending.migration_epoch != migration_epoch {
            return Err(CoreError::input(
                "the pending migration changed: show it again before confirming",
            ));
        }
        self.move_to_relay(&pending.new_relay_url, Some(pending.migration_epoch))
    }

    /// Forgets the pending migration and remembers its epoch so a replay does not bring the
    /// prompt back: this device stays on its relay.
    pub fn dismiss_relay_migration(&self) -> Result<()> {
        let a = self.active()?;
        let valid_epoch = self.waiting_migration()?.map(|(p, _)| p.migration_epoch);
        self.live_tx(&a, |db| {
            if let Some(ep) = valid_epoch {
                let next = dismissed_migration_epoch(db)?.max(ep);
                db.meta_set(DISMISSED_MIGRATION_EPOCH_KEY, next.to_string().as_bytes())?;
            }
            db.meta_delete(PENDING_MIGRATION_KEY)
        })?;
        self.notify();
        Ok(())
    }

    /// Moves this device to another relay without the current one (lost, or gone). On the first
    /// device to move, `install_token` (an unused invitation of the new relay) recreates the space
    /// there with all its devices; the others pass `None`. The same URL is accepted only with a
    /// token (a relay that lost its data). Blocks.
    ///
    /// The application shows the whole URL and asks for a fresh strong authentication before
    /// calling it.
    pub fn switch_relay_emergency(
        &self,
        new_relay_url: &str,
        install_token: Option<&str>,
    ) -> Result<()> {
        let target = canonical_relay_url(new_relay_url)?;
        let token = install_token.map(install_token_of).transpose()?;
        let adopts = token.is_some();
        {
            let _moving = self.hold_for_move()?;
            match token {
                Some(token) => self.adopt_or_join(&target, token)?,
                None => {
                    let current = self.transport.relay_url().and_then(|u| normalised(&u));
                    if current.as_deref() == Some(target.as_str()) {
                        return Err(CoreError::input("this is already the relay of the space"));
                    }
                }
            }
            self.move_to_relay(&target, None)?;
        }
        if adopts {
            let _ = self.sync();
        }
        Ok(())
    }

    fn hold_for_move(&self) -> Result<Moving<'_>> {
        // In the global lock order.
        let locks = [
            self.serial(&self.departure_lock),
            self.serial(&self.sync_lock),
            self.serial(&self.dispatch_lock),
            self.serial(&self.transfer_lock),
            self.serial(&self.log_lock),
            self.serial(&self.contacts_lock),
        ];
        let gate = {
            let mut state = self.gate();
            if state.sessions > 0 || state.exclusive {
                return Err(CoreError::input("a pairing is in progress on this device"));
            }
            state.exclusive = true;
            ExclusiveRelay(self)
        };
        self.check_can_move()?;
        Ok(Moving {
            _gate: gate,
            _locks: locks,
        })
    }

    fn check_can_move(&self) -> Result<()> {
        self.active()?;
        if self.blocked() == Some(Blocked::Revoked) {
            return Err(CoreError::Blocked {
                reason: format!("{:?}", Blocked::Revoked),
            });
        }
        if self.departure_pending() {
            return Err(CoreError::input("this device is leaving its space"));
        }
        Ok(())
    }

    /// Reads and applies the log of the current relay to its end. The caller holds `log_lock`.
    fn catch_up_with_the_relay(&self) -> Result<()> {
        self.ensure_session()?;
        if !self.pull_log(&mut SyncReport::default())? {
            return Err(CoreError::Network {
                reason: "the log of the relay could not be read to its end".into(),
            });
        }
        Ok(())
    }

    pub(crate) fn waiting_migration(&self) -> Result<Option<(PendingMigration, Vec<u8>)>> {
        self.read_crypto(|c, _| {
            self.store.read(|db| {
                let Some(bytes) = db.meta_get(PENDING_MIGRATION_KEY)? else {
                    return Ok(None);
                };
                let Ok(m) = RelayMigration::from_bytes(&bytes) else {
                    return Ok(None);
                };
                // Checked again: the signer may have been revoked since.
                if c.trust.verify_relay_migration(&m).is_err()
                    || m.migration_epoch <= applied_migration_epoch(db)?
                    || kept_relay(db)?.as_deref() == Some(m.new_relay_url.as_str())
                {
                    return Ok(None);
                }
                let device_id = device_id_from_ed25519(&m.issued_by)?;
                let row = db.device(&device_id)?;
                if row
                    .as_ref()
                    .is_some_and(|r| r.state == DeviceState::RevokedByRelay)
                {
                    return Ok(None);
                }
                let pending = PendingMigration {
                    new_relay_url: m.new_relay_url,
                    migration_epoch: m.migration_epoch,
                    issued_at_ms: m.issued_at_ms,
                    issued_by_device_id: device_id,
                    issued_by_name: row.map_or_else(|| UNNAMED_DEVICE.to_owned(), |r| r.name),
                };
                Ok(Some((pending, bytes)))
            })
        })
    }

    /// The space as this device knows it, for a relay that does not: every member still there,
    /// each with a certificate of this device, and the list of them it signs.
    fn adoption_request(&self, install_token: Zeroizing<String>) -> Result<AdoptSpace> {
        let rows = self.store.read(|db| db.devices())?;
        let now = u64::try_from(self.server_now_ms()).unwrap_or(0);
        self.read_crypto(|c, a| {
            let key_epoch = c
                .trust
                .key_epoch()
                .saturating_sub(ADOPT_EPOCH_REWIND)
                .max(1);
            let mut members = Vec::new();
            let mut devices = Vec::new();
            for m in c.trust.members() {
                let device_id = m.device_id()?;
                let row = rows.iter().find(|r| r.device_id == device_id);
                if row.is_some_and(|r| {
                    matches!(r.state, DeviceState::Revoked | DeviceState::RevokedByRelay)
                }) {
                    continue;
                }
                // The names and platforms follow the rules of the relay (`api-v1.md` §2.3).
                let name = row
                    .map(|r| r.name.trim())
                    .filter(|n| {
                        !n.is_empty() && n.chars().count() <= 64 && !n.chars().any(char::is_control)
                    })
                    .unwrap_or(UNNAMED_DEVICE);
                let platform = if device_id == a.device_id {
                    Some(self.cfg.platform.as_str())
                } else {
                    row.map(|r| r.platform.as_str())
                };
                let platform = platform
                    .filter(|p| {
                        (1..=32).contains(&p.len())
                            && p.bytes()
                                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                    })
                    .unwrap_or(UNKNOWN_PLATFORM);
                devices.push(AdoptDevice {
                    device_id,
                    name: name.to_owned(),
                    platform: platform.to_owned(),
                    sign_pk: m.ed25519.clone(),
                    box_pk: m.x25519.clone(),
                    certificate: a.keys.sign_device_cert(&a.space_id, &m, now)?.to_bytes()?,
                });
                members.push(m);
            }
            let member_list = c
                .trust
                .issue_adoption_list(&a.keys, members, key_epoch, now)?
                .to_bytes()?;
            Ok(AdoptSpace {
                install_token,
                space_id: a.space_id.clone(),
                key_epoch,
                member_list,
                devices,
            })
        })
    }

    /// Recreates the space on the relay at `target`. A relay that already has it (an answer that
    /// was lost, an earlier attempt that stopped later, another device that moved first) is
    /// accepted if it opens a session for this device in this space.
    fn adopt_or_join(&self, target: &str, install_token: Zeroizing<String>) -> Result<()> {
        let request = self.adoption_request(install_token)?;
        match self.transport.adopt_space(target, &request) {
            Ok(_) => Ok(()),
            Err(RelayError::Api(p)) if p.code == "space_exists" => match self.probe_relay(target) {
                Ok(()) => Ok(()),
                Err(e @ RelayError::Network(_)) => Err(e.into()),
                Err(_) => Err(RelayError::Api(p).into()),
            },
            Err(e) => Err(e.into()),
        }
    }

    /// Whether the relay at `target` knows this device in this space. The transport goes there for
    /// the two calls and comes back; no session is kept. The caller holds [`Moving`].
    fn probe_relay(&self, target: &str) -> std::result::Result<(), RelayError> {
        let a = self
            .active()
            .map_err(|e| RelayError::Network(e.to_string()))?;
        let before = self.transport.relay_url();
        self.drop_session();
        self.transport.set_relay(Some(target))?;
        let answer = self
            .transport
            .auth_challenge(&a.device_id)
            .and_then(|challenge| {
                let signature = a
                    .keys
                    .sign_relay_auth(&a.space_id, &challenge.challenge)
                    .map_err(|e| RelayError::Network(e.to_string()))?;
                self.transport.auth_session(&SessionRequest {
                    device_id: a.device_id.clone(),
                    challenge: challenge.challenge,
                    signature,
                    client: ClientInfo {
                        format_min: FORMAT_MIN,
                        format_max: FORMAT_MAX,
                        app_version: self.cfg.app_version.clone(),
                        platform: self.cfg.platform.clone(),
                    },
                })
            })
            .map(|_| ());
        let restored = self.transport.set_relay(before.as_deref());
        self.drop_session();
        restored?;
        answer
    }

    /// Tells the other devices, through the current relay, where the space went. Returns the
    /// epoch of the declaration. The caller holds [`Moving`].
    fn announce_migration(&self, target: &str) -> Result<u32> {
        let a = self.active()?;
        let now = u64::try_from(self.clock.now_ms()).unwrap_or(0);
        let valid_waiting = self
            .waiting_migration()?
            .map_or(0, |(p, _)| p.migration_epoch);
        let known = self
            .store
            .read(|db| Ok(highest_migration_epoch(db)?.max(valid_waiting)))?;
        // Above every epoch this device knows (applied, dismissed, or still-trusted pending), and
        // at least this device's own clock in seconds (never the relay's clock).
        let now_secs = u32::try_from(now / 1000).unwrap_or(u32::MAX - 1);
        let epoch = known.saturating_add(1).max(now_secs);
        if epoch == u32::MAX {
            return Err(CoreError::Internal {
                reason: "migration epoch exhausted".into(),
            });
        }
        let statement = a
            .keys
            .sign_relay_migration(&a.space_id, epoch, target, now)?;
        let event_id = new_uuid()?;
        let mut caught_up = false;
        loop {
            let (key_epoch, envelope) = self.read_crypto(|c, _| {
                let key = c.ring.current()?;
                Ok((key.epoch(), seal_item_state(&statement, &event_id, key)?))
            })?;
            match self.authed(|| {
                self.transport
                    .post_item_state(&event_id, key_epoch, &envelope)
            }) {
                Ok(_) => return Ok(epoch),
                // A rotation slipped in: read it, and seal again.
                Err(RelayError::Api(p)) if p.code == "stale_key_epoch" && !caught_up => {
                    caught_up = true;
                    self.catch_up_with_the_relay()?;
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// Makes `target` the relay of this device. The log of a new relay is read from its start,
    /// and its `seq` numbers cannot be compared with those of the old one: every superseded
    /// epoch becomes final, as after a log that went back (`api-v1.md` §7.5). The caller holds
    /// [`Moving`].
    fn move_to_relay(&self, target: &str, migration_epoch: Option<u32>) -> Result<()> {
        let before = self.transport.relay_url();
        self.point_transport_at(Some(target))?;
        let committed = self.with_crypto(|c, db, _| {
            db.meta_set(RELAY_URL_KEY, target.as_bytes())?;
            db.meta_delete(PENDING_RELAY_KEY)?;
            if let Some(epoch) = migration_epoch {
                db.meta_set(MIGRATION_EPOCH_KEY, epoch.to_string().as_bytes())?;
            }
            db.meta_delete(PENDING_MIGRATION_KEY)?;
            db.meta_set(ROSTER_DUE_KEY, b"1")?;
            db.meta_delete(FEATURES_KEY)?;
            db.meta_delete(ROTATION_STALLED_KEY)?;
            db.meta_delete(SPACE_KEY_RETRY_KEY)?;
            db.set_cursor(0)?;
            db.clear_cleanup_notices()?;
            // What waits to be sent waited for the old relay: tried at once on the new one.
            for op in db.pending_ops()? {
                db.defer_op(op.op_id, 0, "relay_changed")?;
            }
            c.ring.freeze_supersessions();
            Self::persist_crypto(c, db)
        });
        if let Err(e) = committed {
            let _ = self.point_transport_at(before.as_deref());
            return Err(e);
        }
        // Nothing the old relay said applies to the new one.
        self.drop_session();
        if let Ok(mut inner) = lock(&self.inner) {
            inner.server_offset_ms = 0;
        }
        if let Ok(mut f) = lock(&self.flags) {
            *f = Flags::default();
        }
        if let Ok(mut ops) = lock(&self.resynced_ops) {
            ops.clear();
        }
        self.contacts_refresh_due_ms.store(0, Ordering::SeqCst);
        self.offers_poll_due_ms.store(0, Ordering::SeqCst);
        self.reset_inbox_hints();
        self.relay_generation.fetch_add(1, Ordering::SeqCst);
        self.notify();
        Ok(())
    }

    /// Takes the relay gate (a panic that poisoned it left a counter that is still right).
    fn gate(&self) -> MutexGuard<'_, RelayState> {
        self.relay_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The relay this device talks to now (`https://host[:port][/prefix]`): the one of its space
    /// once provisioned; before, the one a pairing or a creation is using, the one chosen with
    /// [`set_relay`](Self::set_relay), or the default of the build. `None`: not configured, every
    /// call to the relay then fails (`RelayNotConfigured` for a pairing or a creation).
    pub fn relay_url(&self) -> Option<String> {
        self.transport.relay_url()
    }

    /// Chooses the relay of a device that is not provisioned (the "Relais" field), and keeps it.
    ///
    /// `InvalidInput` for a URL that is not a valid relay (`https` only, no user information,
    /// query or fragment, a valid port written with digits only, an ASCII host), for a
    /// provisioned device (its relay is the one of its space and never changes), and while a
    /// pairing or a creation is under way or pending ([`resume_pairing`](Self::resume_pairing)
    /// settles a pending one first).
    ///
    /// **Exception, once:** a provisioned device that keeps no relay (it was provisioned before
    /// the relay was kept, and this build has no default) accepts one; it is then the relay of
    /// its space for good.
    pub fn set_relay(&self, url: &str) -> Result<()> {
        let base = check_relay_url(url)?;
        // Held for the whole change: no session starts, none ends, meanwhile.
        let state = self.gate();
        if state.sessions > 0 || state.exclusive {
            return Err(CoreError::input("a pairing is in progress on this device"));
        }
        if self.is_provisioned() {
            let kept = self.store.read(|db| db.meta_get_string(RELAY_URL_KEY))?;
            if kept.is_some() {
                return Err(CoreError::input(
                    "this device belongs to a space: its relay cannot change",
                ));
            }
            // Provisioned before the relay was kept: this relay becomes its own, once.
        } else if self.has_pending_pairing()? {
            return Err(CoreError::input(
                "a pairing is pending on this device: settle it first",
            ));
        }
        let before = self.transport.relay_url();
        self.point_transport_at(Some(&base.url))?;
        let kept = self
            .store
            .tx(|db| db.meta_set(RELAY_URL_KEY, base.url.as_bytes()));
        if kept.is_err() {
            // What is not kept is not used.
            let _ = self.point_transport_at(before.as_deref());
        }
        drop(state);
        kept
    }

    /// Points the transport at `url` (`None`: no relay) unless it already is. The caller holds
    /// the relay gate (or is the only one that can: opening).
    pub(crate) fn point_transport_at(&self, url: Option<&str>) -> Result<()> {
        let want = url.and_then(normalised);
        if self.transport.relay_url() == want {
            return Ok(());
        }
        // Another relay: what the doorbell of the old one said about an inbox means nothing here.
        self.reset_inbox_hints();
        self.transport
            .set_relay(want.as_deref())
            .map_err(Into::into)
    }

    /// The relay a device falls back to: the one it kept, else the default of the build.
    fn base_relay(&self) -> Option<String> {
        self.store
            .read(|db| db.meta_get_string(RELAY_URL_KEY))
            .ok()
            .flatten()
            .or_else(|| self.relay_default.clone())
    }

    /// Opening: decides the relay (see the module documentation). Never fails the opening: a
    /// relay that cannot be used leaves the device without one.
    pub(crate) fn load_relay(&self) {
        let read = self.store.read(|db| {
            Ok((
                db.meta_get_string(RELAY_URL_KEY)?,
                db.meta_get_string(PENDING_RELAY_KEY)?,
                db.secret_exists(JOINER_PENDING)? || db.secret_exists(FOUNDER_PENDING)?,
            ))
        });
        let Ok((kept, pending, has_pending)) = read else {
            return;
        };
        let provisioned = self.is_provisioned();
        let chosen = if !provisioned && has_pending {
            pending.or_else(|| kept.clone())
        } else {
            kept.clone()
        }
        .or_else(|| self.relay_default.clone());
        // A device provisioned before the relay was kept (it was the build's): that relay is its
        // own from now on, whatever the build says later. Without a default it has none, and
        // `set_relay` gives it one, once.
        if provisioned && kept.is_none() {
            if let Some(url) = chosen.as_deref().and_then(normalised) {
                let _ = self
                    .store
                    .tx(|db| db.meta_set(RELAY_URL_KEY, url.as_bytes()));
            }
        }
        if self.point_transport_at(chosen.as_deref()).is_err() {
            // Not usable (a URL a newer build refuses): no relay rather than the wrong one.
            let _ = self.transport.set_relay(None);
        }
    }

    /// Puts the relay back to the one the device keeps (or the default of the build), unless a
    /// session holds the relay (it puts it back itself when it ends).
    pub(crate) fn restore_base_relay(&self) {
        let state = self.gate();
        if state.sessions == 0 && !state.exclusive {
            let _ = self.point_transport_at(self.base_relay().as_deref());
        }
    }

    /// Writes the relay of the pairing that is sealing its pending record, in the transaction of
    /// that record.
    pub(crate) fn stage_pending_relay(&self, db: &Db<'_>) -> Result<()> {
        match self.transport.relay_url() {
            Some(url) => db.meta_set(PENDING_RELAY_KEY, url.as_bytes()),
            None => db.meta_delete(PENDING_RELAY_KEY),
        }
    }

    /// Starts a pairing or a creation at a relay (new device, founder), before anything is
    /// consumed. `explicit` is the relay the user typed (a full URL), `from_link` the origin read
    /// in a link or a QR code (`https://<authority>`); when both are given they must name the
    /// same authority. Reached through [`RelayHold::begin`], which gives the session back on
    /// every path.
    ///
    /// The relay is, in this order: `explicit`; the origin of the link, unless it is the one
    /// already used (then its prefix, if any, stays); the current relay. A device that has none
    /// answers `RelayNotConfigured`. If another relay is wanted the transport is pointed at it
    /// now, for the duration of the session: [`end_relay_session`](Self::end_relay_session) puts
    /// it back unless the device was provisioned or sealed a pending record. A candidate that is
    /// not a valid relay is `InvalidInput`, with nothing switched.
    ///
    /// Everything is decided **under the relay gate**, and the session is counted only when no
    /// step can fail any more: a refusal leaves the transport and the count as they were. Several
    /// sessions at the same relay may overlap (one sealed batch at a time is checked when it is
    /// sealed); one that needs another relay is `InvalidInput` while another is active. A device
    /// that became provisioned meanwhile is refused (`InvalidInput`).
    fn begin_relay_session(&self, explicit: Option<&str>, from_link: Option<&str>) -> Result<()> {
        let explicit = explicit
            .map(str::trim)
            .filter(|u| !u.is_empty())
            .map(check_relay_url)
            .transpose()?;
        let link = from_link.map(check_relay_url).transpose()?;
        if let (Some(e), Some(l)) = (&explicit, &link) {
            if e.relay_authority() != l.relay_authority() {
                return Err(CoreError::input(
                    "the link and the relay entered name different relays",
                ));
            }
        }
        let mut state = self.gate();
        if state.exclusive {
            return Err(CoreError::input(
                "another pairing is in progress on this device",
            ));
        }
        // Checked again under the gate: the caller's check may be stale (a session of another
        // thread provisioned the device since), and a provisioned device never changes relay.
        if self.is_provisioned() {
            return Err(CoreError::input("device already provisioned"));
        }
        let current = self.transport.relay_url();
        let target = match (&explicit, &link) {
            (Some(e), _) => Some(e.url.clone()),
            (None, Some(l)) => {
                let same = current.as_deref().and_then(authority_of).as_deref()
                    == Some(l.relay_authority().as_str());
                (!same).then(|| l.url.clone())
            }
            (None, None) => None,
        };
        if target.is_none() && current.is_none() {
            return Err(CoreError::RelayNotConfigured);
        }
        let switches = target
            .as_deref()
            .is_some_and(|t| Some(t) != current.as_deref());
        if switches {
            if state.sessions > 0 {
                return Err(CoreError::input(
                    "another pairing is in progress on this device",
                ));
            }
            // A sealed batch that is still there belongs to the relay the transport points at (a
            // session of another thread that just ended, `resume_pairing` having found it held):
            // moving the transport would have it probed at the wrong relay and dropped. The
            // founder's keys are not concerned, `drop_founder_of_another_relay` handles them.
            if self
                .store
                .read(|db| db.secret_exists(JOINER_PENDING))
                .unwrap_or(true)
            {
                return Err(CoreError::input(
                    "a pairing is pending on this device: settle it first",
                ));
            }
        }
        if let Some(url) = target {
            self.point_transport_at(Some(&url))?;
        }
        state.sessions += 1;
        Ok(())
    }

    /// The pairing or the creation started by [`begin_relay_session`](Self::begin_relay_session)
    /// is over, whatever the way (through [`RelayHold::release`]).
    fn end_relay_session(&self) {
        let mut state = self.gate();
        state.sessions = state.sessions.saturating_sub(1);
        self.settle_with(&state);
    }

    /// A device that is not provisioned, with nothing pending and no session under way, goes
    /// back to the relay it keeps; its pending relay is forgotten. Idempotent.
    pub(crate) fn settle_relay(&self) {
        let state = self.gate();
        self.settle_with(&state);
    }

    /// [`settle_relay`](Self::settle_relay), with the gate held (`state`).
    fn settle_with(&self, state: &RelayState) {
        if state.sessions > 0 || state.exclusive || self.is_provisioned() {
            return;
        }
        if self.has_pending_pairing().unwrap_or(true) {
            return;
        }
        let _ = self.store.tx(|db| db.meta_delete(PENDING_RELAY_KEY));
        let _ = self.point_transport_at(self.base_relay().as_deref());
    }

    /// Sessions holding the relay (tests).
    #[cfg(test)]
    pub(crate) fn relay_sessions(&self) -> u32 {
        self.gate().sessions
    }

    /// For a creation that holds one session (its own): takes the relay for itself, to move the
    /// transport to another relay and back (the probe of the keys of an earlier attempt). It
    /// fails with `InvalidInput`, nothing moved, if another session is active, or another
    /// decision about the relay is being taken. While the value lives every other start of a
    /// session and `set_relay` is refused, and nothing settles the relay.
    pub(crate) fn exclusive_relay(&self) -> Result<ExclusiveRelay<'_>> {
        let mut state = self.gate();
        if state.exclusive || state.sessions > 1 {
            return Err(CoreError::input(
                "another pairing is in progress on this device",
            ));
        }
        state.exclusive = true;
        Ok(ExclusiveRelay(self))
    }
}
