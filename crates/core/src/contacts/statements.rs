//! Records synchronised between the devices of one person (`spec/contacts-v1.md` §5).
//!
//! Three signed statements travel as **item-state content types** (`format-v1.md` §8.8.2): the
//! link to a contact ([`LinkStatement`]), the status of an offer I sent ([`OutgoingOffer`]) and
//! what I did with an offer I received ([`OfferOutcome`]). The author device signs them (and a
//! reader checks it as a member of its own [`TrustStore`], like a pin); the state envelope seals
//! them, so each wire form is at most [`STATEMENT_WIRE_MAX`] bytes. They never carry content.
//!
//! Convergence of link records is **not** plain last-writer-wins on a clock: see [`link_winner`].

use std::cmp::Ordering;

use crate::crypto::{labels, to_array, Reader, Writer};
use crate::device::{
    split_signature, verify_signature, DeviceKeys, TrustStore, PUBLIC_KEY_LEN, SIGNATURE_LEN,
};
use crate::error::{ContactError, CoreError, Result};

use super::names::cut_on_boundary;
use super::{
    FIRST_NAME_MAX_BYTES, JSON_INT_MAX, LINK_MAX_DEVICES, MAX_OFFER_BYTES, MAX_OFFER_FILES,
    PETNAME_MAX_BYTES, PRESENTED_NAME_MAX_BYTES, STATEMENT_WIRE_MAX,
};

// ---------------------------------------------------------------------------
// Verification level: the ONE place where its encodings are mapped
// ---------------------------------------------------------------------------

/// How a link was verified (`contacts-v1.md` §4.6): face to face, or by a live call. The link takes
/// the **weaker** of the two declarations ([`VerificationLevel::weaker`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VerificationLevel {
    InPerson,
    Remote,
}

/// The three encodings of a level.
struct LevelEncoding {
    level: VerificationLevel,
    /// `mode` of a `ContactHello` (§4.4): `0x00` in person, `0x01` live call.
    hello_mode: u8,
    /// `level` of a [`LinkStatement`] (§5.1): `1` in person, `2` live call (`0` is "none").
    link_code: u8,
    /// `level` of the `provenance` of an accepted item (§7.4).
    provenance: &'static str,
}

/// Every mapping between a level and its encodings goes through this table.
const LEVELS: [LevelEncoding; 2] = [
    LevelEncoding {
        level: VerificationLevel::InPerson,
        hello_mode: 0,
        link_code: 1,
        provenance: "in_person",
    },
    LevelEncoding {
        level: VerificationLevel::Remote,
        hello_mode: 1,
        link_code: 2,
        provenance: "remote",
    },
];

impl VerificationLevel {
    fn encoding(self) -> &'static LevelEncoding {
        LEVELS
            .iter()
            .find(|e| e.level == self)
            .unwrap_or(&LEVELS[1])
    }

    /// `mode` byte of a `ContactHello`.
    pub fn hello_mode(self) -> u8 {
        self.encoding().hello_mode
    }

    /// Reads the `mode` byte of a `ContactHello`; anything but `0` and `1` is `None`.
    pub fn from_hello_mode(mode: u8) -> Option<Self> {
        LEVELS
            .iter()
            .find(|e| e.hello_mode == mode)
            .map(|e| e.level)
    }

    /// Byte of a [`LinkStatement`] (never `0`, which is "no level").
    pub fn link_code(self) -> u8 {
        self.encoding().link_code
    }

    /// Reads the byte of a [`LinkStatement`]: `0` is `Ok(None)`, `1` and `2` a level, the rest an
    /// error.
    pub fn from_link_code(code: u8) -> Result<Option<Self>> {
        if code == 0 {
            return Ok(None);
        }
        LEVELS
            .iter()
            .find(|e| e.link_code == code)
            .map(|e| Some(e.level))
            .ok_or_else(|| CoreError::statement("link: unknown level"))
    }

    /// The `level` string of the provenance of an item (`"in_person"` or `"remote"`).
    pub fn provenance(self) -> &'static str {
        self.encoding().provenance
    }

    /// Reads the `level` string of a provenance.
    pub fn from_provenance(text: &str) -> Option<Self> {
        LEVELS
            .iter()
            .find(|e| e.provenance == text)
            .map(|e| e.level)
    }

    /// The weaker of two levels: in person only if both are.
    pub fn weaker(self, other: Self) -> Self {
        if self == Self::InPerson && other == Self::InPerson {
            Self::InPerson
        } else {
            Self::Remote
        }
    }
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// `Ok` if `value <= 2^53 - 1`.
fn check_int(value: u64, what: &str) -> Result<()> {
    if value > JSON_INT_MAX {
        return Err(CoreError::statement(format!("{what} above 2^53 - 1")));
    }
    Ok(())
}

/// Signs `tbs` and returns `tbs || signature`, refusing a wire form that would not fit an item
/// state.
fn sign_wire(keys: &DeviceKeys, mut tbs: Vec<u8>) -> Result<Vec<u8>> {
    let signature = keys.sign(&tbs);
    tbs.extend_from_slice(&signature);
    if tbs.len() > STATEMENT_WIRE_MAX {
        return Err(CoreError::statement(
            "statement too large for an item state",
        ));
    }
    Ok(tbs)
}

/// Splits `wire` into the reader over its TBS and the signature, after the size check and the label.
fn open_wire<'a>(wire: &'a [u8], label: &[u8]) -> Result<(Reader<'a>, &'a [u8])> {
    if wire.len() > STATEMENT_WIRE_MAX {
        return Err(CoreError::statement("statement too large"));
    }
    let (tbs, signature) = split_signature(wire)?;
    let mut r = Reader::new(tbs);
    r.expect_label(label)?;
    Ok((r, signature))
}

fn verify_wire(signer: &[u8; PUBLIC_KEY_LEN], wire: &[u8], signature: &[u8]) -> Result<()> {
    verify_signature(signer, &wire[..wire.len() - SIGNATURE_LEN], signature)
}

/// The signer belongs to the own trust store, in the own space (`space_mismatch`,
/// `untrusted_signer`, `revoked_device`), and the signature verifies (`invalid_signature`).
fn check_author(
    trust: &TrustStore,
    own_space: &[u8; 16],
    signer: &[u8; PUBLIC_KEY_LEN],
    verify: impl FnOnce() -> Result<()>,
) -> Result<()> {
    if *own_space != trust.space_id_bytes() {
        return Err(CoreError::SpaceMismatch);
    }
    trust.require_signer(signer)?;
    verify()
}

fn write_name(w: &mut Writer, name: &str) {
    // The callers have checked the length against a bound of at most 255.
    w.u8(u8::try_from(name.len()).unwrap_or(u8::MAX));
    w.bytes(name.as_bytes());
}

fn read_name(r: &mut Reader<'_>, max: usize, what: &str) -> Result<String> {
    let len = usize::from(r.u8()?);
    if len > max {
        return Err(CoreError::statement(format!("{what} too long")));
    }
    String::from_utf8(r.take(len)?.to_vec())
        .map_err(|_| CoreError::statement(format!("{what} is not UTF-8")))
}

/// `a` against `b` for records that converge by last-writer-wins: the larger `at_ms`, then the
/// greater wire bytes (`contacts-v1.md` §5).
pub fn lww_cmp(a_at_ms: u64, a_wire: &[u8], b_at_ms: u64, b_wire: &[u8]) -> Ordering {
    a_at_ms.cmp(&b_at_ms).then_with(|| a_wire.cmp(b_wire))
}

// ---------------------------------------------------------------------------
// LinkStatement (§5.1)
// ---------------------------------------------------------------------------

/// State of a link in a [`LinkStatement`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LinkState {
    Removed,
    Active,
    Suspended,
}

impl LinkState {
    pub fn code(self) -> u8 {
        match self {
            LinkState::Removed => 0,
            LinkState::Active => 1,
            LinkState::Suspended => 2,
        }
    }

    pub fn from_code(code: u8) -> Result<Self> {
        match code {
            0 => Ok(LinkState::Removed),
            1 => Ok(LinkState::Active),
            2 => Ok(LinkState::Suspended),
            _ => Err(CoreError::statement("link: unknown state")),
        }
    }

    /// Precedence inside one generation: `removed` beats `suspended`, which beats `active`, so that
    /// a device with a fast clock cannot undo a removal.
    fn rank(self) -> u8 {
        match self {
            LinkState::Active => 0,
            LinkState::Suspended => 1,
            LinkState::Removed => 2,
        }
    }
}

/// A device of the peer as a link record lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkDevice {
    pub ed25519: [u8; 32],
    /// The user confirmed this device (`contacts-v1.md` §3.4).
    pub confirmed: bool,
}

/// The content of a [`LinkStatement`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkRecord {
    pub own_space: [u8; 16],
    pub peer_space: [u8; 16],
    pub at_ms: u64,
    /// Raised by every exchange (a new link starts at 1, a re-pin takes the highest known + 1).
    pub generation: u32,
    pub state: LinkState,
    /// `None` is "no level" (wire byte `0`).
    pub level: Option<VerificationLevel>,
    pub favourite: bool,
    /// Pinned anchor of the peer.
    pub peer_anchor: [u8; 32],
    /// This person's own anchor for the link.
    pub own_anchor: [u8; 32],
    /// `n` of the accepted device set of the peer.
    pub accepted_n: u64,
    /// At most [`LINK_MAX_DEVICES`].
    pub devices: Vec<LinkDevice>,
    /// What this person calls the contact: at most 255 bytes.
    pub petname: String,
    /// What the contact presented itself as: at most 128 bytes (cut on a character boundary when
    /// the record is built).
    pub presented_name: String,
}

const LINK_FLAG_FAVOURITE: u8 = 1;

/// No device is listed twice. The order is **not** constrained: the frozen vector
/// `statements.json` lists its two devices in an order that is not sorted by Ed25519 key, and
/// the vectors win over a stricter rule.
fn devices_unique(devices: &[LinkDevice]) -> bool {
    let keys: std::collections::BTreeSet<[u8; 32]> = devices.iter().map(|d| d.ed25519).collect();
    keys.len() == devices.len()
}

/// A signed link record: this device's view of one contact, shared with the other devices of the
/// person (`contacts-v1.md` §5.1). Wire form `TBS || signature`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkStatement {
    pub record: LinkRecord,
    pub signer: [u8; PUBLIC_KEY_LEN],
    pub signature: [u8; SIGNATURE_LEN],
    wire: Vec<u8>,
}

impl LinkStatement {
    fn tbs(record: &LinkRecord, signer: &[u8; PUBLIC_KEY_LEN]) -> Result<Vec<u8>> {
        check_int(record.at_ms, "link: at_ms")?;
        check_int(record.accepted_n, "link: accepted_n")?;
        if record.generation == 0 {
            return Err(CoreError::statement("link: generation starts at 1"));
        }
        if record.devices.len() > LINK_MAX_DEVICES {
            return Err(CoreError::Contact(ContactError::DeviceSetTooLarge));
        }
        if !devices_unique(&record.devices) {
            return Err(CoreError::input("link: a device is listed twice"));
        }
        if record.petname.len() > PETNAME_MAX_BYTES {
            return Err(CoreError::input("link: petname above 255 bytes"));
        }
        if record.presented_name.len() > PRESENTED_NAME_MAX_BYTES {
            return Err(CoreError::statement("link: presented name above 128 bytes"));
        }
        let mut w = Writer::labeled(labels::CONTACT_SIG_LINK);
        w.bytes(&record.own_space)
            .bytes(&record.peer_space)
            .u64(record.at_ms)
            .u32(record.generation)
            .u8(record.state.code())
            .u8(record.level.map_or(0, VerificationLevel::link_code))
            .u8(if record.favourite {
                LINK_FLAG_FAVOURITE
            } else {
                0
            })
            .bytes(signer)
            .bytes(&record.peer_anchor)
            .bytes(&record.own_anchor)
            .u64(record.accepted_n)
            .u8(u8::try_from(record.devices.len()).unwrap_or(u8::MAX));
        for d in &record.devices {
            w.bytes(&d.ed25519).u8(u8::from(d.confirmed));
        }
        write_name(&mut w, &record.petname);
        write_name(&mut w, &record.presented_name);
        Ok(w.finish())
    }

    /// Signs `record` with this device. A presented name longer than 128 bytes is **cut on a
    /// character boundary** in the record only (the contact's own presentation is not changed); a
    /// petname above 255 bytes, a peer with more than [`LINK_MAX_DEVICES`] devices
    /// (`device_set_too_large`), a counter above `2^53 - 1` or a generation of 0 are refused.
    pub fn sign(keys: &DeviceKeys, mut record: LinkRecord) -> Result<Self> {
        record.presented_name =
            cut_on_boundary(&record.presented_name, PRESENTED_NAME_MAX_BYTES).to_owned();
        let signer = keys.ed_public();
        let wire = sign_wire(keys, Self::tbs(&record, &signer)?)?;
        Self::from_bytes(&wire)
    }

    /// Parses the wire form (the signature is **not** verified here: see [`Self::verify`]). Every
    /// bound of §5.1: size at most 2 047 bytes, label, known state and level, at most 32 devices,
    /// names within their bounds and valid UTF-8, counters below `2^53`, no trailing byte.
    pub fn from_bytes(wire: &[u8]) -> Result<Self> {
        let (mut r, signature) = open_wire(wire, labels::CONTACT_SIG_LINK)?;
        let own_space: [u8; 16] = r.array()?;
        let peer_space: [u8; 16] = r.array()?;
        let at_ms = r.u64()?;
        let generation = r.u32()?;
        let state = LinkState::from_code(r.u8()?)?;
        let level = VerificationLevel::from_link_code(r.u8()?)?;
        let flags = r.u8()?;
        let signer: [u8; 32] = r.array()?;
        let peer_anchor: [u8; 32] = r.array()?;
        let own_anchor: [u8; 32] = r.array()?;
        let accepted_n = r.u64()?;
        check_int(at_ms, "link: at_ms")?;
        check_int(accepted_n, "link: accepted_n")?;
        if generation == 0 {
            return Err(CoreError::statement("link: generation starts at 1"));
        }
        let count = usize::from(r.u8()?);
        if count > LINK_MAX_DEVICES {
            return Err(CoreError::statement("link: too many devices"));
        }
        let mut devices = Vec::with_capacity(count);
        for _ in 0..count {
            let ed25519: [u8; 32] = r.array()?;
            let confirmed = match r.u8()? {
                0 => false,
                1 => true,
                _ => return Err(CoreError::statement("link: bad confirmed flag")),
            };
            devices.push(LinkDevice { ed25519, confirmed });
        }
        if !devices_unique(&devices) {
            return Err(CoreError::statement("link: a device is listed twice"));
        }
        let petname = read_name(&mut r, PETNAME_MAX_BYTES, "link: petname")?;
        let presented_name = read_name(&mut r, PRESENTED_NAME_MAX_BYTES, "link: presented name")?;
        if r.remaining() != 0 {
            return Err(CoreError::statement("trailing bytes"));
        }
        Ok(Self {
            record: LinkRecord {
                own_space,
                peer_space,
                at_ms,
                generation,
                state,
                level,
                favourite: flags & LINK_FLAG_FAVOURITE != 0,
                peer_anchor,
                own_anchor,
                accepted_n,
                devices,
                petname,
                presented_name,
            },
            signer,
            signature: to_array(signature, "signature")?,
            wire: wire.to_vec(),
        })
    }

    /// Strict Ed25519 verification against `signer` (no trust decision).
    pub fn verify_signature(&self) -> Result<()> {
        verify_wire(&self.signer, &self.wire, &self.signature)
    }

    /// The statement is of this person's space, signed by one of its non-revoked devices
    /// (`space_mismatch`, `untrusted_signer`, `revoked_device`, `invalid_signature`).
    pub fn verify(&self, trust: &TrustStore) -> Result<()> {
        check_author(trust, &self.record.own_space, &self.signer, || {
            self.verify_signature()
        })
    }

    /// The wire form.
    pub fn to_bytes(&self) -> &[u8] {
        &self.wire
    }

    /// Precedence of two link records of the same link: see [`link_winner`].
    pub fn cmp_precedence(&self, other: &Self) -> Ordering {
        self.record
            .generation
            .cmp(&other.record.generation)
            .then_with(|| self.record.state.rank().cmp(&other.record.state.rank()))
            .then_with(|| self.record.at_ms.cmp(&other.record.at_ms))
            .then_with(|| self.wire.cmp(&other.wire))
    }
}

/// The record that wins when two devices disagree about the same link (`contacts-v1.md` §5):
/// the higher `generation`; within a generation `removed` beats `suspended`, which beats `active`;
/// then the higher `at_ms`; then the greater wire bytes. A clock cannot undo a removal, and a
/// removed link comes back only through a new exchange (which raises the generation). On a perfect
/// tie (the same statement) `a` is returned.
///
/// Both records must concern the same link, i.e. the same `(own_space, peer_space)`: the caller
/// groups them by that pair, this function does not compare spaces.
pub fn link_winner<'a>(a: &'a LinkStatement, b: &'a LinkStatement) -> &'a LinkStatement {
    if b.cmp_precedence(a) == Ordering::Greater {
        b
    } else {
        a
    }
}

// ---------------------------------------------------------------------------
// OutgoingOffer (§5.2)
// ---------------------------------------------------------------------------

/// Status of an offer this person sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OfferState {
    Uploading,
    Pending,
    Accepted,
    NotAccepted,
    Withdrawn,
    Failed,
}

impl OfferState {
    pub fn code(self) -> u8 {
        match self {
            OfferState::Uploading => 0,
            OfferState::Pending => 1,
            OfferState::Accepted => 2,
            OfferState::NotAccepted => 3,
            OfferState::Withdrawn => 4,
            OfferState::Failed => 5,
        }
    }

    pub fn from_code(code: u8) -> Result<Self> {
        match code {
            0 => Ok(OfferState::Uploading),
            1 => Ok(OfferState::Pending),
            2 => Ok(OfferState::Accepted),
            3 => Ok(OfferState::NotAccepted),
            4 => Ok(OfferState::Withdrawn),
            5 => Ok(OfferState::Failed),
            _ => Err(CoreError::statement("outgoing offer: unknown state")),
        }
    }
}

/// `1 ..= 32` files and a total of at most 100 MiB (and `2^53 - 1`): the limits of an offer
/// (`contacts-v1.md` §6.1).
fn check_offer_size(n_files: u16, total_bytes: u64) -> Result<()> {
    check_int(total_bytes, "outgoing offer: total_bytes")?;
    // 0 is an offer of a message alone (`contacts-v1.md` §6.6).
    if usize::from(n_files) > MAX_OFFER_FILES {
        return Err(CoreError::statement("outgoing offer: n_files out of range"));
    }
    if total_bytes > MAX_OFFER_BYTES {
        return Err(CoreError::statement(
            "outgoing offer: total_bytes above the offer limit",
        ));
    }
    Ok(())
}

/// The content of an [`OutgoingOffer`].
#[derive(Clone, PartialEq, Eq)]
pub struct OutgoingOfferRecord {
    pub own_space: [u8; 16],
    pub peer_space: [u8; 16],
    pub offer_id: [u8; 16],
    pub at_ms: u64,
    pub created_at_ms: u64,
    pub state: OfferState,
    pub n_files: u16,
    pub total_bytes: u64,
    /// Name of the first file, or the title of a message alone: at most 128 bytes (cut on a
    /// character boundary when the record is built). It is display only.
    pub first_name: String,
}

// The first name is content (a file name or a title): never printed.
impl std::fmt::Debug for OutgoingOfferRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutgoingOfferRecord")
            .field("offer_id", &self.offer_id)
            .field("at_ms", &self.at_ms)
            .field("state", &self.state)
            .field("n_files", &self.n_files)
            .field("total_bytes", &self.total_bytes)
            .finish_non_exhaustive()
    }
}

/// A signed record of the status of an offer sent, so that every device of the sender can show it
/// and withdraw it (`contacts-v1.md` §5.2). It never carries the files or the text. Its `Debug`
/// is the record's, which never prints the first name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutgoingOffer {
    pub record: OutgoingOfferRecord,
    pub signer: [u8; PUBLIC_KEY_LEN],
    pub signature: [u8; SIGNATURE_LEN],
    wire: Vec<u8>,
}

impl OutgoingOffer {
    fn tbs(record: &OutgoingOfferRecord, signer: &[u8; PUBLIC_KEY_LEN]) -> Result<Vec<u8>> {
        check_int(record.at_ms, "outgoing offer: at_ms")?;
        check_int(record.created_at_ms, "outgoing offer: created_at_ms")?;
        check_offer_size(record.n_files, record.total_bytes)?;
        if record.first_name.len() > FIRST_NAME_MAX_BYTES {
            return Err(CoreError::statement(
                "outgoing offer: first name above 128 bytes",
            ));
        }
        let mut w = Writer::labeled(labels::CONTACT_SIG_OUTGOING_OFFER);
        w.bytes(&record.own_space)
            .bytes(&record.peer_space)
            .bytes(&record.offer_id)
            .u64(record.at_ms)
            .u64(record.created_at_ms)
            .u8(record.state.code())
            .u16(record.n_files)
            .u64(record.total_bytes)
            .bytes(signer);
        write_name(&mut w, &record.first_name);
        Ok(w.finish())
    }

    /// Signs `record` with this device. A first name longer than 128 bytes is cut on a character
    /// boundary.
    pub fn sign(keys: &DeviceKeys, mut record: OutgoingOfferRecord) -> Result<Self> {
        record.first_name = cut_on_boundary(&record.first_name, FIRST_NAME_MAX_BYTES).to_owned();
        let signer = keys.ed_public();
        let wire = sign_wire(keys, Self::tbs(&record, &signer)?)?;
        Self::from_bytes(&wire)
    }

    /// Parses the wire form (signature not verified, see [`Self::verify`]).
    pub fn from_bytes(wire: &[u8]) -> Result<Self> {
        let (mut r, signature) = open_wire(wire, labels::CONTACT_SIG_OUTGOING_OFFER)?;
        let own_space: [u8; 16] = r.array()?;
        let peer_space: [u8; 16] = r.array()?;
        let offer_id: [u8; 16] = r.array()?;
        let at_ms = r.u64()?;
        let created_at_ms = r.u64()?;
        let state = OfferState::from_code(r.u8()?)?;
        let n_files = r.u16()?;
        let total_bytes = r.u64()?;
        let signer: [u8; 32] = r.array()?;
        check_int(at_ms, "outgoing offer: at_ms")?;
        check_int(created_at_ms, "outgoing offer: created_at_ms")?;
        check_offer_size(n_files, total_bytes)?;
        let first_name = read_name(&mut r, FIRST_NAME_MAX_BYTES, "outgoing offer: first name")?;
        if r.remaining() != 0 {
            return Err(CoreError::statement("trailing bytes"));
        }
        Ok(Self {
            record: OutgoingOfferRecord {
                own_space,
                peer_space,
                offer_id,
                at_ms,
                created_at_ms,
                state,
                n_files,
                total_bytes,
                first_name,
            },
            signer,
            signature: to_array(signature, "signature")?,
            wire: wire.to_vec(),
        })
    }

    /// Strict Ed25519 verification against `signer` (no trust decision).
    pub fn verify_signature(&self) -> Result<()> {
        verify_wire(&self.signer, &self.wire, &self.signature)
    }

    /// Own space, signer a non-revoked device of the own trust store, signature.
    pub fn verify(&self, trust: &TrustStore) -> Result<()> {
        check_author(trust, &self.record.own_space, &self.signer, || {
            self.verify_signature()
        })
    }

    pub fn to_bytes(&self) -> &[u8] {
        &self.wire
    }

    /// Last-writer-wins on `(at_ms, wire bytes)`.
    pub fn cmp_precedence(&self, other: &Self) -> Ordering {
        lww_cmp(
            self.record.at_ms,
            &self.wire,
            other.record.at_ms,
            &other.wire,
        )
    }
}

// ---------------------------------------------------------------------------
// OfferOutcome (§5.3)
// ---------------------------------------------------------------------------

/// What the person did with an offer they received.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OutcomeKind {
    Refused,
    Accepted,
    Expired,
    /// A local refusal before consent (`contacts-v1.md` §6.7).
    Rejected,
}

impl OutcomeKind {
    pub fn code(self) -> u8 {
        match self {
            OutcomeKind::Refused => 1,
            OutcomeKind::Accepted => 2,
            OutcomeKind::Expired => 3,
            OutcomeKind::Rejected => 4,
        }
    }

    pub fn from_code(code: u8) -> Result<Self> {
        match code {
            1 => Ok(OutcomeKind::Refused),
            2 => Ok(OutcomeKind::Accepted),
            3 => Ok(OutcomeKind::Expired),
            4 => Ok(OutcomeKind::Rejected),
            _ => Err(CoreError::statement("offer outcome: unknown outcome")),
        }
    }
}

/// The content of an [`OfferOutcome`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutcomeRecord {
    pub own_space: [u8; 16],
    pub peer_space: [u8; 16],
    pub offer_id: [u8; 16],
    pub at_ms: u64,
    pub outcome: OutcomeKind,
}

/// A signed record of what the person did with an offer, so that every device of the recipient
/// fills its ledger (`contacts-v1.md` §5.3, §7.3). A device that opens an offer an outcome already
/// covers treats it as `offer_replayed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferOutcome {
    pub record: OutcomeRecord,
    pub signer: [u8; PUBLIC_KEY_LEN],
    pub signature: [u8; SIGNATURE_LEN],
    wire: Vec<u8>,
}

impl OfferOutcome {
    fn tbs(record: &OutcomeRecord, signer: &[u8; PUBLIC_KEY_LEN]) -> Result<Vec<u8>> {
        check_int(record.at_ms, "offer outcome: at_ms")?;
        let mut w = Writer::labeled(labels::CONTACT_SIG_OFFER_OUTCOME);
        w.bytes(&record.own_space)
            .bytes(&record.peer_space)
            .bytes(&record.offer_id)
            .u64(record.at_ms)
            .u8(record.outcome.code())
            .bytes(signer);
        Ok(w.finish())
    }

    /// Signs `record` with this device.
    pub fn sign(keys: &DeviceKeys, record: OutcomeRecord) -> Result<Self> {
        let signer = keys.ed_public();
        let wire = sign_wire(keys, Self::tbs(&record, &signer)?)?;
        Self::from_bytes(&wire)
    }

    /// Parses the wire form (signature not verified, see [`Self::verify`]).
    pub fn from_bytes(wire: &[u8]) -> Result<Self> {
        let (mut r, signature) = open_wire(wire, labels::CONTACT_SIG_OFFER_OUTCOME)?;
        let own_space: [u8; 16] = r.array()?;
        let peer_space: [u8; 16] = r.array()?;
        let offer_id: [u8; 16] = r.array()?;
        let at_ms = r.u64()?;
        let outcome = OutcomeKind::from_code(r.u8()?)?;
        let signer: [u8; 32] = r.array()?;
        check_int(at_ms, "offer outcome: at_ms")?;
        if r.remaining() != 0 {
            return Err(CoreError::statement("trailing bytes"));
        }
        Ok(Self {
            record: OutcomeRecord {
                own_space,
                peer_space,
                offer_id,
                at_ms,
                outcome,
            },
            signer,
            signature: to_array(signature, "signature")?,
            wire: wire.to_vec(),
        })
    }

    /// Strict Ed25519 verification against `signer` (no trust decision).
    pub fn verify_signature(&self) -> Result<()> {
        verify_wire(&self.signer, &self.wire, &self.signature)
    }

    /// Own space, signer a non-revoked device of the own trust store, signature.
    pub fn verify(&self, trust: &TrustStore) -> Result<()> {
        check_author(trust, &self.record.own_space, &self.signer, || {
            self.verify_signature()
        })
    }

    pub fn to_bytes(&self) -> &[u8] {
        &self.wire
    }

    /// Last-writer-wins on `(at_ms, wire bytes)`.
    pub fn cmp_precedence(&self, other: &Self) -> Ordering {
        lww_cmp(
            self.record.at_ms,
            &self.wire,
            other.record.at_ms,
            &other.wire,
        )
    }
}
