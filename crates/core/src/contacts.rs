//! Contacts and direct offers (`spec/contacts-v1.md`).
//!
//! Milestone 2 only needs what the **relay** decodes and verifies: the signed [`DeviceSet`] statement
//! of a space (§3.2). The rest of the contact protocol (exchange, offers, links) is added with the core
//! work of milestone 3, and checked against `spec/vectors/contacts-v1/`.

use crate::crypto::{to_array, Reader, Writer};
use crate::device::{split_signature, strictly_sorted, verify_signature, SIGNATURE_LEN};
use crate::error::{CoreError, Result};

/// `tomi/contact/v1/sig/device-set`, signed prefix of a [`DeviceSet`] (`contacts-v1.md` §2).
const SIG_DEVICE_SET: &[u8] = b"tomi/contact/v1/sig/device-set";
/// Largest statement a device accepts (`contacts-v1.md` §3.2).
pub const DEVICE_SET_MAX_ENTRIES: u32 = 64;
/// `n` and `issued_at_ms` are bounded by `2^53 - 1` like every counter of the protocol.
const JSON_INT_MAX: u64 = (1 << 53) - 1;

/// The entry flag of a device that can receive offers (`contacts-v1.md` §3.2, bit 0).
pub const FLAG_CONTACT_CAPABLE: u8 = 1;

/// One device of a [`DeviceSet`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceSetEntry {
    pub ed25519: [u8; 32],
    pub x25519: [u8; 32],
    /// Bit 0: contact-capable. Other bits are ignored by a reader.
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

#[cfg(test)]
mod tests {
    use super::*;

    /// The bytes of `spec/vectors/contacts-v1/device-set.json` (`statements.set1`) are read, and
    /// the cases that are about the statement alone give the codes of the vectors.
    #[test]
    fn the_vectors_of_the_device_set_are_read_as_written() {
        let raw = include_str!("../../../spec/vectors/contacts-v1/device-set.json");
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
