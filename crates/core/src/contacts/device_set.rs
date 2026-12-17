//! The signed device set of a person's space and the rules that accept a new one
//! (`spec/contacts-v1.md` §3).
//!
//! The **relay** decodes and verifies a [`DeviceSet`] (§3.2). A **device** also keeps, per link, the
//! last [`AcceptedSet`] and decides what a newer statement does with [`accept`] and [`heal`]
//! (§3.3): continuity of signatures from a pinned anchor, never a clock.

use crate::crypto::{labels, to_array, Reader, Writer};
use crate::device::{
    split_signature, strictly_sorted, verify_signature, DeviceKeys, SIGNATURE_LEN,
};
use crate::error::{CoreError, Result};

use super::JSON_INT_MAX;

/// Signed prefix of a [`DeviceSet`] (`contacts-v1.md` §2).
const SIG_DEVICE_SET: &[u8] = labels::CONTACT_SIG_DEVICE_SET;
/// Largest statement a device accepts (`contacts-v1.md` §3.2).
pub const DEVICE_SET_MAX_ENTRIES: u32 = 64;

/// The entry flag of a device that can receive offers (`contacts-v1.md` §3.2, bit 0).
pub const FLAG_CONTACT_CAPABLE: u8 = 1;
/// The entry flag of a device that can also receive a message with an offer: a title, a text or a
/// link, with files or without any (`contacts-v1.md` §3.2, bit 1). A reader that does not know it
/// ignores it.
pub const FLAG_OFFER_MESSAGE: u8 = 2;
/// The entry flag of a device that can also receive a hidden offer, its message and its files
/// (`contacts-v1.md` §3.2, bit 2; §7.6). It counts only with the two others.
pub const FLAG_HIDDEN_OFFER: u8 = 4;
/// The flags a statement may carry; the other bits are written as `0`.
pub const FLAGS_KNOWN: u8 = FLAG_CONTACT_CAPABLE | FLAG_OFFER_MESSAGE | FLAG_HIDDEN_OFFER;

/// One device of a [`DeviceSet`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceSetEntry {
    pub ed25519: [u8; 32],
    pub x25519: [u8; 32],
    /// Bit 0: contact-capable. Bit 1: receives messages. Bit 2: receives hidden offers. Other bits are
    /// ignored by a reader.
    pub flags: u8,
}

impl DeviceSetEntry {
    pub fn contact_capable(&self) -> bool {
        self.flags & FLAG_CONTACT_CAPABLE != 0
    }
}

/// The signed, versioned list of the devices of a person's space (`contacts-v1.md` §3.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceSet {
    pub space_id: [u8; 16],
    pub n: u64,
    pub issued_at_ms: u64,
    pub signer: [u8; 32],
    /// Sorted by Ed25519 key, no duplicates, `signer` among them.
    pub entries: Vec<DeviceSetEntry>,
    pub signature: [u8; SIGNATURE_LEN],
    wire: Vec<u8>,
}

impl DeviceSet {
    /// Parses the wire form `TBS || signature` (the signature is **not** verified here: see
    /// [`DeviceSet::verify_signature`]). Every rule of `contacts-v1.md` §3.2 other than the
    /// signature: exact length, label, `1 ≤ n ≤ 2^53 − 1`, `1 ≤ count ≤ 64`, entries sorted without
    /// duplicate, signer listed.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let (tbs, sig) = split_signature(bytes)?;
        let mut r = Reader::new(tbs);
        r.expect_label(SIG_DEVICE_SET)?;
        let space_id: [u8; 16] = r.array()?;
        let n = r.u64()?;
        let issued_at_ms = r.u64()?;
        let signer: [u8; 32] = r.array()?;
        let count = r.u32()?;
        if n == 0 || n > JSON_INT_MAX || issued_at_ms > JSON_INT_MAX {
            return Err(CoreError::statement("n or issued_at out of range"));
        }
        if count == 0 || count > DEVICE_SET_MAX_ENTRIES {
            return Err(CoreError::statement("entry count out of range"));
        }
        let mut entries = Vec::with_capacity(count as usize);
        for _ in 0..count {
            entries.push(DeviceSetEntry {
                ed25519: r.array()?,
                x25519: r.array()?,
                flags: r.u8()?,
            });
        }
        if r.remaining() != 0 {
            return Err(CoreError::statement("trailing bytes"));
        }
        let keys: Vec<[u8; 32]> = entries.iter().map(|e| e.ed25519).collect();
        if !strictly_sorted(&keys) {
            return Err(CoreError::statement("entries not sorted or duplicated"));
        }
        if !keys.contains(&signer) {
            return Err(CoreError::statement("signer is not listed"));
        }
        Ok(Self {
            space_id,
            n,
            issued_at_ms,
            signer,
            entries,
            signature: to_array(sig, "signature")?,
            wire: bytes.to_vec(),
        })
    }

    /// Strict Ed25519 verification against `signer` (no trust decision).
    pub fn verify_signature(&self) -> Result<()> {
        let tbs = &self.wire[..self.wire.len() - SIGNATURE_LEN];
        verify_signature(&self.signer, tbs, &self.signature)
    }

    /// The wire form this statement was read from.
    pub fn to_bytes(&self) -> &[u8] {
        &self.wire
    }

    /// The entries that can receive offers.
    pub fn capable(&self) -> impl Iterator<Item = &DeviceSetEntry> {
        self.entries.iter().filter(|e| e.contact_capable())
    }

    /// Whether `ed25519` is one of the entries.
    pub fn lists(&self, ed25519: &[u8; 32]) -> bool {
        self.entries.iter().any(|e| &e.ed25519 == ed25519)
    }

    /// Signs a statement for `space_id` with this device (`contacts-v1.md` §3.2).
    ///
    /// `entries` must list `keys` itself (and every other non-revoked member the signer knows).
    /// They are sorted by Ed25519 key here; a duplicate, an empty or too long list, `n` outside
    /// `1 ..= 2^53 - 1` or `issued_at_ms` above `2^53 - 1` is refused. Flag bits other than
    /// [`FLAGS_KNOWN`] are written as `0`, as the specification asks.
    pub fn sign(
        keys: &DeviceKeys,
        space_id: &[u8; 16],
        n: u64,
        issued_at_ms: u64,
        entries: &[DeviceSetEntry],
    ) -> Result<Self> {
        if n == 0 || n > JSON_INT_MAX || issued_at_ms > JSON_INT_MAX {
            return Err(CoreError::input("device set: n or issued_at out of range"));
        }
        if entries.is_empty() || entries.len() > DEVICE_SET_MAX_ENTRIES as usize {
            return Err(CoreError::input("device set: entry count out of range"));
        }
        let mut sorted: Vec<DeviceSetEntry> = entries
            .iter()
            .map(|e| DeviceSetEntry {
                flags: e.flags & FLAGS_KNOWN,
                ..e.clone()
            })
            .collect();
        sorted.sort_by_key(|e| e.ed25519);
        let ed_keys: Vec<[u8; 32]> = sorted.iter().map(|e| e.ed25519).collect();
        if !strictly_sorted(&ed_keys) {
            return Err(CoreError::input("device set: duplicate entry"));
        }
        let signer = keys.ed_public();
        match sorted.iter().find(|e| e.ed25519 == signer) {
            None => return Err(CoreError::input("device set: signer is not listed")),
            Some(e) if e.x25519 != keys.x_public() => {
                return Err(CoreError::input(
                    "device set: wrong X25519 key for the signer",
                ))
            }
            Some(_) => {}
        }
        let mut wire = device_set_tbs(space_id, n, issued_at_ms, &signer, &sorted)?;
        let signature = keys.sign(&wire);
        wire.extend_from_slice(&signature);
        Self::from_bytes(&wire)
    }
}

/// Builds the TBS of a statement (tests and the relay's own checks never sign).
pub fn device_set_tbs(
    space_id: &[u8; 16],
    n: u64,
    issued_at_ms: u64,
    signer: &[u8; 32],
    entries: &[DeviceSetEntry],
) -> Result<Vec<u8>> {
    let count = u32::try_from(entries.len())
        .map_err(|_| CoreError::input("too many device set entries"))?;
    let mut w = Writer::labeled(SIG_DEVICE_SET);
    w.bytes(space_id)
        .u64(n)
        .u64(issued_at_ms)
        .bytes(signer)
        .u32(count);
    for e in entries {
        w.bytes(&e.ed25519).bytes(&e.x25519).u8(e.flags);
    }
    Ok(w.finish())
}

// ---------------------------------------------------------------------------
// Accepted set and the rules of §3.3
// ---------------------------------------------------------------------------

/// One device of an [`AcceptedSet`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedEntry {
    pub ed25519: [u8; 32],
    pub x25519: [u8; 32],
    /// Bit 0: contact-capable. Bit 1: receives messages. Bit 2: receives hidden offers.
    pub flags: u8,
    /// Always `true`: every device a link accepts is trusted (`contacts-v1.md` §3.4). How a
    /// contact manages their own devices is theirs; continuity of signatures from the pinned anchor
    /// is what vouches for a device. Kept because the records and the views carry the flag.
    pub confirmed: bool,
}

impl AcceptedEntry {
    pub fn contact_capable(&self) -> bool {
        self.flags & FLAG_CONTACT_CAPABLE != 0
    }

    /// Whether an offer may be sealed to this device (§3.4).
    pub fn can_receive_offers(&self) -> bool {
        self.confirmed && self.contact_capable()
    }

    /// Whether an offer with a message (a title, a text or a link, or no file) may be sealed to
    /// this device: a build that reads the message. An older one would drop it, or refuse an offer
    /// without files.
    pub fn receives_messages(&self) -> bool {
        self.can_receive_offers() && self.flags & FLAG_OFFER_MESSAGE != 0
    }

    /// Whether a hidden offer may be sealed to this device (§7.6): an older build would refuse it.
    pub fn receives_hidden(&self) -> bool {
        self.receives_messages() && self.flags & FLAG_HIDDEN_OFFER != 0
    }
}

/// The device set a link currently trusts for the other person: the statement that was accepted and
/// the confirmation flag of each of its entries (`contacts-v1.md` §3.3, §3.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedSet {
    /// `n` of the accepted statement.
    pub n: u64,
    /// Sorted by Ed25519 key, as in the statement.
    pub entries: Vec<AcceptedEntry>,
    wire: Vec<u8>,
}

impl AcceptedSet {
    fn build(s: &DeviceSet) -> Self {
        Self {
            n: s.n,
            entries: s
                .entries
                .iter()
                .map(|e| AcceptedEntry {
                    ed25519: e.ed25519,
                    x25519: e.x25519,
                    flags: e.flags,
                    confirmed: true,
                })
                .collect(),
            wire: s.wire.clone(),
        }
    }

    /// Rebuilds a set from a stored statement. The statement is read and verified again; every
    /// entry is trusted (§3.4), including the ones an older version kept as "new device".
    pub fn from_wire(wire: &[u8]) -> Result<Self> {
        let s = DeviceSet::from_bytes(wire)?;
        s.verify_signature()?;
        Ok(Self::build(&s))
    }

    /// The statement as it was accepted.
    pub fn to_bytes(&self) -> &[u8] {
        &self.wire
    }

    /// Whether `ed25519` is one of the entries.
    pub fn lists(&self, ed25519: &[u8; 32]) -> bool {
        self.entries.iter().any(|e| &e.ed25519 == ed25519)
    }

    /// The entry of `ed25519`, if listed.
    pub fn entry(&self, ed25519: &[u8; 32]) -> Option<&AcceptedEntry> {
        self.entries.iter().find(|e| &e.ed25519 == ed25519)
    }

    /// The entries an offer may be sealed to: the contact-capable ones (§3.4).
    pub fn recipients(&self) -> impl Iterator<Item = &AcceptedEntry> {
        self.entries.iter().filter(|e| e.can_receive_offers())
    }
}

/// Why a statement was not applied (and did not suspend the link).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IgnoredReason {
    /// Signed by a device the accepted set does not list: never applied, never trusted. The link
    /// keeps its set and shows "needs verification" (`contacts-v1.md` §3.3 step 3).
    NoContinuity,
}

impl IgnoredReason {
    pub fn code(self) -> &'static str {
        match self {
            IgnoredReason::NoContinuity => "no_continuity",
        }
    }
}

/// Why a link is suspended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuspendedReason {
    /// Two statements with the same `n` and different bytes, both signed by accepted devices.
    Fork,
}

impl SuspendedReason {
    pub fn code(self) -> &'static str {
        match self {
            SuspendedReason::Fork => "fork",
        }
    }
}

/// What a statement did to a link (`contacts-v1.md` §3.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetOutcome {
    /// The statement replaces the accepted set (or is the first one). New devices are trusted.
    Accepted(AcceptedSet),
    /// The same statement again: no change.
    Noop,
    /// Older than the accepted set: a replay, ignored whoever signed it.
    Stale,
    /// Not applied and never trusted: no continuity. Not a suspension.
    Ignored(IgnoredReason),
    /// A fork: the link is suspended (fail closed) until [`heal`] or a new exchange. `other` is
    /// the second branch (the statement that was just received), to be kept next to the accepted
    /// set.
    Suspended {
        reason: SuspendedReason,
        other: AcceptedSet,
    },
}

impl SetOutcome {
    /// The name the vectors give to the outcome: `accepted`, `noop`, `stale`,
    /// `ignored:no_continuity` or `suspended:fork`.
    pub fn tag(&self) -> String {
        match self {
            SetOutcome::Accepted(_) => "accepted".into(),
            SetOutcome::Noop => "noop".into(),
            SetOutcome::Stale => "stale".into(),
            SetOutcome::Ignored(r) => format!("ignored:{}", r.code()),
            SetOutcome::Suspended { reason, .. } => format!("suspended:{}", reason.code()),
        }
    }
}

/// Reads and verifies `wire` as a statement of `space_id` (§3.3 step 1).
fn read_for_space(space_id: &[u8; 16], wire: &[u8]) -> Result<DeviceSet> {
    let s = DeviceSet::from_bytes(wire)?;
    s.verify_signature()?;
    if &s.space_id != space_id {
        return Err(CoreError::SpaceMismatch);
    }
    Ok(s)
}

/// Decides what the statement `wire` does to a link (`contacts-v1.md` §3.3).
///
/// # Never call this on a suspended link
///
/// `prev` is the accepted set of a link that is **active**. A suspended link (after
/// [`SetOutcome::Suspended`]) has no accepted set: it has two branches, and it is resumed only by
/// [`heal`], which needs a signer listed by **both** of them. Calling `accept` with one branch as
/// `prev` would let a device of that branch alone resume the link with any higher `n`, which is
/// exactly what a fork forbids. Keep the state in a [`LinkTrust`] and call
/// [`LinkTrust::apply`], which routes to the right function.
///
/// * `space_id`, `anchor`: the pins of the link;
/// * `prev`: the accepted set, or `None` when the statement comes from the contact exchange (§4.4):
///   its signer must then be the anchor (`untrusted_signer`).
///
/// Every entry of an accepted statement is trusted (§3.4): a new device of the contact needs no
/// action of the user, continuity from the anchor vouches for it.
///
/// Order, once the statement is read and verified (`malformed_statement`, `invalid_signature`,
/// `space_mismatch`): replays are judged first, whoever signed them; then continuity; then a fork;
/// then the replacement of the accepted set. The caller applies the outcome and persists it.
pub fn accept(
    space_id: &[u8; 16],
    anchor: &[u8; 32],
    prev: Option<&AcceptedSet>,
    wire: &[u8],
) -> Result<SetOutcome> {
    let s = read_for_space(space_id, wire)?;
    let Some(a) = prev else {
        if s.signer != *anchor {
            return Err(CoreError::UntrustedSigner);
        }
        return Ok(SetOutcome::Accepted(AcceptedSet::build(&s)));
    };
    // Step 2: replays first, whoever signed them.
    if s.n < a.n {
        return Ok(SetOutcome::Stale);
    }
    if s.n == a.n && a.wire == s.wire {
        return Ok(SetOutcome::Noop);
    }
    // Step 3: continuity.
    if !a.lists(&s.signer) {
        return Ok(SetOutcome::Ignored(IgnoredReason::NoContinuity));
    }
    let next = AcceptedSet::build(&s);
    // Step 4: same `n`, different bytes, signed by an accepted device.
    if s.n == a.n {
        return Ok(SetOutcome::Suspended {
            reason: SuspendedReason::Fork,
            other: next,
        });
    }
    // Step 6: a newer statement replaces the set.
    Ok(SetOutcome::Accepted(next))
}

/// What a link trusts for the other person's devices: one accepted set, or, after a fork, the two
/// branches it is suspended on (`contacts-v1.md` §3.3). Fail closed: a suspended link trusts no
/// device ([`LinkTrust::accepted`] is `None`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTrust {
    Active(AcceptedSet),
    Suspended { a: AcceptedSet, b: AcceptedSet },
}

impl LinkTrust {
    /// The accepted set, or `None` while suspended.
    pub fn accepted(&self) -> Option<&AcceptedSet> {
        match self {
            LinkTrust::Active(a) => Some(a),
            LinkTrust::Suspended { .. } => None,
        }
    }

    pub fn is_suspended(&self) -> bool {
        matches!(self, LinkTrust::Suspended { .. })
    }

    /// Applies a statement received after the exchange: [`accept`] while active, [`heal`] while
    /// suspended. Returns the new state and the outcome. Only an accepted statement (or a fork)
    /// changes the state; every other outcome returns the state unchanged. Statements that come
    /// from the exchange itself use [`accept`] with no `prev`.
    pub fn apply(
        &self,
        space_id: &[u8; 16],
        anchor: &[u8; 32],
        wire: &[u8],
    ) -> Result<(LinkTrust, SetOutcome)> {
        match self {
            LinkTrust::Active(a) => {
                let outcome = accept(space_id, anchor, Some(a), wire)?;
                let next = match &outcome {
                    SetOutcome::Accepted(set) => LinkTrust::Active(set.clone()),
                    SetOutcome::Suspended { other, .. } => LinkTrust::Suspended {
                        a: a.clone(),
                        b: other.clone(),
                    },
                    _ => self.clone(),
                };
                Ok((next, outcome))
            }
            LinkTrust::Suspended { a, b } => {
                let outcome = heal(space_id, a, b, wire)?;
                let next = match &outcome {
                    SetOutcome::Accepted(set) => LinkTrust::Active(set.clone()),
                    _ => self.clone(),
                };
                Ok((next, outcome))
            }
        }
    }
}

/// Heals a fork between the branches `a` and `b` (`contacts-v1.md` §3.3 step 5): a valid statement
/// with `n` above both, signed by a device that **both** branches list, resumes the link with that
/// statement as the accepted set; every entry is trusted (§3.4).
///
/// Anything else does not heal: `n` not above both is [`SetOutcome::Stale`], a signer missing from
/// one branch is [`SetOutcome::Ignored`] (`no_continuity`). The vectors call these two
/// `error:stale` and `error:no_continuity`.
pub fn heal(
    space_id: &[u8; 16],
    a: &AcceptedSet,
    b: &AcceptedSet,
    wire: &[u8],
) -> Result<SetOutcome> {
    let s = read_for_space(space_id, wire)?;
    if s.n <= a.n.max(b.n) {
        return Ok(SetOutcome::Stale);
    }
    if !(a.lists(&s.signer) && b.lists(&s.signer)) {
        return Ok(SetOutcome::Ignored(IgnoredReason::NoContinuity));
    }
    Ok(SetOutcome::Accepted(AcceptedSet::build(&s)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bytes of `spec/vectors/contacts-v1/device-set.json` (`statements.set1`) are read, and
    /// the cases that are about the statement alone give the codes of the vectors.
    #[test]
    fn the_vectors_of_the_device_set_are_read_as_written() {
        let raw = include_str!("../../../../spec/vectors/contacts-v1/device-set.json");
        let v: serde_json::Value = serde_json::from_str(raw).unwrap();
        for case in v["cases"].as_array().unwrap() {
            let id = case["id"].as_str().unwrap();
            let want = case["expect"].as_str().unwrap();
            let wire = hex::decode(case["statement"].as_str().unwrap()).unwrap();
            let got =
                match DeviceSet::from_bytes(&wire).and_then(|s| s.verify_signature().map(|()| s)) {
                    Ok(s)
                        if s.space_id
                            == uuid::Uuid::parse_str(case["space_id"].as_str().unwrap())
                                .unwrap()
                                .into_bytes() =>
                    {
                        "ok"
                    }
                    Ok(_) => "error:space_mismatch",
                    Err(CoreError::InvalidSignature) => "error:invalid_signature",
                    Err(_) => "error:malformed_statement",
                };
            // The vector says what a *contact* does; here only the statement-level outcomes count.
            let statement_level = match want {
                "accepted"
                | "noop"
                | "stale"
                | "ignored:no_continuity"
                | "suspended:fork"
                | "error:untrusted_signer" => "ok",
                other => other,
            };
            assert_eq!(got, statement_level, "{id}");
        }
    }
}
