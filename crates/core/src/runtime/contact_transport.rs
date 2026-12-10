//! Types of the contact calls of the transport (`api-v1.md` §4.15, feature `contacts`).
//!
//! Like the rest of [`transport`](super::transport) this is a typed, blocking view of the wire:
//! timestamps are milliseconds, binary fields are raw bytes, identifiers are the lowercase
//! hyphenated uuid strings of the API. The wire encodings live in the HTTP client only. Nothing here
//! decides anything: the engine reads the answers and applies `contacts-v1.md`.

use super::transport::{ApiProblem, BlobRef, RelayError};

/// Message of the default implementation of the contact methods: a transport written before
/// contacts existed answers like a relay that does not have the routes (`404`).
pub(crate) const NO_CONTACTS: &str = "contacts are not supported by this transport";

/// The answer of the default implementation of every contact method of
/// [`RelayTransport`](super::transport::RelayTransport): a relay without the feature answers
/// `404 not_found`, exactly like an unknown path (§4.15).
pub fn contacts_unavailable() -> RelayError {
    RelayError::problem(ApiProblem {
        status: 404,
        code: "not_found".to_owned(),
        detail: Some(NO_CONTACTS.to_owned()),
        ..ApiProblem::default()
    })
}

// ---------------------------------------------------------------------------------------------
// Typed failures
// ---------------------------------------------------------------------------------------------

/// What a failed contact call means to the engine (`api-v1.md` §4.15.9). It is a reading of a
/// [`RelayError`], never a replacement for it: [`RelayError::contact_failure`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContactFailure {
    /// Any `404` of a contact route. **One and the same answer** for an inactive link, a link
    /// removed or blocked by the other side, an unknown space and a space that never registered:
    /// the sender's app shows "not accepted" and never learns which (`§4.15.3`). The same variant is
    /// used for an unknown blob, offer or channel.
    ///
    /// **A relay without the feature answers `404` too**, and this reading cannot tell it from the
    /// cases above. The caller therefore checks that the relay lists `contacts` in its `features`
    /// (`hello`, `SpaceState`) **before** it reads a `404` as "not accepted": without the feature the
    /// state is "contacts unavailable" ([`contacts_unavailable`]), never "not accepted".
    NotAccepted,
    /// `409 link_conflict`: too many link halves, or an anchor or peer already used.
    LinkConflict,
    /// `409 recipient_not_capable`: the peer's device set lists no contact-capable device.
    RecipientNotCapable,
    /// `409 device_set_stale`: below the stored `n`, or an offer sealed to a device the peer no longer
    /// lists. `n` is the highest `n` stored.
    DeviceSetStale { n: Option<u64> },
    /// `409 device_set_conflict`: a third statement for one `n`, or a deposit while the peer's set is
    /// forked.
    DeviceSetConflict { n: Option<u64> },
    /// `409 offer_id_conflict`.
    OfferIdConflict,
    /// `409 offer_limit`: too many pending offers on this link.
    OfferLimit,
    /// `409 offer_claimed`: another device holds a live lease (and a withdrawal cannot cut in after a
    /// claim).
    OfferClaimed,
    /// `409 offer_not_claimed`: a download without the live lease.
    OfferNotClaimed,
    /// `409 offer_closed`: accepted, refused, withdrawn or expired.
    OfferClosed,
    /// `507 inbox_full`; `scope` is `unattached`, `link`, `sender`, `recipient` or `relay`, never a
    /// figure of the other space.
    InboxFull { scope: Option<String> },
    /// `409 stale_key_epoch` (an item posted to commit an offer); `key_epoch` is the current epoch.
    StaleKeyEpoch { key_epoch: Option<u32> },
    /// `409 blob_incomplete`.
    BlobIncomplete,
    /// `409 blob_attached`: the blob is complete or attached to an offer. **During an upload this is
    /// not an error to give up on**: a part that was applied but whose answer was lost makes the next
    /// part find the blob complete. The caller reads
    /// [`contact_blob_status`](super::transport::RelayTransport::contact_blob_status) and goes on from
    /// what the relay holds.
    BlobAttached,
    /// `409 upload_offset_mismatch`: the part does not start where the relay's copy ends;
    /// `upload_offset` is where it ends. The caller resumes from there.
    UploadOffsetMismatch { upload_offset: Option<u64> },
    /// `409 blob_id_conflict`: the `blob_id` is used by another blob (another size, or another sender).
    BlobIdConflict,
    /// Anything else the relay answered (a class of status the engine handles generically).
    Other { status: u16, code: String },
}

impl RelayError {
    /// The meaning of a failed contact call, or `None` when the relay was not reached at all.
    ///
    /// Every `404` reads [`ContactFailure::NotAccepted`], which is also what a relay **without** the
    /// feature answers: check that the relay lists `contacts` in its `features` first, so that such a
    /// relay is reported as "contacts unavailable" ([`contacts_unavailable`]) and never as "not
    /// accepted".
    pub fn contact_failure(&self) -> Option<ContactFailure> {
        let RelayError::Api(p) = self else {
            return None;
        };
        if p.status == 404 {
            return Some(ContactFailure::NotAccepted);
        }
        Some(match p.code.as_str() {
            "link_conflict" => ContactFailure::LinkConflict,
            "recipient_not_capable" => ContactFailure::RecipientNotCapable,
            "device_set_stale" => ContactFailure::DeviceSetStale { n: p.n },
            "device_set_conflict" => ContactFailure::DeviceSetConflict { n: p.n },
            "offer_id_conflict" => ContactFailure::OfferIdConflict,
            "offer_limit" => ContactFailure::OfferLimit,
            "offer_claimed" => ContactFailure::OfferClaimed,
            "offer_not_claimed" => ContactFailure::OfferNotClaimed,
            "offer_closed" => ContactFailure::OfferClosed,
            "inbox_full" => ContactFailure::InboxFull {
                scope: p.scope.clone(),
            },
            "stale_key_epoch" => ContactFailure::StaleKeyEpoch {
                key_epoch: p.key_epoch,
            },
            "blob_incomplete" => ContactFailure::BlobIncomplete,
            "blob_attached" => ContactFailure::BlobAttached,
            "upload_offset_mismatch" => ContactFailure::UploadOffsetMismatch {
                upload_offset: p.upload_offset,
            },
            "blob_id_conflict" => ContactFailure::BlobIdConflict,
            _ => ContactFailure::Other {
                status: p.status,
                code: p.code.clone(),
            },
        })
    }

    /// A `404` of a contact route (see [`ContactFailure::NotAccepted`]).
    pub fn is_not_accepted(&self) -> bool {
        self.contact_failure() == Some(ContactFailure::NotAccepted)
    }
}

// ---------------------------------------------------------------------------------------------
// Links and device sets (§4.15.2)
// ---------------------------------------------------------------------------------------------

/// State of a link half (`§4.15.2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContactLinkState {
    Registered,
    Removed,
}

impl ContactLinkState {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "registered" => Some(Self::Registered),
            "removed" => Some(Self::Removed),
            _ => None,
        }
    }

    pub fn wire(self) -> &'static str {
        match self {
            Self::Registered => "registered",
            Self::Removed => "removed",
        }
    }
}

/// Body of `PUT /v1/contacts/links/{peer_space_id}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactLinkRequest {
    pub own_anchor: [u8; 32],
    pub peer_anchor: [u8; 32],
    /// Link generation of `contacts-v1.md` §5.1, at least 1.
    pub generation: u64,
    pub state: ContactLinkState,
}

/// One half of a link, as `GET /v1/contacts/links` lists it: the caller's own half only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactLinkHalf {
    pub peer_space_id: String,
    pub own_anchor: [u8; 32],
    pub peer_anchor: [u8; 32],
    pub generation: u64,
    pub state: ContactLinkState,
    pub registered_at_ms: i64,
}

/// Answer of `PUT /v1/contacts/device-set`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceSetPut {
    /// `true` for `201` (a new highest `n`, or a second statement of a fork); `false` for `200`
    /// (the same bytes were already stored).
    pub created: bool,
}

/// The statements of the highest `n` a space stored: one, or two for a fork.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredDeviceSets {
    pub n: u64,
    /// `DeviceSet` wire bytes, to be decoded and verified by the caller: the relay checks no history.
    pub statements: Vec<Vec<u8>>,
}

// ---------------------------------------------------------------------------------------------
// Deposit (§4.15.3)
// ---------------------------------------------------------------------------------------------

/// Body of `POST /v1/contacts/links/{peer}/offers`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PostOffer {
    pub offer_id: String,
    /// The sealed offer envelope (`contacts-v1.md` §6.2), opaque to the relay beyond its clear
    /// header.
    pub envelope: Vec<u8>,
    /// Every blob of the offer: the files, then the message's.
    pub blob_ids: Vec<String>,
    /// The blob of the message (`contacts-v1.md` §6.6), one of `blob_ids`: the recipient's devices
    /// read it before any claim, to show the message before the person answers.
    pub message_blob_id: Option<String>,
}

// The envelope is sealed, but there is no reason for a log to carry it.
impl std::fmt::Debug for PostOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PostOffer")
            .field("offer_id", &self.offer_id)
            .field("envelope_len", &self.envelope.len())
            .field("blob_ids", &self.blob_ids)
            .field("message_blob_id", &self.message_blob_id)
            .finish()
    }
}

/// Answer of `POST /v1/contacts/links/{peer}/offers`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OfferPosted {
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
    /// `true` when the relay answered `200` (replay of an earlier request).
    pub replayed: bool,
}

/// The sender's view of an offer (`GET /v1/contacts/links/{peer}/offers/{offer_id}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SentOfferState {
    /// Pending or claimed (the sender cannot tell).
    Pending,
    Accepted,
    /// Refused, expired or dropped by a removal.
    NotAccepted,
    Withdrawn,
}

impl SentOfferState {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(Self::Pending),
            "accepted" => Some(Self::Accepted),
            "not_accepted" => Some(Self::NotAccepted),
            "withdrawn" => Some(Self::Withdrawn),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SentOfferStatus {
    pub state: SentOfferState,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
}

// ---------------------------------------------------------------------------------------------
// Inbox (§4.15.4)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxOfferState {
    Pending,
    Claimed,
}

/// An offer of `GET /v1/contacts/inbox` that this device is a recipient of.
#[derive(Clone, PartialEq, Eq)]
pub struct InboxOffer {
    pub offer_id: String,
    pub sender_space_id: String,
    pub envelope: Vec<u8>,
    pub envelope_size: u64,
    pub blobs: Vec<BlobRef>,
    pub state: InboxOfferState,
    pub claimed_by_me: bool,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
}

impl std::fmt::Debug for InboxOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InboxOffer")
            .field("offer_id", &self.offer_id)
            .field("sender_space_id", &self.sender_space_id)
            .field("envelope_size", &self.envelope_size)
            .field("blobs", &self.blobs)
            .field("state", &self.state)
            .field("claimed_by_me", &self.claimed_by_me)
            .finish_non_exhaustive()
    }
}

/// How an offer of the last 48 hours was closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClosedOutcome {
    Accepted,
    Refused,
    Withdrawn,
    Expired,
}

impl ClosedOutcome {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "accepted" => Some(Self::Accepted),
            "refused" => Some(Self::Refused),
            "withdrawn" => Some(Self::Withdrawn),
            "expired" => Some(Self::Expired),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosedOffer {
    pub offer_id: String,
    pub outcome: ClosedOutcome,
}

/// Answer of `GET /v1/contacts/inbox`. An offer in a state, or a closed row with an outcome, that
/// this build does not know (a newer relay) is left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContactInbox {
    /// The cursor of the doorbell: `{"type":"inbox","seq":N}` carries the same counter.
    pub inbox_seq: u64,
    pub offers: Vec<InboxOffer>,
    pub closed: Vec<ClosedOffer>,
}

// ---------------------------------------------------------------------------------------------
// Doorbell (§4.15.7)
// ---------------------------------------------------------------------------------------------

/// What a doorbell message says. `Log` is the `wake` of the event log (`api-v1.md` §5.2): the engine
/// syncs. `Inbox` is `{"type":"inbox","seq":N}` of the feature `contacts`: the inbox of the space
/// changed and the client calls `GET /v1/contacts/inbox`. Neither carries any data beyond a counter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WakeEvent {
    Log(super::transport::Wake),
    Inbox { seq: u64 },
}
