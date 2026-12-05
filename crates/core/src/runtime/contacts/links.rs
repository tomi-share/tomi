//! The contacts a person has: the link rows, their views, and the user's actions on them
//! (`spec/contacts-v1.md` §3.4, §4.6, §5.1).
//!
//! A link is a row of `contact_links` (the pinned anchor, the petname, the level, the state) next
//! to what it trusts for the other person's devices ([`LinkTrust`]). Every change of one of them by
//! the user is **signed as a [`LinkStatement`]** and queued as an item state, so that the person's
//! other devices converge ([`super::records`]); it never registers anything at the relay by itself
//! (only the removal, which the user asked for, and the end of an exchange do).

use std::collections::BTreeSet;

use crate::contacts::names::cut_on_boundary;
use crate::contacts::{
    pin, safety_code, LinkDevice, LinkRecord, LinkState, LinkStatement, LinkTrust, OfferState,
    OutgoingOffer, OutgoingOfferRecord, VerificationLevel, LINK_MAX_DEVICES, PETNAME_MAX_BYTES,
    PRESENTED_NAME_MAX_BYTES,
};
use crate::crypto::{format_uuid, sha256};
use crate::error::{ContactError, CoreError, Result};
use crate::pin::{OutgoingItemState, StateStatement};
use crate::runtime::contact_transport::{ContactLinkRequest, ContactLinkState};
use crate::runtime::engine::{Active, Crypto, Engine};
use crate::runtime::store::{ContactLinkRow, Db, NewOp, OpKind, RequestAnswer};

use super::{peer_bytes, peer_string};

/// `meta` key: the links that show "needs verification" (a newer device set that nobody the link
/// trusts signed was ignored): the concatenated 16-byte space ids.
const UNVERIFIED_KEY: &str = "contact_unverified";

// ---------------------------------------------------------------------------------------------
// Views
// ---------------------------------------------------------------------------------------------

/// State of a link as the user sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContactState {
    /// Offers can be sent to this contact (to its confirmed devices).
    Active,
    /// Nothing is sent to or accepted from this contact: a fork of its device set, or a link the
    /// other devices of the person suspended and this one could not resume. Cured by a newer
    /// statement that heals the fork, or by a new exchange (`contacts-v1.md` §3.3, §4.6).
    Suspended,
    /// The user removed it. Kept as a record that stops an older statement from reviving it.
    Removed,
}

/// A device of a contact, as the link trusts it (`contacts-v1.md` §3.2, §3.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactDeviceView {
    pub ed25519: [u8; 32],
    /// The short, platform-independent name of the device: the contact statement carries no device
    /// name. Four groups of four hexadecimal digits.
    pub fingerprint: String,
    pub contact_capable: bool,
    /// The user (or the exchange) vouched for it. An unconfirmed device is "a new device of Léa".
    pub confirmed: bool,
}

/// A contact, for a list or a sheet. Holds what the user named it and what the link trusts; never
/// a key the user would have to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactView {
    /// The other person's space (the identifier every call names a contact by).
    pub peer_space_id: String,
    /// What this person calls the contact.
    pub petname: String,
    /// What the contact presented itself as, as it may be shown on a screen (sanitised).
    pub presented_name: String,
    pub state: ContactState,
    /// How the link was verified last (`None` for a link that carries no level).
    pub level: Option<VerificationLevel>,
    pub favourite: bool,
    /// Local only: a new exchange with this contact is refused.
    pub blocked: bool,
    /// Raised by every exchange (`contacts-v1.md` §5).
    pub generation: u32,
    /// Local only: when this device last sent to the contact.
    pub last_used_ms: Option<u64>,
    /// The 20 digits of the two pins, in five groups of four (`contacts-v1.md` §4.5).
    pub safety_code: String,
    /// The devices the link trusts, empty while it is suspended or removed.
    pub devices: Vec<ContactDeviceView>,
    /// The link shows "needs verification": a device set nobody it trusts signed was ignored, or
    /// this device has not yet learnt the contact's devices (the link came from another device of
    /// the person: [`Engine::refresh_contact_devices`]).
    pub needs_verification: bool,
}

impl ContactView {
    /// The devices that are not confirmed yet.
    pub fn unconfirmed_devices(&self) -> impl Iterator<Item = &ContactDeviceView> {
        self.devices.iter().filter(|d| !d.confirmed)
    }

    /// Whether offers can be sent to this contact's confirmed devices right now.
    pub fn can_send(&self) -> bool {
        self.state == ContactState::Active
            && self
                .devices
                .iter()
                .any(|d| d.confirmed && d.contact_capable)
    }
}

fn fingerprint(ed25519: &[u8; 32]) -> String {
    let digest = sha256(&[ed25519.as_slice()]);
    hex::encode_upper(&digest[..8])
        .as_bytes()
        .chunks(4)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn view_of(
    row: &ContactLinkRow,
    trust: Option<&LinkTrust>,
    own_space: &[u8; 16],
    unverified: bool,
) -> ContactView {
    let suspended =
        row.status == LinkState::Suspended || trust.is_some_and(LinkTrust::is_suspended);
    let state = match row.status {
        LinkState::Removed => ContactState::Removed,
        _ if suspended => ContactState::Suspended,
        _ => ContactState::Active,
    };
    let devices = match (state, trust.and_then(LinkTrust::accepted)) {
        (ContactState::Active, Some(set)) => set
            .entries
            .iter()
            .map(|e| ContactDeviceView {
                ed25519: e.ed25519,
                fingerprint: fingerprint(&e.ed25519),
                contact_capable: e.contact_capable(),
                confirmed: e.confirmed,
            })
            .collect(),
        _ => Vec::new(),
    };
    let own_pin = pin(own_space, &row.own_anchor);
    let peer_pin = pin(&row.peer_space, &row.peer_anchor);
    ContactView {
        peer_space_id: peer_string(&row.peer_space),
        petname: row.petname.clone(),
        presented_name: crate::pairing::contact::presented_name_for_display(&row.presented_name),
        state,
        level: row.level,
        favourite: row.favourite,
        blocked: row.blocked,
        generation: row.generation,
        last_used_ms: row.last_used_ms,
        safety_code: safety_code(&own_pin, &peer_pin),
        devices,
        needs_verification: state != ContactState::Removed && (trust.is_none() || unverified),
    }
}

// ---------------------------------------------------------------------------------------------
// The flag "needs verification"
// ---------------------------------------------------------------------------------------------

pub(crate) fn unverified_links(db: &Db<'_>) -> Result<BTreeSet<[u8; 16]>> {
    let raw = db.meta_get(UNVERIFIED_KEY)?.unwrap_or_default();
    let (chunks, _) = raw.as_chunks::<16>();
    Ok(chunks.iter().copied().collect())
}

pub(crate) fn set_unverified(db: &Db<'_>, peer: &[u8; 16], flagged: bool) -> Result<()> {
    let mut set = unverified_links(db)?;
    let changed = if flagged {
        set.insert(*peer)
    } else {
        set.remove(peer)
    };
    if changed {
        let bytes: Vec<u8> = set.iter().flatten().copied().collect();
        db.meta_set(UNVERIFIED_KEY, &bytes)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Writing a link
// ---------------------------------------------------------------------------------------------

/// Queues a record of the contacts for the person's other devices (an item state, like a pin).
pub(crate) fn queue_state(
    c: &Crypto,
    db: &Db<'_>,
    now: i64,
    statement: StateStatement,
) -> Result<()> {
    let out = OutgoingItemState::seal(statement, c.ring.current()?)?;
    let mut op = NewOp::new(OpKind::ItemState);
    op.event_id = Some(out.event_id.clone());
    op.payload = Some(out.envelope.clone());
    op.aux = Some(crate::ItemStateWire::wire_bytes(&out.statement)?);
    db.enqueue_op(&op, now)?;
    Ok(())
}

/// Queues again, for a device that has just joined, the signed statement of every link this device
/// holds (`contacts-v1.md` §5): a device paired **without history** reads the log only from its own
/// arrival on, and would otherwise start with no contact at all. The bytes are the ones already
/// signed (by this device or merged from a sibling): nothing is re-signed, nothing changes for the
/// devices that already know them (merging the same statement again is a no-op). A statement whose
/// author is no longer a member, or that cannot be read, is left out: the new device would refuse it.
/// Returns how many were queued. In the caller's transaction.
pub(crate) fn republish_links(c: &Crypto, db: &Db<'_>, a: &Active, now: i64) -> Result<usize> {
    let mut queued = 0;
    for row in db.contact_links(&a.lsk)? {
        let Some(bytes) = row.statement.as_deref() else {
            continue;
        };
        let Ok(statement) = LinkStatement::from_bytes(bytes) else {
            continue;
        };
        if statement.verify(&c.trust).is_err() {
            continue;
        }
        queue_state(c, db, now, StateStatement::Link(Box::new(statement)))?;
        queued += 1;
    }
    Ok(queued)
}

/// The record of a link as this device signs it (`contacts-v1.md` §5.1): the devices and the
/// confirmations come from what the link trusts.
fn record_of(
    row: &ContactLinkRow,
    trust: Option<&LinkTrust>,
    own_space: [u8; 16],
) -> Result<LinkRecord> {
    let set = trust.map(|t| match t {
        LinkTrust::Active(a) | LinkTrust::Suspended { a, .. } => a,
    });
    let (accepted_n, devices) = match set {
        Some(s) => (
            s.n,
            s.entries
                .iter()
                .map(|e| LinkDevice {
                    ed25519: e.ed25519,
                    confirmed: e.confirmed,
                })
                .collect::<Vec<_>>(),
        ),
        None => (0, Vec::new()),
    };
    if devices.len() > LINK_MAX_DEVICES {
        return Err(CoreError::Contact(ContactError::DeviceSetTooLarge));
    }
    Ok(LinkRecord {
        own_space,
        peer_space: row.peer_space,
        at_ms: row.at_ms,
        generation: row.generation,
        state: row.status,
        level: row.level,
        favourite: row.favourite,
        peer_anchor: row.peer_anchor,
        own_anchor: row.own_anchor,
        accepted_n,
        devices,
        petname: row.petname.clone(),
        presented_name: row.presented_name.clone(),
    })
}

/// Writes a link row and what it trusts, signs the record of it and queues it for the person's
/// other devices. Everything in the caller's transaction. The time of the record is
/// `max(now, the previous one + 1)`, so that a change always supersedes the one it follows in its
/// generation (`contacts-v1.md` §5).
///
/// `trust` of `None` stores no device set (a removed link, or a link not yet resolved here).
pub(crate) fn save_link(
    c: &Crypto,
    db: &Db<'_>,
    a: &Active,
    now: i64,
    mut row: ContactLinkRow,
    trust: Option<&LinkTrust>,
) -> Result<ContactLinkRow> {
    let previous = db
        .contact_link(&a.lsk, &row.peer_space)?
        .map_or(0, |r| r.at_ms);
    row.at_ms = u64::try_from(now)
        .unwrap_or(0)
        .max(previous.saturating_add(1));
    row.presented_name = cut_on_boundary(&row.presented_name, PRESENTED_NAME_MAX_BYTES).to_owned();
    let statement =
        LinkStatement::sign(&a.keys, record_of(&row, trust, c.trust.space_id_bytes())?)?;
    row.statement = Some(statement.to_bytes().to_vec());
    db.put_contact_link(&a.lsk, &row)?;
    match trust {
        Some(t) => db.put_link_trust(&row.peer_space, t)?,
        None => db.delete_link_trust(&row.peer_space)?,
    }
    queue_state(c, db, now, StateStatement::Link(Box::new(statement)))?;
    Ok(row)
}

/// Closes locally the requests of a contact that wait for the user (a removed contact cannot be
/// answered): each ends as a local refusal, which the ledger remembers (`contacts-v1.md` §7.3).
pub(crate) fn close_requests_of(db: &Db<'_>, peer: &[u8; 16], now: i64) -> Result<()> {
    let now = u64::try_from(now).unwrap_or(0);
    for req in db.contact_requests(None)? {
        if &req.peer_space == peer && !req.state.is_terminal() {
            db.answer_contact_request(&req.offer_id, RequestAnswer::Rejected, now)?;
        }
    }
    Ok(())
}

/// Marks withdrawn the offers sent to a contact that are still waiting (the relay does the same
/// when the link is removed, or the sender withdraws one by one before a re-pin), and records it
/// for the person's other devices (`contacts-v1.md` §8.5).
pub(crate) fn withdraw_local_offers(
    c: &Crypto,
    db: &Db<'_>,
    a: &Active,
    peer: &[u8; 16],
    now: i64,
) -> Result<()> {
    for o in db.outgoing_offers(&a.lsk, Some(peer))? {
        if !matches!(o.state, OfferState::Uploading | OfferState::Pending) {
            continue;
        }
        let at = u64::try_from(now)
            .unwrap_or(0)
            .max(o.at_ms.saturating_add(1));
        let record = OutgoingOfferRecord {
            own_space: c.trust.space_id_bytes(),
            peer_space: *peer,
            offer_id: o.offer_id,
            at_ms: at,
            created_at_ms: o.created_at_ms,
            state: OfferState::Withdrawn,
            n_files: u16::try_from(o.names.len()).unwrap_or(1),
            total_bytes: o.total_bytes,
            first_name: o.names.first().cloned().unwrap_or_default(),
        };
        // A record that cannot be signed (an offer outside the limits of §5.2) only costs the
        // other devices the news: the offer is withdrawn here and at the relay all the same.
        match OutgoingOffer::sign(&a.keys, record) {
            Ok(st) => {
                db.set_outgoing_offer_record(
                    &a.lsk,
                    &o.offer_id,
                    OfferState::Withdrawn,
                    at,
                    st.to_bytes(),
                )?;
                queue_state(c, db, now, StateStatement::OutgoingOffer(Box::new(st)))?;
            }
            Err(_) => {
                db.set_outgoing_offer_state(&o.offer_id, OfferState::Withdrawn, at)?;
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// The API
// ---------------------------------------------------------------------------------------------

pub(super) fn check_petname(petname: &str) -> Result<String> {
    let name = petname.trim();
    if name.is_empty() || name.len() > PETNAME_MAX_BYTES || name.chars().any(char::is_control) {
        return Err(CoreError::input(
            "invalid contact name (1 to 255 bytes, no control character)",
        ));
    }
    Ok(name.to_owned())
}

impl Engine {
    fn own_space_bytes(&self, a: &Active) -> Result<[u8; 16]> {
        crate::crypto::parse_uuid(&a.space_id, "space id")
    }

    /// The contacts, removed ones left out, ordered by name.
    pub fn list_contacts(&self) -> Result<Vec<ContactView>> {
        let a = self.require_contacts_local()?;
        let own = self.own_space_bytes(&a)?;
        let mut views = self.store.read(|db| {
            let flagged = unverified_links(db)?;
            let mut out = Vec::new();
            for row in db.contact_links(&a.lsk)? {
                if row.status == LinkState::Removed {
                    continue;
                }
                let trust = db.link_trust(&row.peer_space)?;
                out.push(view_of(
                    &row,
                    trust.as_ref(),
                    &own,
                    flagged.contains(&row.peer_space),
                ));
            }
            Ok(out)
        })?;
        views.sort_by(|x, y| {
            x.petname
                .to_lowercase()
                .cmp(&y.petname.to_lowercase())
                .then_with(|| x.peer_space_id.cmp(&y.peer_space_id))
        });
        Ok(views)
    }

    /// One contact, removed or not.
    pub fn contact(&self, peer: &str) -> Result<ContactView> {
        let a = self.require_contacts_local()?;
        let peer = peer_bytes(peer)?;
        let own = self.own_space_bytes(&a)?;
        self.store.read(|db| {
            let row = db
                .contact_link(&a.lsk, &peer)?
                .ok_or(CoreError::Contact(ContactError::ContactNotFound))?;
            let trust = db.link_trust(&peer)?;
            Ok(view_of(
                &row,
                trust.as_ref(),
                &own,
                unverified_links(db)?.contains(&peer),
            ))
        })
    }

    /// The contacts this device used last, most recent first (at most `limit`).
    pub fn recent_contacts(&self, limit: usize) -> Result<Vec<ContactView>> {
        let a = self.require_contacts_local()?;
        let own = self.own_space_bytes(&a)?;
        self.store.read(|db| {
            let flagged = unverified_links(db)?;
            let mut out = Vec::new();
            for row in db.recent_contact_links(&a.lsk, limit)? {
                let trust = db.link_trust(&row.peer_space)?;
                out.push(view_of(
                    &row,
                    trust.as_ref(),
                    &own,
                    flagged.contains(&row.peer_space),
                ));
            }
            Ok(out)
        })
    }

    /// Records that this device used the contact now (recents). Local only.
    pub fn touch_contact(&self, peer: &str) -> Result<()> {
        self.require_contacts_local()?;
        let peer = peer_bytes(peer)?;
        let now = u64::try_from(self.clock.now_ms()).unwrap_or(0);
        if self.store.tx(|db| db.set_contact_last_used(&peer, now))? {
            Ok(())
        } else {
            Err(CoreError::Contact(ContactError::ContactNotFound))
        }
    }

    /// Changes a live link (not a removed one) and shares the change with the person's other
    /// devices.
    fn edit_link(
        &self,
        peer: &str,
        edit: impl FnOnce(&mut ContactLinkRow, &mut Option<LinkTrust>) -> Result<()>,
    ) -> Result<ContactView> {
        self.require_contacts_local()?;
        let peer = peer_bytes(peer)?;
        let _g = self.serial(&self.contacts_lock);
        let now = self.clock.now_ms();
        let view = self.with_crypto(|c, db, a| {
            let mut row = db
                .contact_link(&a.lsk, &peer)?
                .filter(|r| r.status != LinkState::Removed)
                .ok_or(CoreError::Contact(ContactError::ContactNotFound))?;
            let mut trust = db.link_trust(&peer)?;
            edit(&mut row, &mut trust)?;
            let own = c.trust.space_id_bytes();
            let row = save_link(c, db, a, now, row, trust.as_ref())?;
            let flagged = unverified_links(db)?.contains(&peer);
            Ok(view_of(&row, trust.as_ref(), &own, flagged))
        })?;
        self.notify();
        Ok(view)
    }

    /// Renames a contact (what this person calls it; at most 255 bytes).
    pub fn rename_contact(&self, peer: &str, petname: &str) -> Result<ContactView> {
        let petname = check_petname(petname)?;
        self.edit_link(peer, |row, _| {
            row.petname = petname;
            Ok(())
        })
    }

    /// Marks or unmarks a contact as a favourite.
    pub fn set_favourite(&self, peer: &str, favourite: bool) -> Result<ContactView> {
        self.edit_link(peer, |row, _| {
            row.favourite = favourite;
            Ok(())
        })
    }

    /// The user confirms a new device of a contact ("Léa has a new device", `contacts-v1.md` §3.4):
    /// it can receive offers from now on. The confirmation belongs to the Ed25519 key **and** the
    /// X25519 key the statement listed. Refused (`contact_suspended`) while the link is suspended,
    /// and for a device the accepted set does not list.
    pub fn confirm_contact_device(&self, peer: &str, ed25519: &[u8]) -> Result<ContactView> {
        let ed: [u8; 32] = crate::crypto::to_array(ed25519, "device key")?;
        self.edit_link(peer, |row, trust| {
            let suspended = CoreError::Contact(ContactError::ContactSuspended);
            if row.status == LinkState::Suspended {
                return Err(suspended);
            }
            match trust {
                Some(LinkTrust::Active(set)) => {
                    if set.confirm(&ed) {
                        Ok(())
                    } else {
                        Err(CoreError::input("this device is not one of the contact's"))
                    }
                }
                Some(LinkTrust::Suspended { .. }) => Err(suspended),
                None => Err(CoreError::input(
                    "the devices of this contact are not known yet",
                )),
            }
        })
    }

    /// Removes a contact: the half of the link at the relay is removed (which withdraws the offers
    /// sent to it and refuses the ones it sent), the link is marked removed here and on the
    /// person's other devices, the requests it sent that still wait are closed, and the offers
    /// still waiting are withdrawn. A removed link comes back only through a new exchange
    /// (`contacts-v1.md` §5, §8.5). The relay is asked first: offline, nothing changes.
    pub fn remove_contact(&self, peer: &str) -> Result<()> {
        let a = self.require_contacts()?;
        let peer = peer_bytes(peer)?;
        self.remove_link(&a, &peer)
    }

    /// Blocks a contact: removes it and refuses any new exchange with that person (their anchor and
    /// their space) on this device. The flag is local and is set first, so that it holds even when the
    /// relay cannot be reached.
    pub fn block_contact(&self, peer: &str) -> Result<()> {
        let a = self.require_contacts()?;
        let peer = peer_bytes(peer)?;
        let flagged = self.store.tx(|db| db.set_contact_blocked(&peer, true))?;
        if !flagged {
            return Err(CoreError::Contact(ContactError::ContactNotFound));
        }
        self.notify();
        self.remove_link(&a, &peer)
    }

    /// Lifts the block of a contact: a new exchange is possible again.
    pub fn unblock_contact(&self, peer: &str) -> Result<()> {
        self.require_contacts_local()?;
        let peer = peer_bytes(peer)?;
        if self.store.tx(|db| db.set_contact_blocked(&peer, false))? {
            self.notify();
            Ok(())
        } else {
            Err(CoreError::Contact(ContactError::ContactNotFound))
        }
    }

    fn remove_link(&self, a: &Active, peer: &[u8; 16]) -> Result<()> {
        let _g = self.serial(&self.contacts_lock);
        let row = self
            .store
            .read(|db| db.contact_link(&a.lsk, peer))?
            .ok_or(CoreError::Contact(ContactError::ContactNotFound))?;
        // The relay first: a removal that did not reach it would leave the other person able to
        // deposit. It answers the same whether the link was there or not.
        self.authed(|| {
            self.transport.contact_put_link(
                &peer_string(peer),
                &ContactLinkRequest {
                    own_anchor: row.own_anchor,
                    peer_anchor: row.peer_anchor,
                    generation: u64::from(row.generation),
                    state: ContactLinkState::Removed,
                },
            )
        })
        .map_err(CoreError::from)?;
        let now = self.clock.now_ms();
        self.with_crypto(|c, db, a| {
            let Some(row) = db.contact_link(&a.lsk, peer)? else {
                return Ok(());
            };
            close_requests_of(db, peer, now)?;
            withdraw_local_offers(c, db, a, peer, now)?;
            set_unverified(db, peer, false)?;
            if row.status != LinkState::Removed {
                let mut removed = row;
                removed.status = LinkState::Removed;
                save_link(c, db, a, now, removed, None)?;
            }
            Ok(())
        })?;
        self.notify();
        Ok(())
    }

    /// The link between `own` and `peer` as the relay holds it (for the generation of a new
    /// exchange). `None` if the relay holds no half for that peer.
    pub(crate) fn relay_half(&self, peer: &[u8; 16]) -> Result<Option<u64>> {
        let halves = self
            .authed(|| self.transport.contact_links())
            .map_err(CoreError::from)?;
        let id = format_uuid(peer);
        Ok(halves
            .into_iter()
            .find(|h| h.peer_space_id.eq_ignore_ascii_case(&id))
            .map(|h| h.generation))
    }
}
