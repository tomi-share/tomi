//! Persistence of contacts and direct offers (`spec/contacts-v1.md` §5, §7; `docs/contacts-direct-sharing.md`
//! §14). Schema: [`MIGRATE_V5`](super::MIGRATE_V5). Persistence only: no network, no clock (the
//! caller passes `now_ms`), no decision. The pure rules live in [`crate::contacts`]; this module
//! stores what they return and keeps the states that change together in one atomic step.
//!
//! * **Sealed under the local key** (`LSK`, [`crate::LocalKey`]): the petname, the presented name and
//!   the own link statement of a link (which carries the petname); the names, sizes, count, total
//!   and suggested keep time of a received request (§7.1, AAD `tomi/offer/v1/aad/local-request`);
//!   the file names, the size of each file and the total of an offer being sent. Each record is
//!   bound to its row by its AAD, so it cannot be moved to another row. Every method that reads
//!   or writes such a field takes the key.
//! * **In the clear, accepted** (metadata, like the ids and dates of the items): space and offer
//!   ids (a request also keeps its link and the `item_id` this device chose at the claim), anchors
//!   and device keys (public), states, generations, dates, the level, the favourite and blocked
//!   flags, the blob ids of an offer being sent, the Ed25519 keys of its recipient devices, the
//!   envelope of a request (ciphertext sealed to this device), the device sets (public
//!   statements). Sizes and counts are **not** among them.
//! * **Atomicity**: a change of several statements (a request answered *and* its ledger entry, a
//!   device set replaced, an outgoing offer with its blobs) runs inside a `SAVEPOINT`, so it is
//!   all or nothing whether the caller is inside [`Store::tx`](super::Store::tx) or not.
//! * **Wiping**: [`Store::wipe_everything`](super::Store) erases every table, these included.

use std::collections::HashMap;

use rusqlite::{params, OptionalExtension};
use zeroize::Zeroizing;

use super::{corrupt, i, u, Db};
use crate::contacts::{
    AcceptedSet, DeviceSet, Ledger, LedgerEntry, LinkState, LinkTrust, OfferMessage, OfferPreview,
    OfferState, OfferText, OutcomeKind, VerificationLevel, DEVICE_SET_MAX_ENTRIES,
    LEDGER_RETENTION_MS, MAX_OFFER_FILES, MAX_RECIPIENT_DEVICES, PETNAME_MAX_BYTES,
    PRESENTED_NAME_MAX_BYTES, STATEMENT_WIRE_MAX,
};
use crate::crypto::{to_array, Reader, Writer};
use crate::error::{CoreError, Result};
use crate::local::{LocalKey, LocalUse};

/// `meta` key: the wire form of this person's own device set that this device last accepted.
const OWN_SET_KEY: &str = "contact_own_device_set";
/// `meta` key: the highest `n` of an own device set this device has used (8 bytes, big endian).
const OWN_N_KEY: &str = "contact_own_n";

/// Version byte of the sealed plaintexts below.
const SEALED_VERSION: u8 = 1;

fn array<const N: usize>(v: &[u8], what: &str) -> Result<[u8; N]> {
    to_array::<N>(v, what).map_err(|_| corrupt(what))
}

fn check_ms(v: u64, what: &str) -> Result<i64> {
    if v > crate::contacts::JSON_INT_MAX {
        return Err(CoreError::input(format!("{what}: above 2^53 - 1")));
    }
    Ok(i(v))
}

fn text_len(s: &str, max: usize, what: &str) -> Result<u16> {
    if s.len() > max {
        return Err(CoreError::input(format!("{what}: too long")));
    }
    u16::try_from(s.len()).map_err(|_| CoreError::input(format!("{what}: too long")))
}

fn read_text(r: &mut Reader<'_>, what: &str) -> Result<String> {
    let n = usize::from(r.u16().map_err(|_| corrupt(what))?);
    let bytes = r.take(n).map_err(|_| corrupt(what))?;
    String::from_utf8(bytes.to_vec()).map_err(|_| corrupt(what))
}

// ---------------------------------------------------------------------------
// Links
// ---------------------------------------------------------------------------

fn link_state_str(s: LinkState) -> &'static str {
    match s {
        LinkState::Active => "active",
        LinkState::Suspended => "suspended",
        LinkState::Removed => "removed",
    }
}

fn parse_link_state(s: &str) -> Result<LinkState> {
    match s {
        "active" => Ok(LinkState::Active),
        "suspended" => Ok(LinkState::Suspended),
        "removed" => Ok(LinkState::Removed),
        _ => Err(corrupt("link status")),
    }
}

/// One link, whatever its state. A removed link keeps its row (it stops an older statement from
/// reviving it, and holds the local `blocked` flag).
#[derive(Clone, PartialEq, Eq)]
pub struct ContactLinkRow {
    /// The other person's space.
    pub peer_space: [u8; 16],
    /// Pinned anchor of the other person (§3.1).
    pub peer_anchor: [u8; 32],
    /// This person's own anchor for the link.
    pub own_anchor: [u8; 32],
    /// What this person calls the contact (sealed at rest).
    pub petname: String,
    /// What the contact presented itself as (sealed at rest).
    pub presented_name: String,
    pub status: LinkState,
    /// Raised by every exchange (§5).
    pub generation: u32,
    pub at_ms: u64,
    pub level: Option<VerificationLevel>,
    pub favourite: bool,
    /// Local only: when this device last sent to the contact (recents).
    pub last_used_ms: Option<u64>,
    /// Local only: a new exchange with `peer_anchor` is refused.
    pub blocked: bool,
    /// This person's own signed link statement, as last built or merged (sealed at rest).
    pub statement: Option<Vec<u8>>,
}

// Never prints names or keys.
impl std::fmt::Debug for ContactLinkRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContactLinkRow")
            .field("status", &self.status)
            .field("generation", &self.generation)
            .field("blocked", &self.blocked)
            .finish_non_exhaustive()
    }
}

/// The columns of a link, in the order [`RawLink`] reads them.
macro_rules! link_cols {
    () => {
        "peer_space, peer_anchor, own_anchor, status, generation, at_ms, level, \
         favourite, last_used_ms, blocked, sealed"
    };
}

struct RawLink {
    peer_space: Vec<u8>,
    peer_anchor: Vec<u8>,
    own_anchor: Vec<u8>,
    status: String,
    generation: i64,
    at_ms: i64,
    level: i64,
    favourite: bool,
    last_used_ms: Option<i64>,
    blocked: bool,
    sealed: Vec<u8>,
}

impl RawLink {
    fn read(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            peer_space: r.get(0)?,
            peer_anchor: r.get(1)?,
            own_anchor: r.get(2)?,
            status: r.get(3)?,
            generation: r.get(4)?,
            at_ms: r.get(5)?,
            level: r.get(6)?,
            favourite: r.get(7)?,
            last_used_ms: r.get(8)?,
            blocked: r.get(9)?,
            sealed: r.get(10)?,
        })
    }

    fn open(self, lsk: &LocalKey) -> Result<ContactLinkRow> {
        let peer_space: [u8; 16] = array(&self.peer_space, "link peer space")?;
        let plain = lsk.open_for(LocalUse::Link, &peer_space, &self.sealed)?;
        let mut r = Reader::new(&plain);
        if r.u8().map_err(|_| corrupt("link record"))? != SEALED_VERSION {
            return Err(corrupt("link record version"));
        }
        let petname = read_text(&mut r, "link petname")?;
        let presented_name = read_text(&mut r, "link presented name")?;
        let n = usize::from(r.u16().map_err(|_| corrupt("link statement"))?);
        let statement = r.take(n).map_err(|_| corrupt("link statement"))?.to_vec();
        let level = u8::try_from(self.level)
            .ok()
            .and_then(|c| VerificationLevel::from_link_code(c).ok())
            .ok_or_else(|| corrupt("link level"))?;
        Ok(ContactLinkRow {
            peer_space,
            peer_anchor: array(&self.peer_anchor, "link peer anchor")?,
            own_anchor: array(&self.own_anchor, "link own anchor")?,
            petname,
            presented_name,
            status: parse_link_state(&self.status)?,
            generation: u32::try_from(self.generation).map_err(|_| corrupt("link generation"))?,
            at_ms: u(self.at_ms),
            level,
            favourite: self.favourite,
            last_used_ms: self.last_used_ms.map(u),
            blocked: self.blocked,
            statement: (!statement.is_empty()).then_some(statement),
        })
    }
}

fn seal_link(lsk: &LocalKey, row: &ContactLinkRow) -> Result<Vec<u8>> {
    let stmt = row.statement.as_deref().unwrap_or(&[]);
    if stmt.len() > STATEMENT_WIRE_MAX {
        return Err(CoreError::input("link statement: too long"));
    }
    let mut w = Writer::default();
    w.u8(SEALED_VERSION)
        .u16(text_len(&row.petname, PETNAME_MAX_BYTES, "petname")?)
        .bytes(row.petname.as_bytes())
        .u16(text_len(
            &row.presented_name,
            PRESENTED_NAME_MAX_BYTES,
            "presented name",
        )?)
        .bytes(row.presented_name.as_bytes())
        .u16(u16::try_from(stmt.len()).map_err(|_| CoreError::input("link statement"))?)
        .bytes(stmt);
    let plain = Zeroizing::new(w.finish());
    lsk.seal_for(LocalUse::Link, &row.peer_space, &plain)
}

// ---------------------------------------------------------------------------
// Requests (received offers)
// ---------------------------------------------------------------------------

/// Where a received offer stands on this device (`contacts-v1.md` §7.4, `api-v1.md` §4.15.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RequestState {
    /// Waiting for the user.
    Pending,
    /// Accepted by the user: this device holds the lease and imports the files.
    Claimed,
    /// Committed: the files are an ordinary item now.
    Accepted,
    /// Refused by the user.
    Refused,
    /// Refused by this device without asking (§6.7).
    RejectedLocal,
    /// Reached the relay's expiry without an answer.
    Expired,
}

impl RequestState {
    fn as_str(self) -> &'static str {
        match self {
            RequestState::Pending => "pending",
            RequestState::Claimed => "claimed",
            RequestState::Accepted => "accepted",
            RequestState::Refused => "refused",
            RequestState::RejectedLocal => "rejected_local",
            RequestState::Expired => "expired",
        }
    }

    fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "pending" => RequestState::Pending,
            "claimed" => RequestState::Claimed,
            "accepted" => RequestState::Accepted,
            "refused" => RequestState::Refused,
            "rejected_local" => RequestState::RejectedLocal,
            "expired" => RequestState::Expired,
            _ => return Err(corrupt("request state")),
        })
    }

    /// An answered request: nothing more can happen to it.
    pub fn is_terminal(self) -> bool {
        !matches!(self, RequestState::Pending | RequestState::Claimed)
    }
}

/// How a request ends (the ledger outcome of the same name, §7.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestAnswer {
    /// Committed after the import (only from [`RequestState::Claimed`]).
    Accepted,
    Refused,
    /// A local refusal (§6.7).
    Rejected,
}

impl RequestAnswer {
    fn outcome(self) -> OutcomeKind {
        match self {
            RequestAnswer::Accepted => OutcomeKind::Accepted,
            RequestAnswer::Refused => OutcomeKind::Refused,
            RequestAnswer::Rejected => OutcomeKind::Rejected,
        }
    }
}

/// The final state of a request whose offer the ledger records with `outcome`.
fn state_of_outcome(outcome: OutcomeKind) -> RequestState {
    match outcome {
        OutcomeKind::Accepted => RequestState::Accepted,
        OutcomeKind::Refused => RequestState::Refused,
        OutcomeKind::Expired => RequestState::Expired,
        OutcomeKind::Rejected => RequestState::RejectedLocal,
    }
}

/// An offer that passed every check of §6.7, to store as a pending request.
pub struct NewContactRequest<'a> {
    pub offer_id: [u8; 16],
    pub peer_space: [u8; 16],
    /// The device that signed the offer.
    pub sender_device: [u8; 32],
    pub sender_confirmed: bool,
    /// The sender's signed clock.
    pub created_at_ms: u64,
    pub received_at_ms: u64,
    /// When the relay drops the offer (7 days after the deposit).
    pub expires_at_ms: u64,
    /// The envelope as the relay holds it (ciphertext sealed to this device), to open again at
    /// acceptance.
    pub envelope: &'a [u8],
    /// Names, sizes, count, total, suggested keep time: stored sealed.
    pub preview: &'a OfferPreview,
}

/// An offer refused before its signature verified, to keep listed ([`Db::put_unattributed_refusal`]).
/// `peer_space` is the sender **the relay named** and says nothing the contact vouched for.
pub struct UnattributedRefusal<'a> {
    pub offer_id: [u8; 16],
    pub peer_space: [u8; 16],
    /// The relay's `created_at` of the offer (the sender's signed clock is not known).
    pub created_at_ms: u64,
    pub received_at_ms: u64,
    pub expires_at_ms: u64,
    /// The stable code of the refusal (`ContactError::code`).
    pub reason: &'a str,
}

/// A stored request. The sealed preview is read with
/// [`Db::contact_request_preview`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactRequestRow {
    pub offer_id: [u8; 16],
    pub peer_space: [u8; 16],
    pub sender_device: [u8; 32],
    pub sender_confirmed: bool,
    pub created_at_ms: u64,
    pub received_at_ms: u64,
    pub expires_at_ms: u64,
    pub state: RequestState,
    /// Dropped when the request is answered.
    pub envelope: Option<Vec<u8>>,
    /// Whether the sealed preview is still there (dropped when the request is answered).
    pub has_preview: bool,
    /// Lease of the claim, as the relay answered.
    pub lease_expires_at_ms: Option<u64>,
    /// The id this device chose for the new item at the claim; kept across a release so that a
    /// retry posts the same item (the relay's `POST /v1/items` is idempotent).
    pub item_id: Option<String>,
    pub answered_at_ms: Option<u64>,
    /// A stable code, never content: why this device refused the offer without asking
    /// (`offer_secret_refused`...), how the relay closed it (`withdrawn`), or, on a request that
    /// still waits, [`CLAIMED_ELSEWHERE`] (another device of the person holds the offer).
    pub reason: Option<String>,
    /// `false` for a refusal returned before the signature verified: it says nothing about the
    /// contact (`contacts-v1.md` §7.3), and the row is not in the ledger.
    pub attributed: bool,
}

/// The reasons of a request the relay closed (`close_contact_request_by_relay`): a word, never an answer.
pub const RELAY_CLOSED_REASONS: [&str; 5] = [
    "accepted_elsewhere",
    "refused_elsewhere",
    "withdrawn",
    "expired",
    "gone",
];

/// [`ContactRequestRow::reason`] of a request that another device of the person is accepting.
pub const CLAIMED_ELSEWHERE: &str = "claimed_elsewhere";

macro_rules! request_cols {
    () => {
        "offer_id, peer_space, sender_device, sender_confirmed, created_at_ms, \
         received_at_ms, expires_at_ms, state, envelope, \
         preview_sealed IS NOT NULL, lease_expires_at_ms, item_id, answered_at_ms, \
         reason, attributed"
    };
}

struct RawRequest {
    offer_id: Vec<u8>,
    peer_space: Vec<u8>,
    sender_device: Vec<u8>,
    sender_confirmed: bool,
    created_at_ms: i64,
    received_at_ms: i64,
    expires_at_ms: i64,
    state: String,
    envelope: Option<Vec<u8>>,
    has_preview: bool,
    lease_expires_at_ms: Option<i64>,
    item_id: Option<String>,
    answered_at_ms: Option<i64>,
    reason: Option<String>,
    attributed: bool,
}

impl RawRequest {
    fn read(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            offer_id: r.get(0)?,
            peer_space: r.get(1)?,
            sender_device: r.get(2)?,
            sender_confirmed: r.get(3)?,
            created_at_ms: r.get(4)?,
            received_at_ms: r.get(5)?,
            expires_at_ms: r.get(6)?,
            state: r.get(7)?,
            envelope: r.get(8)?,
            has_preview: r.get(9)?,
            lease_expires_at_ms: r.get(10)?,
            item_id: r.get(11)?,
            answered_at_ms: r.get(12)?,
            reason: r.get(13)?,
            attributed: r.get(14)?,
        })
    }

    fn into_row(self) -> Result<ContactRequestRow> {
        Ok(ContactRequestRow {
            offer_id: array(&self.offer_id, "request offer id")?,
            peer_space: array(&self.peer_space, "request peer space")?,
            sender_device: array(&self.sender_device, "request sender device")?,
            sender_confirmed: self.sender_confirmed,
            created_at_ms: u(self.created_at_ms),
            received_at_ms: u(self.received_at_ms),
            expires_at_ms: u(self.expires_at_ms),
            state: RequestState::parse(&self.state)?,
            envelope: self.envelope,
            has_preview: self.has_preview,
            lease_expires_at_ms: self.lease_expires_at_ms.map(u),
            item_id: self.item_id,
            answered_at_ms: self.answered_at_ms.map(u),
            reason: self.reason,
            attributed: self.attributed,
        })
    }
}

/// The layout of a sealed preview that carries the message of the offer after its files. A preview
/// sealed by an older build (`SEALED_VERSION`) has no message and still opens.
const PREVIEW_VERSION_MESSAGE: u8 = 2;
/// The layout of [`PREVIEW_VERSION_MESSAGE`], for a hidden offer (`contacts-v1.md` §7.6).
const PREVIEW_VERSION_HIDDEN: u8 = 3;

fn seal_preview(lsk: &LocalKey, offer_id: &[u8; 16], p: &OfferPreview) -> Result<Vec<u8>> {
    if p.names.len() != p.sizes.len() || p.names.len() != p.count || p.count > MAX_OFFER_FILES {
        return Err(CoreError::input("request preview: inconsistent counts"));
    }
    let mut w = Writer::default();
    w.u8(if p.hidden {
        PREVIEW_VERSION_HIDDEN
    } else {
        PREVIEW_VERSION_MESSAGE
    })
    .u8(u8::from(p.keep_secs.is_some()))
    .u64(p.keep_secs.unwrap_or(0))
    .u64(p.total_bytes)
    .u32(u32::try_from(p.count).map_err(|_| CoreError::input("request preview: count"))?);
    for (name, size) in p.names.iter().zip(&p.sizes) {
        w.u32(u32::try_from(name.len()).map_err(|_| CoreError::input("request preview: name"))?)
            .bytes(name.as_bytes())
            .u64(*size);
    }
    write_message(&mut w, &p.message, "request preview: message")?;
    let plain = Zeroizing::new(w.finish());
    lsk.seal_for(LocalUse::Request, offer_id, &plain)
}

/// A message in a sealed row: a flags byte (1 title, 2 text, 4 link, 8 text shown as Markdown,
/// 16 Markdown of the text), then each present part in that order: title, plain text, link,
/// Markdown.
fn write_message(w: &mut Writer, m: &OfferMessage, what: &str) -> Result<()> {
    let t = m.text.as_ref();
    w.u8(u8::from(m.title.is_some())
        | u8::from(t.is_some()) << 1
        | u8::from(m.url.is_some()) << 2
        | u8::from(t.is_some_and(|t| t.markdown_by_default)) << 3
        | u8::from(t.is_some_and(|t| t.markdown.is_some())) << 4);
    let parts = [
        m.title.as_ref(),
        t.map(|t| &t.plain),
        m.url.as_ref(),
        t.and_then(|t| t.markdown.as_ref()),
    ];
    for part in parts.into_iter().flatten() {
        w.u32(u32::try_from(part.len()).map_err(|_| CoreError::input(what))?)
            .bytes(part.as_bytes());
    }
    Ok(())
}

/// Reads what [`write_message`] wrote.
fn read_message(r: &mut Reader, what: &str) -> Result<OfferMessage> {
    let flags = r.u8().map_err(|_| corrupt(what))?;
    let mut part = |bit: u8| -> Result<Option<String>> {
        if flags & bit == 0 {
            return Ok(None);
        }
        let n = usize::try_from(r.u32().map_err(|_| corrupt(what))?).map_err(|_| corrupt(what))?;
        String::from_utf8(r.take(n).map_err(|_| corrupt(what))?.to_vec())
            .map(Some)
            .map_err(|_| corrupt(what))
    };
    let title = part(1)?;
    let plain = part(2)?;
    let url = part(4)?;
    let markdown = part(16)?;
    let markdown_by_default = flags & 8 != 0 && markdown.is_some();
    Ok(OfferMessage {
        title,
        text: plain.map(|plain| OfferText {
            plain,
            markdown,
            markdown_by_default,
        }),
        url,
    })
}

fn open_preview(
    lsk: &LocalKey,
    offer_id: &[u8; 16],
    sealed: &[u8],
    sender_confirmed: bool,
) -> Result<OfferPreview> {
    let plain = lsk.open_for(LocalUse::Request, offer_id, sealed)?;
    let bad = |_| corrupt("request preview");
    let mut r = Reader::new(&plain);
    let version = r.u8().map_err(bad)?;
    if ![
        SEALED_VERSION,
        PREVIEW_VERSION_MESSAGE,
        PREVIEW_VERSION_HIDDEN,
    ]
    .contains(&version)
    {
        return Err(corrupt("request preview version"));
    }
    let has_keep = r.u8().map_err(bad)? == 1;
    let keep = r.u64().map_err(bad)?;
    let total_bytes = r.u64().map_err(bad)?;
    let count = usize::try_from(r.u32().map_err(bad)?).map_err(|_| corrupt("request preview"))?;
    if count > MAX_OFFER_FILES {
        return Err(corrupt("request preview count"));
    }
    let (mut names, mut sizes) = (Vec::with_capacity(count), Vec::with_capacity(count));
    for _ in 0..count {
        let n = usize::try_from(r.u32().map_err(bad)?).map_err(|_| corrupt("request preview"))?;
        let name = String::from_utf8(r.take(n).map_err(bad)?.to_vec())
            .map_err(|_| corrupt("request preview name"))?;
        names.push(name);
        sizes.push(r.u64().map_err(bad)?);
    }
    let message = if version != SEALED_VERSION {
        read_message(&mut r, "request preview message")?
    } else {
        OfferMessage::default()
    };
    Ok(OfferPreview {
        hidden: version == PREVIEW_VERSION_HIDDEN,
        message,
        names,
        sizes,
        count,
        total_bytes,
        keep_secs: has_keep.then_some(keep),
        sender_confirmed,
    })
}

// ---------------------------------------------------------------------------
// Outgoing offers
// ---------------------------------------------------------------------------

fn offer_state_str(s: OfferState) -> &'static str {
    match s {
        OfferState::Uploading => "uploading",
        OfferState::Pending => "pending",
        OfferState::Accepted => "accepted",
        OfferState::NotAccepted => "not_accepted",
        OfferState::Withdrawn => "withdrawn",
        OfferState::Failed => "failed",
    }
}

fn parse_offer_state(s: &str) -> Result<OfferState> {
    Ok(match s {
        "uploading" => OfferState::Uploading,
        "pending" => OfferState::Pending,
        "accepted" => OfferState::Accepted,
        "not_accepted" => OfferState::NotAccepted,
        "withdrawn" => OfferState::Withdrawn,
        "failed" => OfferState::Failed,
        _ => return Err(corrupt("offer state")),
    })
}

/// One blob of an offer being sent, as uploaded to the recipient's inbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingBlob {
    pub blob_id: String,
    pub size: u64,
}

/// An offer this person sent (or is sending).
#[derive(Clone, PartialEq, Eq)]
pub struct OutgoingOfferRow {
    pub offer_id: [u8; 16],
    pub peer_space: [u8; 16],
    pub state: OfferState,
    pub created_at_ms: u64,
    /// Time of the last state change.
    pub at_ms: u64,
    pub expires_at_ms: u64,
    /// Ed25519 keys of the recipient devices the offer is sealed to.
    pub recipients: Vec<[u8; 32]>,
    /// The blobs of the files, one per name, in the order of the offer.
    pub blobs: Vec<OutgoingBlob>,
    /// The blob of the message (`contacts-v1.md` §6.6), after those of the files: its `size` is the
    /// plaintext size of the padded message. `None` for an offer of files alone, and for one known
    /// from another device's record.
    pub message_blob: Option<OutgoingBlob>,
    /// Sanitised file names, in the order of the offer (sealed at rest). Their number is the
    /// number of files.
    pub names: Vec<String>,
    pub total_bytes: u64,
    /// The title, text and link sent with the files (sealed at rest). Empty for an offer known from
    /// another device's record, which does not carry it, and **always for a hidden one**.
    pub message: OfferMessage,
    /// A hidden offer (`contacts-v1.md` §7.6), known on the device that made it. Its message is never
    /// kept here, and its file names only until it is posted or over (the manifest needs them).
    pub hidden: bool,
    /// The person cleared this offer from the list of this device ([`Db::dismiss_outgoing_offer`]):
    /// what is left is a tombstone (ids, state, times) that no merge, no sync and no list brings
    /// back, until the 30-day prune. Local to this device.
    pub dismissed: bool,
    /// Whether this device holds a staging record (keys/envelope or owner marker) for this offer,
    /// read from the already-opened sealed row without a second decryption.
    pub has_staging: bool,
    /// Whether this device's staging record still holds keys or an envelope (not just the empty
    /// owner marker).
    pub has_staging_payload: bool,
}

/// An offer another device of the person made, known from its record alone
/// ([`Db::put_outgoing_offer_summary`]).
#[derive(Clone, PartialEq, Eq)]
pub struct OutgoingSummary {
    pub offer_id: [u8; 16],
    pub peer_space: [u8; 16],
    pub state: OfferState,
    pub created_at_ms: u64,
    pub at_ms: u64,
    pub expires_at_ms: u64,
    pub n_files: u16,
    pub total_bytes: u64,
    pub first_name: String,
    /// The wire form of the record, kept to order the next one.
    pub record: Vec<u8>,
}

impl OutgoingOfferRow {
    /// Every blob of the offer at the relay: the files, then the message's. The index of a blob in
    /// this order is the index of its staging file and of its chunk AAD.
    pub fn all_blobs(&self) -> impl Iterator<Item = &OutgoingBlob> {
        self.blobs.iter().chain(&self.message_blob)
    }
}

// Never prints names or keys.
impl std::fmt::Debug for OutgoingOfferRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutgoingOfferRow")
            .field("state", &self.state)
            .field("files", &self.names.len())
            .field("total_bytes", &self.total_bytes)
            .finish_non_exhaustive()
    }
}

macro_rules! outgoing_cols {
    () => {
        "offer_id, peer_space, state, created_at_ms, at_ms, expires_at_ms, \
         recipients, names_sealed"
    };
}

/// Maps an optional state slice into 6 nullable SQL parameters for a static `IN (?2..?7)` query.
/// Returns `None` when `states` is `Some(&[])` (caller can return empty without querying).
fn offer_state_params(states: Option<&[OfferState]>) -> Option<[Option<&'static str>; 6]> {
    let mut out = [None; 6];
    let Some(states) = states else {
        return Some(out);
    };
    if states.is_empty() {
        return None;
    }
    let mut n = 0;
    for &s in states {
        let name = offer_state_str(s);
        if !out[..n].contains(&Some(name)) && n < out.len() {
            out[n] = Some(name);
            n += 1;
        }
    }
    Some(out)
}

/// The sealed part of an offer being sent: the file names, the size of each file (the size of the
/// blob of the same index) and the total.
struct OutgoingSecrets {
    names: Vec<String>,
    sizes: Vec<u64>,
    total_bytes: u64,
    message: OfferMessage,
    /// The plaintext size of the blob of the message, if the offer has one (its id is the last of
    /// the blob ids).
    message_size: Option<u64>,
    /// The wire form of the last record of this offer that was merged (`contacts-v1.md` §5.2):
    /// records converge by `(at_ms, wire bytes)`, so the bytes of the one that won are kept.
    record: Option<Vec<u8>>,
    /// What the upload needs until the offer is posted ([`OutgoingStaging`]).
    staging: Option<OutgoingStaging>,
    /// The offer was dismissed on this device (a tombstone: no name, no size, no key, no record).
    dismissed: bool,
    /// A hidden offer ([`OutgoingOfferRow::hidden`]).
    hidden: bool,
}

impl OutgoingSecrets {
    /// Once nothing of a hidden offer is left to send, its file names are forgotten (the number and the
    /// sizes stay).
    fn forget_hidden_names(&mut self) {
        let done = self
            .staging
            .as_ref()
            .is_none_or(|s| s.files.is_empty() && s.message.is_none() && s.envelope.is_none());
        if self.hidden && done {
            self.names.iter_mut().for_each(|n| {
                zeroize::Zeroize::zeroize(n);
            });
        }
    }
}

/// The file key and nonce prefix one staged file of an offer was encrypted with (`FK` and the STREAM
/// prefix of `contacts-v1.md` §6.6). Sealed at rest like the names; never printed.
#[derive(Clone, PartialEq, Eq)]
pub struct StagedKey {
    pub key: Zeroizing<[u8; 32]>,
    pub nonce_prefix: [u8; 19],
}

/// What an offer being uploaded keeps, sealed with its names, so that the upload resumes after a
/// restart: the suggestion to keep the files, the key of each staged file (the encrypted copy
/// itself is in the `outbox/` folder), and the envelope once it is built (so that a post whose
/// answer was lost is repeated **byte for byte**: the relay's idempotence compares the hash of the
/// envelope). Dropped when the offer is posted or ends.
#[derive(Clone, PartialEq, Eq)]
pub struct OutgoingStaging {
    pub keep_secs: Option<u64>,
    pub files: Vec<StagedKey>,
    /// The key of the staged blob of the message (`contacts-v1.md` §6.6), if the offer has one.
    pub message: Option<StagedKey>,
    pub envelope: Option<Vec<u8>>,
}

impl OutgoingStaging {
    /// No key, no envelope: what an offer keeps once it is posted or over, to say that **this device
    /// made it** (a row built from another device's record has no staging at all).
    pub fn owner_marker() -> Self {
        Self {
            keep_secs: None,
            files: Vec::new(),
            message: None,
            envelope: None,
        }
    }
}

impl std::fmt::Debug for OutgoingStaging {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutgoingStaging")
            .field("files", &self.files.len())
            .field("has_message", &self.message.is_some())
            .field("has_envelope", &self.envelope.is_some())
            .finish_non_exhaustive()
    }
}

/// Section tags after the sizes of the sealed plaintext of an outgoing offer.
const SEC_RECORD: u8 = 1;
const SEC_STAGING: u8 = 2;
/// The offer was dismissed on this device; no payload. It lives in the sealed part so that the
/// table keeps its columns (an existing v5 database opens as it is: no marker, not dismissed).
const SEC_DISMISSED: u8 = 3;
/// The message of the offer ([`write_message`]).
const SEC_MESSAGE: u8 = 4;
/// The plaintext size of the blob of the message (u64).
const SEC_MESSAGE_BLOB: u8 = 5;
/// The key and nonce prefix of the staged blob of the message; only after [`SEC_STAGING`].
const SEC_STAGED_MESSAGE: u8 = 6;
/// The offer is a hidden one; no payload.
const SEC_HIDDEN: u8 = 7;

fn seal_outgoing(lsk: &LocalKey, offer_id: &[u8; 16], s: &OutgoingSecrets) -> Result<Vec<u8>> {
    let mut w = Writer::default();
    w.u8(SEALED_VERSION)
        .u64(s.total_bytes)
        .u32(u32::try_from(s.names.len()).map_err(|_| CoreError::input("offer names"))?);
    for (n, size) in s.names.iter().zip(&s.sizes) {
        w.u32(u32::try_from(n.len()).map_err(|_| CoreError::input("offer name"))?)
            .bytes(n.as_bytes())
            .u64(*size);
    }
    if let Some(record) = &s.record {
        w.u8(SEC_RECORD)
            .u16(u16::try_from(record.len()).map_err(|_| CoreError::input("offer record"))?)
            .bytes(record);
    }
    if let Some(st) = &s.staging {
        w.u8(SEC_STAGING);
        match st.keep_secs {
            Some(k) => w.u8(1).u64(k),
            None => w.u8(0).u64(0),
        };
        w.u8(u8::try_from(st.files.len()).map_err(|_| CoreError::input("offer staging"))?);
        for f in &st.files {
            w.bytes(&*f.key).bytes(&f.nonce_prefix);
        }
        match &st.envelope {
            Some(e) => w
                .u8(1)
                .u16(u16::try_from(e.len()).map_err(|_| CoreError::input("offer envelope"))?)
                .bytes(e),
            None => w.u8(0),
        };
        if let Some(m) = &st.message {
            w.u8(SEC_STAGED_MESSAGE)
                .bytes(&*m.key)
                .bytes(&m.nonce_prefix);
        }
    }
    if s.dismissed {
        w.u8(SEC_DISMISSED);
    }
    if s.hidden {
        w.u8(SEC_HIDDEN);
    }
    let m = &s.message;
    if !m.is_empty() {
        w.u8(SEC_MESSAGE);
        write_message(&mut w, m, "offer message")?;
    }
    if let Some(size) = s.message_size {
        w.u8(SEC_MESSAGE_BLOB).u64(size);
    }
    let plain = Zeroizing::new(w.finish());
    lsk.seal_for(LocalUse::OutgoingOffer, offer_id, &plain)
}

fn open_outgoing_secrets(
    lsk: &LocalKey,
    offer_id: &[u8; 16],
    sealed: &[u8],
) -> Result<OutgoingSecrets> {
    let plain = lsk.open_for(LocalUse::OutgoingOffer, offer_id, sealed)?;
    let bad = |_| corrupt("offer names");
    let mut r = Reader::new(&plain);
    if r.u8().map_err(bad)? != SEALED_VERSION {
        return Err(corrupt("offer names version"));
    }
    let total_bytes = r.u64().map_err(bad)?;
    let count = usize::try_from(r.u32().map_err(bad)?).map_err(|_| corrupt("offer names"))?;
    if count > MAX_OFFER_FILES {
        return Err(corrupt("offer names count"));
    }
    let (mut names, mut sizes) = (Vec::with_capacity(count), Vec::with_capacity(count));
    for _ in 0..count {
        let n = usize::try_from(r.u32().map_err(bad)?).map_err(|_| corrupt("offer names"))?;
        names.push(
            String::from_utf8(r.take(n).map_err(bad)?.to_vec())
                .map_err(|_| corrupt("offer name"))?,
        );
        sizes.push(r.u64().map_err(bad)?);
    }
    // Optional sections, each at most once (absent in what an earlier build wrote).
    let (mut record, mut staging, mut dismissed, mut hidden) = (None, None, false, false);
    let mut message: Option<OfferMessage> = None;
    let mut message_size: Option<u64> = None;
    while r.remaining() > 0 {
        match r.u8().map_err(bad)? {
            SEC_RECORD if record.is_none() => {
                let n = usize::from(r.u16().map_err(bad)?);
                record = Some(r.take(n).map_err(bad)?.to_vec());
            }
            SEC_STAGING if staging.is_none() => {
                let has_keep = r.u8().map_err(bad)? == 1;
                let keep = r.u64().map_err(bad)?;
                let n = usize::from(r.u8().map_err(bad)?);
                if n > MAX_OFFER_FILES {
                    return Err(corrupt("offer staging count"));
                }
                let mut files = Vec::with_capacity(n);
                for _ in 0..n {
                    let key: [u8; 32] = array(r.take(32).map_err(bad)?, "offer file key")?;
                    let nonce_prefix: [u8; 19] =
                        array(r.take(19).map_err(bad)?, "offer nonce prefix")?;
                    files.push(StagedKey {
                        key: Zeroizing::new(key),
                        nonce_prefix,
                    });
                }
                let envelope = if r.u8().map_err(bad)? == 1 {
                    let n = usize::from(r.u16().map_err(bad)?);
                    Some(r.take(n).map_err(bad)?.to_vec())
                } else {
                    None
                };
                staging = Some(OutgoingStaging {
                    keep_secs: has_keep.then_some(keep),
                    files,
                    message: None,
                    envelope,
                });
            }
            SEC_STAGED_MESSAGE => match staging.as_mut() {
                Some(st) if st.message.is_none() => {
                    let key: [u8; 32] = array(r.take(32).map_err(bad)?, "offer message key")?;
                    let nonce_prefix: [u8; 19] =
                        array(r.take(19).map_err(bad)?, "offer nonce prefix")?;
                    st.message = Some(StagedKey {
                        key: Zeroizing::new(key),
                        nonce_prefix,
                    });
                }
                _ => return Err(corrupt("offer sealed section")),
            },
            SEC_MESSAGE_BLOB if message_size.is_none() => {
                message_size = Some(r.u64().map_err(bad)?);
            }
            SEC_DISMISSED if !dismissed => dismissed = true,
            SEC_HIDDEN if !hidden => hidden = true,
            SEC_MESSAGE if message.is_none() => {
                message = Some(read_message(&mut r, "offer message")?);
            }
            _ => return Err(corrupt("offer sealed section")),
        }
    }
    Ok(OutgoingSecrets {
        names,
        sizes,
        total_bytes,
        message: message.unwrap_or_default(),
        message_size,
        record,
        staging,
        dismissed,
        hidden,
    })
}

struct RawOutgoing {
    offer_id: Vec<u8>,
    peer_space: Vec<u8>,
    state: String,
    created_at_ms: i64,
    at_ms: i64,
    expires_at_ms: i64,
    recipients: Vec<u8>,
    names_sealed: Vec<u8>,
}

impl RawOutgoing {
    fn read(r: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            offer_id: r.get(0)?,
            peer_space: r.get(1)?,
            state: r.get(2)?,
            created_at_ms: r.get(3)?,
            at_ms: r.get(4)?,
            expires_at_ms: r.get(5)?,
            recipients: r.get(6)?,
            names_sealed: r.get(7)?,
        })
    }
}

// ---------------------------------------------------------------------------
// The operations
// ---------------------------------------------------------------------------

impl Db<'_> {
    /// Runs `f` all or nothing, inside or outside a transaction (a `SAVEPOINT`).
    fn atomic<R>(&self, f: impl FnOnce() -> Result<R>) -> Result<R> {
        self.conn.execute_batch("SAVEPOINT contacts_atomic")?;
        match f() {
            Ok(v) => match self.conn.execute_batch("RELEASE contacts_atomic") {
                Ok(()) => Ok(v),
                Err(e) => {
                    // The outermost release is the commit: if it fails, the savepoint (and the
                    // transaction it opened) must not stay open on the connection.
                    let _ = self
                        .conn
                        .execute_batch("ROLLBACK TO contacts_atomic; RELEASE contacts_atomic");
                    Err(e.into())
                }
            },
            Err(e) => {
                let _ = self
                    .conn
                    .execute_batch("ROLLBACK TO contacts_atomic; RELEASE contacts_atomic");
                Err(e)
            }
        }
    }

    // --- links ----------------------------------------------------------------

    /// Inserts or replaces a link, keeping its device sets. On a replace the two local-only
    /// fields, `last_used_ms` and `blocked`, are **not** overwritten (they have their own setters:
    /// [`set_contact_last_used`](Self::set_contact_last_used),
    /// [`set_contact_blocked`](Self::set_contact_blocked)); on an insert they take the row's values.
    pub fn put_contact_link(&self, lsk: &LocalKey, row: &ContactLinkRow) -> Result<()> {
        let sealed = seal_link(lsk, row)?;
        self.conn.execute(
            "INSERT INTO contact_links (peer_space, peer_anchor, own_anchor, status, generation,
               at_ms, level, favourite, last_used_ms, blocked, sealed)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)
             ON CONFLICT(peer_space) DO UPDATE SET
               peer_anchor = excluded.peer_anchor, own_anchor = excluded.own_anchor,
               status = excluded.status, generation = excluded.generation,
               at_ms = excluded.at_ms, level = excluded.level, favourite = excluded.favourite,
               sealed = excluded.sealed",
            params![
                row.peer_space.as_slice(),
                row.peer_anchor.as_slice(),
                row.own_anchor.as_slice(),
                link_state_str(row.status),
                i64::from(row.generation),
                check_ms(row.at_ms, "link at_ms")?,
                i64::from(row.level.map_or(0, VerificationLevel::link_code)),
                row.favourite,
                row.last_used_ms
                    .map(|v| check_ms(v, "link last_used_ms"))
                    .transpose()?,
                row.blocked,
                sealed,
            ],
        )?;
        Ok(())
    }

    pub fn contact_link(
        &self,
        lsk: &LocalKey,
        peer_space: &[u8; 16],
    ) -> Result<Option<ContactLinkRow>> {
        let mut st = self.conn.prepare_cached(concat!(
            "SELECT ",
            link_cols!(),
            " FROM contact_links WHERE peer_space = ?1"
        ))?;
        st.query_row([peer_space.as_slice()], RawLink::read)
            .optional()?
            .map(|raw| raw.open(lsk))
            .transpose()
    }

    /// Every link, whatever its state, ordered by peer space.
    pub fn contact_links(&self, lsk: &LocalKey) -> Result<Vec<ContactLinkRow>> {
        let mut st = self.conn.prepare_cached(concat!(
            "SELECT ",
            link_cols!(),
            " FROM contact_links ORDER BY peer_space"
        ))?;
        Self::collect_links(&mut st, params![], lsk)
    }

    /// Non-removed links (`status != 'removed'`), ordered by peer space.
    pub fn live_contact_links(&self, lsk: &LocalKey) -> Result<Vec<ContactLinkRow>> {
        let mut st = self.conn.prepare_cached(concat!(
            "SELECT ",
            link_cols!(),
            " FROM contact_links WHERE status != 'removed' ORDER BY peer_space"
        ))?;
        Self::collect_links(&mut st, params![], lsk)
    }

    /// The active links used before, most recent first (at most `limit`).
    pub fn recent_contact_links(
        &self,
        lsk: &LocalKey,
        limit: usize,
    ) -> Result<Vec<ContactLinkRow>> {
        let mut st = self.conn.prepare_cached(concat!(
            "SELECT ",
            link_cols!(),
            " FROM contact_links WHERE status = 'active' AND last_used_ms IS NOT NULL \
             ORDER BY last_used_ms DESC, peer_space LIMIT ?1"
        ))?;
        Self::collect_links(
            &mut st,
            params![i64::try_from(limit).unwrap_or(i64::MAX)],
            lsk,
        )
    }

    fn collect_links(
        st: &mut rusqlite::CachedStatement<'_>,
        args: impl rusqlite::Params,
        lsk: &LocalKey,
    ) -> Result<Vec<ContactLinkRow>> {
        let raws: Vec<RawLink> = st
            .query_map(args, RawLink::read)?
            .collect::<std::result::Result<_, _>>()?;
        raws.into_iter().map(|r| r.open(lsk)).collect()
    }

    /// Zero-crypto check: whether any non-removed contact link has no stored device set yet.
    pub(crate) fn has_untrusted_live_contact_link(&self) -> Result<bool> {
        let mut st = self.conn.prepare_cached(
            "SELECT EXISTS(
               SELECT 1 FROM contact_links l
               WHERE l.status != 'removed'
                 AND NOT EXISTS (SELECT 1 FROM contact_devices d WHERE d.peer_space = l.peer_space)
             )",
        )?;
        Ok(st.query_row([], |r| r.get::<_, bool>(0))?)
    }

    /// Zero-crypto check: whether `peer_space` has a non-removed link row.
    pub(crate) fn is_live_contact_link(&self, peer_space: &[u8; 16]) -> Result<bool> {
        let mut st = self.conn.prepare_cached(
            "SELECT 1 FROM contact_links WHERE peer_space = ?1 AND status != 'removed'",
        )?;
        Ok(st
            .query_row([peer_space.as_slice()], |_| Ok(()))
            .optional()?
            .is_some())
    }

    /// Deletes a link and its device sets. (A removed link normally stays: see the type.)
    pub fn delete_contact_link(&self, peer_space: &[u8; 16]) -> Result<bool> {
        Ok(self.conn.execute(
            "DELETE FROM contact_links WHERE peer_space = ?1",
            [peer_space.as_slice()],
        )? > 0)
    }

    /// Records that this device used the link at `at_ms` (never goes back). `false` if there is
    /// no such link.
    pub fn set_contact_last_used(&self, peer_space: &[u8; 16], at_ms: u64) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE contact_links SET last_used_ms = MAX(COALESCE(last_used_ms, 0), ?2)
             WHERE peer_space = ?1",
            params![peer_space.as_slice(), check_ms(at_ms, "last_used_ms")?],
        )? > 0)
    }

    /// Sets the local flag that makes a new exchange with the anchor of this link refuse (block =
    /// remove + this flag). `false` if there is no such link.
    pub fn set_contact_blocked(&self, peer_space: &[u8; 16], blocked: bool) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE contact_links SET blocked = ?2 WHERE peer_space = ?1",
            params![peer_space.as_slice(), blocked],
        )? > 0)
    }

    /// Whether a link holding `anchor` is blocked: a new exchange with this anchor is refused.
    pub fn contact_anchor_blocked(&self, anchor: &[u8; 32]) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM contact_links WHERE peer_anchor = ?1 AND blocked = 1",
                [anchor.as_slice()],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    // --- device sets of a link ------------------------------------------------

    /// Replaces what the link trusts for the other person's devices: one accepted set, or both
    /// branches of a fork. The link row must exist. All or nothing.
    pub fn put_link_trust(&self, peer_space: &[u8; 16], trust: &LinkTrust) -> Result<()> {
        self.atomic(|| {
            self.delete_link_trust(peer_space)?;
            match trust {
                LinkTrust::Active(set) => self.insert_branch(peer_space, "a", set),
                LinkTrust::Suspended { a, b } => {
                    self.insert_branch(peer_space, "a", a)?;
                    self.insert_branch(peer_space, "b", b)
                }
            }
        })
    }

    fn insert_branch(&self, peer_space: &[u8; 16], branch: &str, set: &AcceptedSet) -> Result<()> {
        if set.entries.len() > DEVICE_SET_MAX_ENTRIES as usize {
            return Err(CoreError::input("device set: too many entries"));
        }
        let confirmed: Vec<u8> = set
            .entries
            .iter()
            .filter(|e| e.confirmed)
            .flat_map(|e| e.ed25519)
            .collect();
        self.conn.execute(
            "INSERT INTO contact_devices (peer_space, branch, n, wire, confirmed)
             VALUES (?1,?2,?3,?4,?5)",
            params![
                peer_space.as_slice(),
                branch,
                check_ms(set.n, "device set n")?,
                set.to_bytes(),
                confirmed
            ],
        )?;
        Ok(())
    }

    /// What the link trusts for the other person's devices; `None` if nothing is stored. Every
    /// stored statement is read and its signature verified again.
    pub fn link_trust(&self, peer_space: &[u8; 16]) -> Result<Option<LinkTrust>> {
        let rows: Vec<(String, i64, Vec<u8>, Vec<u8>)> = {
            let mut st = self.conn.prepare_cached(
                "SELECT branch, n, wire, confirmed FROM contact_devices
                 WHERE peer_space = ?1 ORDER BY branch",
            )?;
            let rows = st.query_map([peer_space.as_slice()], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        // Branch 'a' is always there; a lone 'b' is not a state this module writes.
        if rows.first().is_some_and(|r| r.0 != "a") {
            return Err(corrupt("device set branches"));
        }
        let mut sets = Vec::with_capacity(rows.len());
        for (_, n, wire, confirmed) in &rows {
            let (chunks, rest) = confirmed.as_chunks::<32>();
            if !rest.is_empty() || chunks.len() > DEVICE_SET_MAX_ENTRIES as usize {
                return Err(corrupt("confirmed devices"));
            }
            // The confirmations an older build stored are no longer read: every device is trusted.
            let set = AcceptedSet::from_wire(wire).map_err(|_| corrupt("device set"))?;
            if i(set.n) != *n {
                return Err(corrupt("device set n"));
            }
            sets.push(set);
        }
        let mut it = sets.into_iter();
        Ok(match (it.next(), it.next()) {
            (None, _) => None,
            (Some(a), None) => Some(LinkTrust::Active(a)),
            (Some(a), Some(b)) => Some(LinkTrust::Suspended { a, b }),
        })
    }

    pub fn delete_link_trust(&self, peer_space: &[u8; 16]) -> Result<()> {
        self.conn.execute(
            "DELETE FROM contact_devices WHERE peer_space = ?1",
            [peer_space.as_slice()],
        )?;
        Ok(())
    }

    // --- this person's own device set -------------------------------------------

    /// The own device set this device last accepted (the statement the contacts are shown), and
    /// raises the stored own `n` to its `n`. A set with a lower `n` than the one stored is refused.
    pub fn set_own_contact_device_set(&self, set: &DeviceSet) -> Result<()> {
        self.atomic(|| {
            if set.n < self.own_contact_n()? {
                return Err(CoreError::input("own device set: n goes back"));
            }
            self.meta_set(OWN_SET_KEY, set.to_bytes())?;
            self.set_own_contact_n(set.n)
        })
    }

    /// The own device set stored by [`set_own_contact_device_set`](Self::set_own_contact_device_set),
    /// read and verified again.
    pub fn own_contact_device_set(&self) -> Result<Option<DeviceSet>> {
        self.meta_get(OWN_SET_KEY)?
            .map(|wire| {
                let s = DeviceSet::from_bytes(&wire).map_err(|_| corrupt("own device set"))?;
                s.verify_signature()
                    .map_err(|_| corrupt("own device set"))?;
                Ok(s)
            })
            .transpose()
    }

    /// Raises the highest own `n` this device has used (it never goes back: a statement is never
    /// issued twice with the same `n`).
    pub fn set_own_contact_n(&self, n: u64) -> Result<()> {
        let n = check_ms(n, "own n")?;
        if n > i(self.own_contact_n()?) {
            self.meta_set(OWN_N_KEY, &n.to_be_bytes())?;
        }
        Ok(())
    }

    /// The highest own `n` used; `0` if none.
    pub fn own_contact_n(&self) -> Result<u64> {
        match self.meta_get(OWN_N_KEY)? {
            None => Ok(0),
            Some(v) => Ok(u64::from_be_bytes(array::<8>(&v, "own n")?)),
        }
    }

    // --- ledger ---------------------------------------------------------------

    /// Records what happened to an offer on a link. A second entry for the same offer replaces
    /// the first only if it supersedes it (`Ledger::record`). Returns whether the table changed.
    pub fn contact_ledger_record(
        &self,
        peer_space: &[u8; 16],
        entry: &LedgerEntry,
    ) -> Result<bool> {
        let at = check_ms(entry.at_ms, "ledger at_ms")?;
        let mut ledger = Ledger::new();
        if let Some(known) = self.contact_ledger_get(peer_space, &entry.offer_id)? {
            ledger.record(known);
        }
        if !ledger.record(*entry) {
            return Ok(false);
        }
        self.conn.execute(
            "INSERT INTO contact_ledger (peer_space, offer_id, outcome, at_ms) VALUES (?1,?2,?3,?4)
             ON CONFLICT(peer_space, offer_id) DO UPDATE SET
               outcome = excluded.outcome, at_ms = excluded.at_ms",
            params![
                peer_space.as_slice(),
                entry.offer_id.as_slice(),
                i64::from(entry.outcome.code()),
                at
            ],
        )?;
        Ok(true)
    }

    /// The entry of an offer on a link, whatever its age (until it is purged).
    pub fn contact_ledger_get(
        &self,
        peer_space: &[u8; 16],
        offer_id: &[u8; 16],
    ) -> Result<Option<LedgerEntry>> {
        self.conn
            .query_row(
                "SELECT outcome, at_ms FROM contact_ledger WHERE peer_space = ?1 AND offer_id = ?2",
                params![peer_space.as_slice(), offer_id.as_slice()],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?
            .map(|(outcome, at)| {
                Ok(LedgerEntry {
                    offer_id: *offer_id,
                    outcome: u8::try_from(outcome)
                        .map_err(|_| corrupt("ledger outcome"))
                        .and_then(|c| {
                            OutcomeKind::from_code(c).map_err(|_| corrupt("ledger outcome"))
                        })?,
                    at_ms: u(at),
                })
            })
            .transpose()
    }

    /// Whether the offer was answered within the retention (`offer_replayed`, §7.3).
    pub fn contact_ledger_contains(
        &self,
        peer_space: &[u8; 16],
        offer_id: &[u8; 16],
        now_ms: u64,
    ) -> Result<bool> {
        Ok(self
            .contact_ledger_get(peer_space, offer_id)?
            .is_some_and(|e| Ledger::from_entries([e]).contains(offer_id, now_ms)))
    }

    /// The ledger of a link, ordered by time.
    pub fn contact_ledger_entries(&self, peer_space: &[u8; 16]) -> Result<Vec<LedgerEntry>> {
        let rows: Vec<(Vec<u8>, i64, i64)> = {
            let mut st = self.conn.prepare(
                "SELECT offer_id, outcome, at_ms FROM contact_ledger WHERE peer_space = ?1
                 ORDER BY at_ms, offer_id",
            )?;
            let rows = st.query_map([peer_space.as_slice()], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        rows.into_iter()
            .map(|(id, outcome, at)| {
                Ok(LedgerEntry {
                    offer_id: array(&id, "ledger offer id")?,
                    outcome: u8::try_from(outcome)
                        .map_err(|_| corrupt("ledger outcome"))
                        .and_then(|c| {
                            OutcomeKind::from_code(c).map_err(|_| corrupt("ledger outcome"))
                        })?,
                    at_ms: u(at),
                })
            })
            .collect()
    }

    /// Forgets the entries older than the retention of 30 days (§7.3). Returns how many.
    pub fn purge_contact_ledger(&self, now_ms: u64) -> Result<usize> {
        let before = i(now_ms.saturating_sub(LEDGER_RETENTION_MS));
        Ok(self
            .conn
            .execute("DELETE FROM contact_ledger WHERE at_ms < ?1", [before])?)
    }

    // --- requests ---------------------------------------------------------------

    /// Stores a verified offer as a `pending` request, its preview sealed under the local key.
    /// `false` (nothing written) if a request with this offer id is already there.
    pub fn put_contact_request(&self, lsk: &LocalKey, req: &NewContactRequest<'_>) -> Result<bool> {
        let preview = seal_preview(lsk, &req.offer_id, req.preview)?;
        let changed = self.conn.execute(
            "INSERT INTO contact_requests (offer_id, peer_space, sender_device, sender_confirmed,
               created_at_ms, received_at_ms, expires_at_ms, state, envelope, preview_sealed)
             VALUES (?1,?2,?3,?4,?5,?6,?7,'pending',?8,?9)
             ON CONFLICT(offer_id) DO NOTHING",
            params![
                req.offer_id.as_slice(),
                req.peer_space.as_slice(),
                req.sender_device.as_slice(),
                req.sender_confirmed,
                check_ms(req.created_at_ms, "request created_at_ms")?,
                check_ms(req.received_at_ms, "request received_at_ms")?,
                check_ms(req.expires_at_ms, "request expires_at_ms")?,
                req.envelope,
                preview
            ],
        )?;
        Ok(changed > 0)
    }

    /// Keeps, as a refused request, an offer whose refusal was returned **before its signature
    /// verified** (`contacts-v1.md` §6.7, §7.3): the relay, or anybody able to deposit, can produce
    /// it, so it is not attributed to the contact, never enters the ledger and holds neither an
    /// envelope nor a preview. `false` (nothing written) if a request with this offer id is there.
    pub fn put_unattributed_refusal(&self, r: &UnattributedRefusal<'_>) -> Result<bool> {
        let received = check_ms(r.received_at_ms, "request received_at_ms")?;
        let changed = self.conn.execute(
            "INSERT INTO contact_requests (offer_id, peer_space, sender_device, sender_confirmed,
               created_at_ms, received_at_ms, expires_at_ms, state, answered_at_ms, reason,
               attributed)
             VALUES (?1,?2,?3,0,?4,?5,?6,'rejected_local',?5,?7,0)
             ON CONFLICT(offer_id) DO NOTHING",
            params![
                r.offer_id.as_slice(),
                r.peer_space.as_slice(),
                [0u8; 32].as_slice(),
                check_ms(r.created_at_ms, "request created_at_ms")?,
                received,
                check_ms(r.expires_at_ms, "request expires_at_ms")?,
                r.reason
            ],
        )?;
        Ok(changed > 0)
    }

    /// Forgets a refusal that [`put_unattributed_refusal`](Self::put_unattributed_refusal) kept, so
    /// that the offer is judged again (a sender device that was not known yet, an offer format of a
    /// newer build). Only an unattributed row: an answered request is never reopened.
    pub fn delete_unattributed_refusal(&self, offer_id: &[u8; 16]) -> Result<bool> {
        Ok(self.conn.execute(
            "DELETE FROM contact_requests
             WHERE offer_id = ?1 AND attributed = 0 AND state = 'rejected_local'",
            [offer_id.as_slice()],
        )? > 0)
    }

    /// Sets or clears the reason of a request that is not answered yet
    /// ([`CLAIMED_ELSEWHERE`]). `false` if there is no such waiting request.
    pub fn set_contact_request_reason(
        &self,
        offer_id: &[u8; 16],
        reason: Option<&str>,
    ) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE contact_requests SET reason = ?2
             WHERE offer_id = ?1 AND state IN ('pending','claimed')",
            params![offer_id.as_slice(), reason],
        )? > 0)
    }

    /// Records the reason of a request this device refused without asking, together with the
    /// answer: call it in the transaction of
    /// [`answer_contact_request`](Self::answer_contact_request).
    pub fn set_contact_request_closing_reason(
        &self,
        offer_id: &[u8; 16],
        reason: &str,
    ) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE contact_requests SET reason = ?2 WHERE offer_id = ?1",
            params![offer_id.as_slice(), reason],
        )? > 0)
    }

    /// Chooses (or forgets, with `None`) the id of the item an accepted offer becomes. The recipient
    /// picks it **before** it claims (`contacts-v1.md` §7.4): the claim then finds it again after a
    /// crash. Only a request that is not answered.
    pub fn set_contact_request_item(
        &self,
        offer_id: &[u8; 16],
        item_id: Option<&str>,
    ) -> Result<bool> {
        let Some(id) = item_id else {
            // Forgetting it is always allowed, whatever the state: an id of an item that is gone is no id.
            return Ok(self.conn.execute(
                "UPDATE contact_requests SET item_id = NULL WHERE offer_id = ?1",
                [offer_id.as_slice()],
            )? > 0);
        };
        crate::crypto::parse_uuid(id, "item id")?;
        Ok(self.conn.execute(
            "UPDATE contact_requests SET item_id = ?2
             WHERE offer_id = ?1 AND state IN ('pending','claimed')",
            params![offer_id.as_slice(), id],
        )? > 0)
    }

    /// The lease of a claim this device holds, as the relay renewed it. `false` unless `claimed`.
    pub fn set_contact_request_lease(
        &self,
        offer_id: &[u8; 16],
        lease_expires_at_ms: u64,
    ) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE contact_requests SET lease_expires_at_ms = ?2
             WHERE offer_id = ?1 AND state = 'claimed'",
            params![offer_id.as_slice(), check_ms(lease_expires_at_ms, "lease")?],
        )? > 0)
    }

    /// Closes a waiting request because the relay says the offer is over (accepted or refused on
    /// another device, withdrawn, expired, gone), as **`expired` with a reason**
    /// ([`RELAY_CLOSED_REASONS`]), and **no ledger entry**: what the relay says is not what the person
    /// did. The `OfferOutcome` of the person's own devices says that, and
    /// [`settle_relay_closed_request`](Self::settle_relay_closed_request) then sets the real state.
    /// The envelope and the sealed preview are dropped. `false` if the request is unknown or answered.
    pub fn close_contact_request_by_relay(
        &self,
        offer_id: &[u8; 16],
        reason: &str,
        now_ms: u64,
    ) -> Result<bool> {
        let at = check_ms(now_ms, "answer time")?;
        self.atomic(|| {
            let state: Option<String> = self
                .conn
                .query_row(
                    "SELECT state FROM contact_requests WHERE offer_id = ?1",
                    [offer_id.as_slice()],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(state) = state else {
                return Ok(false);
            };
            if RequestState::parse(&state)?.is_terminal() {
                return Ok(false);
            }
            self.close_request(offer_id, RequestState::Expired, at)?;
            self.set_contact_request_closing_reason(offer_id, reason)?;
            Ok(true)
        })
    }

    /// A request the relay closed ([`close_contact_request_by_relay`](Self::close_contact_request_by_relay))
    /// takes the state of what the person's own devices did with the offer (`OfferOutcome`): accepted,
    /// refused, rejected or expired. Only such a request: one the person answered here, or that expired
    /// by itself, is never rewritten. `true` if it changed.
    pub fn settle_relay_closed_request(
        &self,
        offer_id: &[u8; 16],
        outcome: OutcomeKind,
    ) -> Result<bool> {
        debug_assert_eq!(
            RELAY_CLOSED_REASONS,
            [
                "accepted_elsewhere",
                "refused_elsewhere",
                "withdrawn",
                "expired",
                "gone",
            ]
        );
        let mut st = self.conn.prepare_cached(
            "UPDATE contact_requests SET state = ?2, reason = NULL
             WHERE offer_id = ?1 AND state = 'expired'
               AND reason IN ('accepted_elsewhere','refused_elsewhere','withdrawn','expired','gone')",
        )?;
        Ok(st.execute(params![
            offer_id.as_slice(),
            state_of_outcome(outcome).as_str()
        ])? > 0)
    }

    /// Forgets a request that was answered (accepted, refused, rejected, expired): the row only. The
    /// ledger keeps its entry, so the offer is still `offer_replayed`. `false` for a waiting request
    /// or an unknown one.
    pub fn delete_answered_contact_request(&self, offer_id: &[u8; 16]) -> Result<bool> {
        Ok(self.conn.execute(
            "DELETE FROM contact_requests
             WHERE offer_id = ?1 AND state NOT IN ('pending','claimed')",
            [offer_id.as_slice()],
        )? > 0)
    }

    /// What the link says of the sending device **now**: a device the user confirmed since the offer
    /// arrived is no longer "new". Only a waiting request.
    pub fn set_contact_request_sender_confirmed(
        &self,
        offer_id: &[u8; 16],
        confirmed: bool,
    ) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE contact_requests SET sender_confirmed = ?2
             WHERE offer_id = ?1 AND state IN ('pending','claimed')",
            params![offer_id.as_slice(), confirmed],
        )? > 0)
    }

    pub fn contact_request(&self, offer_id: &[u8; 16]) -> Result<Option<ContactRequestRow>> {
        let mut st = self.conn.prepare_cached(concat!(
            "SELECT ",
            request_cols!(),
            " FROM contact_requests WHERE offer_id = ?1"
        ))?;
        st.query_row([offer_id.as_slice()], RawRequest::read)
            .optional()?
            .map(RawRequest::into_row)
            .transpose()
    }

    fn collect_requests(
        st: &mut rusqlite::CachedStatement<'_>,
        args: impl rusqlite::Params,
    ) -> Result<Vec<ContactRequestRow>> {
        let raws: Vec<RawRequest> = st
            .query_map(args, RawRequest::read)?
            .collect::<std::result::Result<_, _>>()?;
        raws.into_iter().map(RawRequest::into_row).collect()
    }

    /// The requests in `state` (all of them if `None`), oldest first.
    pub fn contact_requests(&self, state: Option<RequestState>) -> Result<Vec<ContactRequestRow>> {
        let mut st = self.conn.prepare_cached(concat!(
            "SELECT ",
            request_cols!(),
            " FROM contact_requests WHERE (?1 IS NULL OR state = ?1) ORDER BY received_at_ms, offer_id"
        ))?;
        Self::collect_requests(&mut st, [state.map(RequestState::as_str)])
    }

    /// Open requests (`pending` or `claimed`), oldest first.
    pub(crate) fn open_contact_requests(&self) -> Result<Vec<ContactRequestRow>> {
        let mut st = self.conn.prepare_cached(concat!(
            "SELECT ",
            request_cols!(),
            " FROM contact_requests WHERE state IN ('pending','claimed') \
             ORDER BY received_at_ms, offer_id"
        ))?;
        Self::collect_requests(&mut st, [])
    }

    /// Requests that carry an `item_id` or are `claimed`, for crash recovery.
    pub(crate) fn contact_requests_for_recovery(&self) -> Result<Vec<ContactRequestRow>> {
        let mut st = self.conn.prepare_cached(concat!(
            "SELECT ",
            request_cols!(),
            " FROM contact_requests WHERE item_id IS NOT NULL OR state = 'claimed' \
             ORDER BY received_at_ms, offer_id"
        ))?;
        Self::collect_requests(&mut st, [])
    }

    /// Opens the sealed preview of a request: names, sizes, count, total, suggested keep time.
    /// `None` if there is no such request or its preview was dropped (answered).
    pub fn contact_request_preview(
        &self,
        lsk: &LocalKey,
        offer_id: &[u8; 16],
    ) -> Result<Option<OfferPreview>> {
        let mut st = self.conn.prepare_cached(
            "SELECT preview_sealed, sender_confirmed FROM contact_requests WHERE offer_id = ?1",
        )?;
        let row: Option<(Option<Vec<u8>>, bool)> = st
            .query_row([offer_id.as_slice()], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        match row {
            Some((Some(sealed), confirmed)) => {
                Ok(Some(open_preview(lsk, offer_id, &sealed, confirmed)?))
            }
            _ => Ok(None),
        }
    }

    /// Batch-loads and opens the sealed previews of all open requests (`pending` or `claimed`).
    pub(crate) fn open_contact_request_previews(
        &self,
        lsk: &LocalKey,
    ) -> Result<HashMap<[u8; 16], OfferPreview>> {
        let rows: Vec<(Vec<u8>, Vec<u8>, bool)> = {
            let mut st = self.conn.prepare_cached(
                "SELECT offer_id, preview_sealed, sender_confirmed FROM contact_requests
                 WHERE state IN ('pending','claimed') AND preview_sealed IS NOT NULL",
            )?;
            let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        let mut out = HashMap::with_capacity(rows.len());
        for (id_raw, sealed, confirmed) in rows {
            let offer_id = array(&id_raw, "request offer id")?;
            let preview = open_preview(lsk, &offer_id, &sealed, confirmed)?;
            out.insert(offer_id, preview);
        }
        Ok(out)
    }

    /// The user accepts: `pending` (or `claimed`, which renews the lease) becomes `claimed` with
    /// the lease the relay granted. `item_id` is the new item id chosen by this device; if an
    /// earlier claim already chose one it is kept (a retry posts the same item). Returns the id in
    /// force. Fails if the request is answered or unknown.
    pub fn claim_contact_request(
        &self,
        offer_id: &[u8; 16],
        item_id: &str,
        lease_expires_at_ms: u64,
    ) -> Result<String> {
        crate::crypto::parse_uuid(item_id, "item id")?;
        let lease = check_ms(lease_expires_at_ms, "lease")?;
        self.atomic(|| {
            let changed = self.conn.execute(
                "UPDATE contact_requests SET state = 'claimed', lease_expires_at_ms = ?2,
                   item_id = COALESCE(item_id, ?3)
                 WHERE offer_id = ?1 AND state IN ('pending','claimed')",
                params![offer_id.as_slice(), lease, item_id],
            )?;
            if changed == 0 {
                return Err(CoreError::input("contact request: cannot be claimed"));
            }
            self.conn
                .query_row(
                    "SELECT item_id FROM contact_requests WHERE offer_id = ?1",
                    [offer_id.as_slice()],
                    |r| r.get::<_, String>(0),
                )
                .map_err(Into::into)
        })
    }

    /// Gives the claim back (a failure, a crash handled at restart): `claimed` becomes `pending`
    /// again, the lease is forgotten and the chosen item id is kept. Fails unless `claimed`.
    pub fn release_contact_request(&self, offer_id: &[u8; 16]) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE contact_requests SET state = 'pending', lease_expires_at_ms = NULL
             WHERE offer_id = ?1 AND state = 'claimed'",
            [offer_id.as_slice()],
        )?;
        if changed == 0 {
            return Err(CoreError::input("contact request: not claimed"));
        }
        Ok(())
    }

    /// Returns to `pending` every claim whose lease has run out (the relay does the same, so the
    /// sender never reads `accepted` for a file this device lost). Returns how many.
    pub fn release_stale_contact_claims(&self, now_ms: u64) -> Result<usize> {
        self.release_stale_contact_claims_except(now_ms, &[])
    }

    /// [`release_stale_contact_claims`](Self::release_stale_contact_claims) leaving alone the offers
    /// in `busy`: a thread of this device is importing them right now and renews the lease itself.
    pub fn release_stale_contact_claims_except(
        &self,
        now_ms: u64,
        busy: &[[u8; 16]],
    ) -> Result<usize> {
        let stale: Vec<Vec<u8>> = {
            let mut st = self.conn.prepare(
                "SELECT offer_id FROM contact_requests
                 WHERE state = 'claimed' AND (lease_expires_at_ms IS NULL OR lease_expires_at_ms <= ?1)",
            )?;
            let rows = st.query_map([i(now_ms)], |r| r.get(0))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        let mut released = 0;
        for offer in stale {
            if busy.iter().any(|b| b.as_slice() == offer.as_slice()) {
                continue;
            }
            released += self.conn.execute(
                "UPDATE contact_requests SET state = 'pending', lease_expires_at_ms = NULL
                 WHERE offer_id = ?1 AND state = 'claimed'",
                [offer],
            )?;
        }
        Ok(released)
    }

    /// Ends a request and records it in the ledger **in one step**: the state, the time, the
    /// dropped envelope and sealed preview, and the ledger entry of the offer (§7.3). `Accepted`
    /// needs a `claimed` request, or a `pending` one that already has its item id (the relay's
    /// commit is the authority: a lease released locally must not block it); `Refused` and
    /// `Rejected` a `pending` or `claimed` one. If the ledger write fails nothing changes.
    ///
    /// For `Refused` and `Rejected`, an entry that the ledger already holds for the offer (another
    /// device of the person answered it first, §5.3) wins: the request closes with the state of
    /// that entry and the ledger is left as it is.
    pub fn answer_contact_request(
        &self,
        offer_id: &[u8; 16],
        answer: RequestAnswer,
        now_ms: u64,
    ) -> Result<()> {
        let at = check_ms(now_ms, "answer time")?;
        self.atomic(|| {
            let (peer_space, state, item_id): (Vec<u8>, String, Option<String>) = self
                .conn
                .query_row(
                    "SELECT peer_space, state, item_id FROM contact_requests WHERE offer_id = ?1",
                    [offer_id.as_slice()],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?
                .ok_or_else(|| CoreError::input("contact request: unknown"))?;
            let state = RequestState::parse(&state)?;
            let allowed = match answer {
                RequestAnswer::Accepted => {
                    state == RequestState::Claimed
                        || (state == RequestState::Pending && item_id.is_some())
                }
                RequestAnswer::Refused | RequestAnswer::Rejected => !state.is_terminal(),
            };
            if !allowed {
                return Err(CoreError::input("contact request: cannot be answered"));
            }
            let peer_space: [u8; 16] = array(&peer_space, "request peer space")?;
            if answer == RequestAnswer::Accepted {
                self.close_request(offer_id, state_of_outcome(answer.outcome()), at)?;
                self.contact_ledger_record(
                    &peer_space,
                    &LedgerEntry {
                        offer_id: *offer_id,
                        outcome: answer.outcome(),
                        at_ms: now_ms,
                    },
                )?;
                return Ok(());
            }
            self.end_request(offer_id, &peer_space, answer.outcome(), now_ms)
        })
    }

    /// Closes a request that this device ends with `outcome` without having been told by the
    /// relay: it records `outcome` in the ledger, unless the ledger already holds an entry for the
    /// offer (answered first by another device), which then decides the state and stays as it is.
    fn end_request(
        &self,
        offer_id: &[u8; 16],
        peer_space: &[u8; 16],
        outcome: OutcomeKind,
        now_ms: u64,
    ) -> Result<()> {
        let at = check_ms(now_ms, "answer time")?;
        match self.contact_ledger_get(peer_space, offer_id)? {
            Some(known) => self.close_request(offer_id, state_of_outcome(known.outcome), at),
            None => {
                self.close_request(offer_id, state_of_outcome(outcome), at)?;
                self.contact_ledger_record(
                    peer_space,
                    &LedgerEntry {
                        offer_id: *offer_id,
                        outcome,
                        at_ms: now_ms,
                    },
                )?;
                Ok(())
            }
        }
    }

    fn close_request(&self, offer_id: &[u8; 16], state: RequestState, at: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE contact_requests SET state = ?2, answered_at_ms = ?3, lease_expires_at_ms = NULL,
               envelope = NULL, preview_sealed = NULL
             WHERE offer_id = ?1",
            params![offer_id.as_slice(), state.as_str(), at],
        )?;
        Ok(())
    }

    /// Marks `expired` the requests that reached the relay's expiry unanswered (7 days), records
    /// each in the ledger (unless another device of the person already answered it: that entry
    /// wins, see [`answer_contact_request`](Self::answer_contact_request)), and drops their
    /// envelope and sealed preview. A claim whose lease is
    /// still live waits for it to end. All or nothing. Returns how many.
    pub fn expire_contact_requests(&self, now_ms: u64) -> Result<usize> {
        self.expire_contact_requests_except(now_ms, &[])
    }

    /// [`expire_contact_requests`](Self::expire_contact_requests) leaving alone the offers in `busy`
    /// (being imported by a thread of this device).
    pub fn expire_contact_requests_except(&self, now_ms: u64, busy: &[[u8; 16]]) -> Result<usize> {
        let at = check_ms(now_ms, "expiry time")?;
        self.atomic(|| {
            let due: Vec<(Vec<u8>, Vec<u8>)> = {
                let mut st = self.conn.prepare(
                    "SELECT offer_id, peer_space FROM contact_requests
                     WHERE expires_at_ms <= ?1
                       AND (state = 'pending'
                            OR (state = 'claimed'
                                AND (lease_expires_at_ms IS NULL OR lease_expires_at_ms <= ?1)))",
                )?;
                let rows = st.query_map([at], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect::<std::result::Result<_, _>>()?
            };
            let mut done = 0;
            for (offer, peer) in &due {
                let offer: [u8; 16] = array(offer, "request offer id")?;
                if busy.contains(&offer) {
                    continue;
                }
                done += 1;
                self.end_request(
                    &offer,
                    &array(peer, "request peer space")?,
                    OutcomeKind::Expired,
                    now_ms,
                )?;
            }
            Ok(done)
        })
    }

    /// Forgets the answered requests answered before `before_ms` (the ledger keeps the replay
    /// protection). Returns how many.
    pub fn prune_contact_requests(&self, before_ms: u64) -> Result<usize> {
        Ok(self.conn.execute(
            "DELETE FROM contact_requests
             WHERE state NOT IN ('pending','claimed') AND answered_at_ms < ?1",
            [i(before_ms)],
        )?)
    }

    // --- outgoing offers ----------------------------------------------------------

    /// Inserts or replaces an offer being sent, with its blobs. All or nothing. Every file has its
    /// name and its blob, and the sizes add up to `total_bytes`. The names, sizes and total are
    /// sealed; the blob ids, state, times and recipient keys are not.
    pub fn put_outgoing_offer(&self, lsk: &LocalKey, row: &OutgoingOfferRow) -> Result<()> {
        self.put_outgoing_offer_with(lsk, row, None)
    }

    /// [`put_outgoing_offer`](Self::put_outgoing_offer) with what the upload needs to resume
    /// ([`OutgoingStaging`], sealed with the names).
    pub fn put_outgoing_offer_with(
        &self,
        lsk: &LocalKey,
        row: &OutgoingOfferRow,
        staging: Option<&OutgoingStaging>,
    ) -> Result<()> {
        // A hidden offer keeps no message: its blob says that there is one.
        if row.hidden && !row.message.is_empty() {
            return Err(CoreError::input(
                "outgoing offer: a hidden message is not kept",
            ));
        }
        let has_message = !row.message.is_empty() || (row.hidden && row.message_blob.is_some());
        if (row.names.is_empty() && !has_message) || row.names.len() > MAX_OFFER_FILES {
            return Err(CoreError::input("outgoing offer: number of files"));
        }
        if row.recipients.len() > MAX_RECIPIENT_DEVICES {
            return Err(CoreError::input("outgoing offer: too many recipients"));
        }
        if row.blobs.len() != row.names.len() {
            return Err(CoreError::input("outgoing offer: one blob per file"));
        }
        if row.message_blob.is_some() && !has_message {
            return Err(CoreError::input(
                "outgoing offer: a message blob carries a message",
            ));
        }
        let sizes: Vec<u64> = row.blobs.iter().map(|b| b.size).collect();
        let sum = sizes
            .iter()
            .try_fold(0u64, |acc, s| acc.checked_add(*s))
            .ok_or_else(|| CoreError::input("outgoing offer: sizes"))?;
        if sum != row.total_bytes {
            return Err(CoreError::input("outgoing offer: sizes do not add up"));
        }
        check_ms(row.total_bytes, "offer total_bytes")?;
        let sealed = seal_outgoing(
            lsk,
            &row.offer_id,
            &OutgoingSecrets {
                names: row.names.clone(),
                sizes,
                total_bytes: row.total_bytes,
                message: row.message.clone(),
                message_size: row.message_blob.as_ref().map(|b| b.size),
                record: None,
                staging: staging.cloned(),
                dismissed: false,
                hidden: row.hidden,
            },
        )?;
        let recipients: Vec<u8> = row.recipients.iter().flatten().copied().collect();
        self.atomic(|| {
            self.conn.execute(
                "INSERT INTO outgoing_offers (offer_id, peer_space, state, created_at_ms, at_ms,
                   expires_at_ms, recipients, names_sealed)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
                 ON CONFLICT(offer_id) DO UPDATE SET
                   peer_space = excluded.peer_space, state = excluded.state,
                   created_at_ms = excluded.created_at_ms, at_ms = excluded.at_ms,
                   expires_at_ms = excluded.expires_at_ms, recipients = excluded.recipients,
                   names_sealed = excluded.names_sealed",
                params![
                    row.offer_id.as_slice(),
                    row.peer_space.as_slice(),
                    offer_state_str(row.state),
                    check_ms(row.created_at_ms, "offer created_at_ms")?,
                    check_ms(row.at_ms, "offer at_ms")?,
                    check_ms(row.expires_at_ms, "offer expires_at_ms")?,
                    recipients,
                    sealed
                ],
            )?;
            self.conn.execute(
                "DELETE FROM outgoing_offer_blobs WHERE offer_id = ?1",
                [row.offer_id.as_slice()],
            )?;
            // The blob of the message comes after those of the files, as in the offer.
            for (idx, b) in row.blobs.iter().chain(&row.message_blob).enumerate() {
                self.conn.execute(
                    "INSERT INTO outgoing_offer_blobs (offer_id, idx, blob_id) VALUES (?1,?2,?3)",
                    params![
                        row.offer_id.as_slice(),
                        i64::try_from(idx).unwrap_or(i64::MAX),
                        b.blob_id
                    ],
                )?;
            }
            Ok(())
        })
    }

    fn open_outgoing_with_blobs(
        lsk: &LocalKey,
        raw: RawOutgoing,
        blob_ids: Vec<String>,
    ) -> Result<OutgoingOfferRow> {
        let offer_id: [u8; 16] = array(&raw.offer_id, "offer id")?;
        let secrets = open_outgoing_secrets(lsk, &offer_id, &raw.names_sealed)?;
        let (chunks, rest) = raw.recipients.as_chunks::<32>();
        if !rest.is_empty() {
            return Err(corrupt("offer recipients"));
        }
        let recipients: Vec<[u8; 32]> = chunks.to_vec();
        let expected = secrets.names.len() + usize::from(secrets.message_size.is_some());
        if !blob_ids.is_empty() && blob_ids.len() != expected {
            return Err(corrupt("offer blobs"));
        }
        let mut blob_ids = blob_ids.into_iter();
        let blobs = blob_ids
            .by_ref()
            .take(secrets.names.len())
            .zip(secrets.sizes)
            .map(|(blob_id, size)| OutgoingBlob { blob_id, size })
            .collect();
        let message_blob = match (blob_ids.next(), secrets.message_size) {
            (Some(blob_id), Some(size)) => Some(OutgoingBlob { blob_id, size }),
            _ => None,
        };
        let has_staging = secrets.staging.is_some();
        let has_staging_payload = secrets
            .staging
            .as_ref()
            .is_some_and(|s| !s.files.is_empty() || s.message.is_some() || s.envelope.is_some());
        Ok(OutgoingOfferRow {
            offer_id,
            peer_space: array(&raw.peer_space, "offer peer space")?,
            state: parse_offer_state(&raw.state)?,
            created_at_ms: u(raw.created_at_ms),
            at_ms: u(raw.at_ms),
            expires_at_ms: u(raw.expires_at_ms),
            recipients,
            blobs,
            message_blob,
            names: secrets.names,
            total_bytes: secrets.total_bytes,
            message: secrets.message,
            hidden: secrets.hidden,
            dismissed: secrets.dismissed,
            has_staging,
            has_staging_payload,
        })
    }

    fn open_outgoing(&self, lsk: &LocalKey, raw: RawOutgoing) -> Result<OutgoingOfferRow> {
        let offer_id: [u8; 16] = array(&raw.offer_id, "offer id")?;
        let blob_ids: Vec<String> = {
            let mut st = self.conn.prepare_cached(
                "SELECT blob_id FROM outgoing_offer_blobs WHERE offer_id = ?1 ORDER BY idx",
            )?;
            let rows = st.query_map([offer_id.as_slice()], |r| r.get::<_, String>(0))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        Self::open_outgoing_with_blobs(lsk, raw, blob_ids)
    }

    pub fn outgoing_offer(
        &self,
        lsk: &LocalKey,
        offer_id: &[u8; 16],
    ) -> Result<Option<OutgoingOfferRow>> {
        let mut st = self.conn.prepare_cached(concat!(
            "SELECT ",
            outgoing_cols!(),
            " FROM outgoing_offers WHERE offer_id = ?1"
        ))?;
        st.query_row([offer_id.as_slice()], RawOutgoing::read)
            .optional()?
            .map(|raw| self.open_outgoing(lsk, raw))
            .transpose()
    }

    /// Reads only the `state` column of an outgoing offer (no decryption, no blob query).
    pub fn outgoing_offer_state(&self, offer_id: &[u8; 16]) -> Result<Option<OfferState>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT state FROM outgoing_offers WHERE offer_id = ?1")?;
        st.query_row([offer_id.as_slice()], |r| r.get::<_, String>(0))
            .optional()?
            .map(|s| parse_offer_state(&s))
            .transpose()
    }

    /// The offers sent, to one link or to all, optionally filtered by `states`, oldest first.
    pub fn outgoing_offers(
        &self,
        lsk: &LocalKey,
        peer_space: Option<&[u8; 16]>,
        states: Option<&[OfferState]>,
    ) -> Result<Vec<OutgoingOfferRow>> {
        let Some([s0, s1, s2, s3, s4, s5]) = offer_state_params(states) else {
            return Ok(Vec::new());
        };
        let peer_param = peer_space.map(<[u8; 16]>::as_slice);
        let raws: Vec<RawOutgoing> = {
            let mut st = self.conn.prepare_cached(concat!(
                "SELECT ",
                outgoing_cols!(),
                " FROM outgoing_offers
                  WHERE (?1 IS NULL OR peer_space = ?1)
                    AND (?2 IS NULL OR state IN (?2, ?3, ?4, ?5, ?6, ?7))
                  ORDER BY created_at_ms, offer_id"
            ))?;
            let rows = st.query_map(
                params![peer_param, s0, s1, s2, s3, s4, s5],
                RawOutgoing::read,
            )?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        if raws.is_empty() {
            return Ok(Vec::new());
        }
        let mut blobs_by_offer: HashMap<[u8; 16], Vec<String>> = HashMap::new();
        {
            let mut st = self.conn.prepare_cached(
                "SELECT b.offer_id, b.blob_id
                 FROM outgoing_offer_blobs b
                 JOIN outgoing_offers o ON o.offer_id = b.offer_id
                 WHERE (?1 IS NULL OR o.peer_space = ?1)
                   AND (?2 IS NULL OR o.state IN (?2, ?3, ?4, ?5, ?6, ?7))
                 ORDER BY b.offer_id, b.idx",
            )?;
            let rows = st.query_map(params![peer_param, s0, s1, s2, s3, s4, s5], |r| {
                Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (id_raw, blob_id) = row?;
                let id = array(&id_raw, "offer id")?;
                blobs_by_offer.entry(id).or_default().push(blob_id);
            }
        }
        raws.into_iter()
            .map(|r| {
                let id = array(&r.offer_id, "offer id")?;
                let blob_ids = blobs_by_offer.remove(&id).unwrap_or_default();
                Self::open_outgoing_with_blobs(lsk, r, blob_ids)
            })
            .collect()
    }

    fn read_outgoing_secrets(
        &self,
        lsk: &LocalKey,
        offer_id: &[u8; 16],
    ) -> Result<Option<OutgoingSecrets>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT names_sealed FROM outgoing_offers WHERE offer_id = ?1")?;
        let sealed: Option<Vec<u8>> = st
            .query_row([offer_id.as_slice()], |r| r.get(0))
            .optional()?;
        sealed
            .map(|s| open_outgoing_secrets(lsk, offer_id, &s))
            .transpose()
    }

    fn update_outgoing_secrets(
        &self,
        lsk: &LocalKey,
        offer_id: &[u8; 16],
        mutate: impl FnOnce(&mut OutgoingSecrets),
        extra_state: Option<(OfferState, i64)>,
    ) -> Result<bool> {
        self.atomic(|| {
            let Some(mut secrets) = self.read_outgoing_secrets(lsk, offer_id)? else {
                return Ok(false);
            };
            mutate(&mut secrets);
            let resealed = seal_outgoing(lsk, offer_id, &secrets)?;
            match extra_state {
                Some((state, at)) => {
                    let mut st = self.conn.prepare_cached(
                        "UPDATE outgoing_offers SET state = ?2, at_ms = ?3, names_sealed = ?4
                         WHERE offer_id = ?1",
                    )?;
                    st.execute(params![
                        offer_id.as_slice(),
                        offer_state_str(state),
                        at,
                        resealed
                    ])?;
                }
                None => {
                    let mut st = self.conn.prepare_cached(
                        "UPDATE outgoing_offers SET names_sealed = ?2 WHERE offer_id = ?1",
                    )?;
                    st.execute(params![offer_id.as_slice(), resealed])?;
                }
            }
            Ok(true)
        })
    }

    /// The wire form of the last record of an offer that was merged (`contacts-v1.md` §5.2), if
    /// one was: records converge by `(at_ms, wire bytes)`.
    pub fn outgoing_offer_record(
        &self,
        lsk: &LocalKey,
        offer_id: &[u8; 16],
    ) -> Result<Option<Vec<u8>>> {
        Ok(self
            .read_outgoing_secrets(lsk, offer_id)?
            .and_then(|s| s.record))
    }

    /// Changes the state of an offer to what a record says and keeps the record's wire form, so
    /// that a later record is compared with it. `false` if there is no such offer.
    pub fn set_outgoing_offer_record(
        &self,
        lsk: &LocalKey,
        offer_id: &[u8; 16],
        state: OfferState,
        at_ms: u64,
        record: &[u8],
    ) -> Result<bool> {
        let at = check_ms(at_ms, "offer at_ms")?;
        self.update_outgoing_secrets(
            lsk,
            offer_id,
            |secrets| secrets.record = Some(record.to_vec()),
            Some((state, at)),
        )
    }

    /// What the upload of an offer needs to resume ([`OutgoingStaging`]), if the offer still has it.
    pub fn outgoing_staging(
        &self,
        lsk: &LocalKey,
        offer_id: &[u8; 16],
    ) -> Result<Option<OutgoingStaging>> {
        Ok(self
            .read_outgoing_secrets(lsk, offer_id)?
            .and_then(|s| s.staging))
    }

    /// Replaces (or, with `None`, drops) what the upload of an offer needs. `false` if there is no
    /// such offer. The names, sizes and last record stay as they were, but for a hidden offer that has
    /// nothing left to send: its names are forgotten.
    pub fn set_outgoing_staging(
        &self,
        lsk: &LocalKey,
        offer_id: &[u8; 16],
        staging: Option<&OutgoingStaging>,
    ) -> Result<bool> {
        self.update_outgoing_secrets(
            lsk,
            offer_id,
            |secrets| {
                secrets.staging = staging.cloned();
                secrets.forget_hidden_names();
            },
            None,
        )
    }

    /// The recipient devices an offer is sealed to (their Ed25519 keys). `false` if there is no such
    /// offer.
    pub fn set_outgoing_offer_recipients(
        &self,
        offer_id: &[u8; 16],
        recipients: &[[u8; 32]],
    ) -> Result<bool> {
        if recipients.len() > MAX_RECIPIENT_DEVICES {
            return Err(CoreError::input("outgoing offer: too many recipients"));
        }
        let bytes: Vec<u8> = recipients.iter().flatten().copied().collect();
        Ok(self.conn.execute(
            "UPDATE outgoing_offers SET recipients = ?2 WHERE offer_id = ?1",
            params![offer_id.as_slice(), bytes],
        )? > 0)
    }

    /// When the relay will drop an offer (what it answered when the offer was posted).
    pub fn set_outgoing_offer_expiry(
        &self,
        offer_id: &[u8; 16],
        expires_at_ms: u64,
    ) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE outgoing_offers SET expires_at_ms = ?2 WHERE offer_id = ?1",
            params![
                offer_id.as_slice(),
                check_ms(expires_at_ms, "offer expires_at_ms")?
            ],
        )? > 0)
    }

    /// Creates the row of an offer another device of the person made, from its record alone
    /// (`contacts-v1.md` §5.2): the state, the number of files, the first name, the total and the
    /// times, **no file and no blob**, so that its status shows and it can be withdrawn by id.
    /// The other names are empty and the whole size is that of the first. `false` (nothing
    /// written) if the offer is already there.
    pub fn put_outgoing_offer_summary(&self, lsk: &LocalKey, s: &OutgoingSummary) -> Result<bool> {
        if usize::from(s.n_files) > MAX_OFFER_FILES {
            return Err(CoreError::input("outgoing offer: number of files"));
        }
        let n = usize::from(s.n_files);
        let mut names = vec![String::new(); n];
        let mut sizes = vec![0u64; n];
        // No file: the first name is the title of the message, if it had one (`contacts-v1.md` §5.2).
        let mut message = OfferMessage::default();
        if n > 0 {
            names[0] = s.first_name.clone();
            sizes[0] = s.total_bytes;
        } else if !s.first_name.is_empty() {
            message.title = Some(s.first_name.clone());
        }
        let sealed = seal_outgoing(
            lsk,
            &s.offer_id,
            &OutgoingSecrets {
                names,
                sizes,
                total_bytes: s.total_bytes,
                message,
                message_size: None,
                record: Some(s.record.clone()),
                staging: None,
                dismissed: false,
                hidden: false,
            },
        )?;
        let changed = self.conn.execute(
            "INSERT INTO outgoing_offers (offer_id, peer_space, state, created_at_ms, at_ms,
               expires_at_ms, recipients, names_sealed)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)
             ON CONFLICT(offer_id) DO NOTHING",
            params![
                s.offer_id.as_slice(),
                s.peer_space.as_slice(),
                offer_state_str(s.state),
                check_ms(s.created_at_ms, "offer created_at_ms")?,
                check_ms(s.at_ms, "offer at_ms")?,
                check_ms(s.expires_at_ms, "offer expires_at_ms")?,
                Vec::<u8>::new(),
                sealed
            ],
        )?;
        Ok(changed > 0)
    }

    /// Changes the state of an offer being sent. `false` if there is no such offer.
    pub fn set_outgoing_offer_state(
        &self,
        offer_id: &[u8; 16],
        state: OfferState,
        at_ms: u64,
    ) -> Result<bool> {
        Ok(self.conn.execute(
            "UPDATE outgoing_offers SET state = ?2, at_ms = ?3 WHERE offer_id = ?1",
            params![
                offer_id.as_slice(),
                offer_state_str(state),
                check_ms(at_ms, "offer at_ms")?
            ],
        )? > 0)
    }

    pub fn delete_outgoing_offer(&self, offer_id: &[u8; 16]) -> Result<bool> {
        Ok(self.conn.execute(
            "DELETE FROM outgoing_offers WHERE offer_id = ?1",
            [offer_id.as_slice()],
        )? > 0)
    }

    /// Turns the row of an offer sent into a **tombstone** (the person cleared it from the list of
    /// this device): the file names, sizes, total, last record, staging (keys, envelope), blob ids
    /// and recipient keys are dropped, and a marker sealed with the row says it was dismissed. The
    /// id, the link, the state and the times stay, so that a record merged later (another device,
    /// a replayed event) finds the row and creates nothing. The time of the row becomes the later of
    /// its own and `now_ms`, so that the prune of ended offers forgets the tombstone 30 days after
    /// the clearing. Nothing is sent anywhere. `false` if there is no such offer.
    pub fn dismiss_outgoing_offer(
        &self,
        lsk: &LocalKey,
        offer_id: &[u8; 16],
        now_ms: u64,
    ) -> Result<bool> {
        let now = check_ms(now_ms, "offer at_ms")?;
        let sealed = seal_outgoing(
            lsk,
            offer_id,
            &OutgoingSecrets {
                names: vec![String::new()],
                sizes: vec![0],
                total_bytes: 0,
                message: OfferMessage::default(),
                message_size: None,
                record: None,
                staging: None,
                dismissed: true,
                hidden: false,
            },
        )?;
        self.atomic(|| {
            let changed = self.conn.execute(
                "UPDATE outgoing_offers SET recipients = x'', names_sealed = ?2,
                   at_ms = MAX(at_ms, ?3)
                 WHERE offer_id = ?1",
                params![offer_id.as_slice(), sealed, now],
            )?;
            self.conn.execute(
                "DELETE FROM outgoing_offer_blobs WHERE offer_id = ?1",
                [offer_id.as_slice()],
            )?;
            Ok(changed > 0)
        })
    }

    /// Forgets the offers sent that ended (anything but `uploading` and `pending`) with a last
    /// change before `before_ms`, and their blobs. Returns how many.
    pub fn prune_outgoing_offers(&self, before_ms: u64) -> Result<usize> {
        Ok(self.conn.execute(
            "DELETE FROM outgoing_offers
             WHERE state NOT IN ('uploading','pending') AND at_ms < ?1",
            [i(before_ms)],
        )?)
    }
}

#[cfg(test)]
mod tests;
