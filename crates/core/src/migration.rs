//! The signed declaration that the space moved to another relay (`docs/relay-migration.md`,
//! `spec/api-v1.md` §7.10).
//!
//! It travels as an encrypted *item-state event* ([`crate::seal_item_state`]) on the **old**
//! relay: the relay sees neither the new address nor who is concerned, and a reader that does
//! not know this state kind keeps it raw without any effect (spec §8.8.2, step 6).
//!
//! A verified declaration never moves a device by itself. It is only shown to the user, with
//! the whole address, and applied when they confirm.

use crate::crypto::{format_uuid, labels, parse_uuid, to_array, Reader, Writer};
use crate::device::{verify_signature, DeviceKeys, TrustStore, PUBLIC_KEY_LEN, SIGNATURE_LEN};
use crate::error::{CoreError, Result};
use crate::pin::ItemStateWire;
use crate::relay_url::check_relay_url;

/// Version of the wire form of a [`RelayMigration`].
pub const RELAY_MIGRATION_VERSION: u8 = 1;
/// Longest relay URL a declaration carries, in bytes.
pub const RELAY_MIGRATION_URL_MAX_LEN: usize = 512;

/// The canonical form of the URL of a relay one can migrate to: the rules of a relay the user
/// types or scans (ASCII host, no user information, query or fragment), and `https` only.
pub(crate) fn canonical_relay_url(url: &str) -> Result<String> {
    let base = check_relay_url(url)?;
    if !base.tls {
        return Err(CoreError::input("the relay URL must be https://"));
    }
    if base.url.len() > RELAY_MIGRATION_URL_MAX_LEN {
        return Err(CoreError::input("relay URL: too long"));
    }
    Ok(base.url)
}

/// "The space `space_id` now lives at `new_relay_url`", signed by a member device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayMigration {
    pub version: u8,
    pub space_id: [u8; 16],
    /// Strictly increasing: a device applies a declaration only if this is above the last one
    /// it applied (anti-rollback).
    pub migration_epoch: u32,
    /// Canonical `https://host[:port][/prefix]`.
    pub new_relay_url: String,
    pub issued_at_ms: u64,
    /// Ed25519 public key of the signer.
    pub issued_by: [u8; PUBLIC_KEY_LEN],
    pub signature: [u8; SIGNATURE_LEN],
}

impl RelayMigration {
    fn tbs(&self) -> Result<Vec<u8>> {
        if self.version != RELAY_MIGRATION_VERSION {
            return Err(CoreError::statement("relay migration: unknown version"));
        }
        if self.migration_epoch == 0 {
            return Err(CoreError::statement("relay migration: epoch 0"));
        }
        // Only the canonical spelling is signed and read: what is shown is what is used.
        if canonical_relay_url(&self.new_relay_url).ok().as_deref()
            != Some(self.new_relay_url.as_str())
        {
            return Err(CoreError::statement("relay migration: invalid relay URL"));
        }
        let url_len = u16::try_from(self.new_relay_url.len())
            .map_err(|_| CoreError::statement("relay migration: URL too long"))?;
        let mut w = Writer::labeled(labels::SIG_RELAY_MIGRATION);
        w.u8(self.version)
            .bytes(&self.space_id)
            .u32(self.migration_epoch)
            .u16(url_len)
            .bytes(self.new_relay_url.as_bytes())
            .u64(self.issued_at_ms)
            .bytes(&self.issued_by);
        Ok(w.finish())
    }

    /// Wire form `TBS || signature`.
    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let mut out = self.tbs()?;
        out.extend_from_slice(&self.signature);
        Ok(out)
    }

    /// Parses the wire form (does not verify the signature). Strict: a canonical `https` URL,
    /// nothing after the signature.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let mut r = Reader::new(bytes);
        r.expect_label(labels::SIG_RELAY_MIGRATION)?;
        let version = r.u8()?;
        if version != RELAY_MIGRATION_VERSION {
            return Err(CoreError::statement("relay migration: unknown version"));
        }
        let space_id: [u8; 16] = r.array()?;
        let migration_epoch = r.u32()?;
        let url_len = usize::from(r.u16()?);
        if url_len > RELAY_MIGRATION_URL_MAX_LEN {
            return Err(CoreError::statement("relay migration: URL too long"));
        }
        let new_relay_url = std::str::from_utf8(r.take(url_len)?)
            .map_err(|_| CoreError::statement("relay migration: URL is not UTF-8"))?
            .to_owned();
        let issued_at_ms = r.u64()?;
        let issued_by: [u8; PUBLIC_KEY_LEN] = r.array()?;
        let signature: [u8; SIGNATURE_LEN] = to_array(r.take(SIGNATURE_LEN)?, "signature")?;
        if r.remaining() != 0 {
            return Err(CoreError::statement("trailing bytes"));
        }
        let out = Self {
            version,
            space_id,
            migration_epoch,
            new_relay_url,
            issued_at_ms,
            issued_by,
            signature,
        };
        // The same checks as when writing (epoch, URL).
        out.tbs()?;
        Ok(out)
    }

    /// Verifies the signature against `issued_by` only. Devices must use
    /// [`TrustStore::verify_relay_migration`].
    pub fn verify_signature(&self) -> Result<()> {
        verify_signature(&self.issued_by, &self.tbs()?, &self.signature)
    }

    /// The version byte of a wire form that carries the label of a relay migration.
    pub(crate) fn wire_version(bytes: &[u8]) -> Option<u8> {
        let mut r = Reader::new(bytes);
        r.expect_label(labels::SIG_RELAY_MIGRATION).ok()?;
        r.u8().ok()
    }
}

impl ItemStateWire for RelayMigration {
    fn wire_bytes(&self) -> Result<Vec<u8>> {
        self.to_bytes()
    }
}

impl DeviceKeys {
    /// Signs a declaration. `new_relay_url` is put in its canonical form; `InvalidInput` when
    /// it is not an `https` relay.
    pub fn sign_relay_migration(
        &self,
        space_id: &str,
        migration_epoch: u32,
        new_relay_url: &str,
        issued_at_ms: u64,
    ) -> Result<RelayMigration> {
        let mut m = RelayMigration {
            version: RELAY_MIGRATION_VERSION,
            space_id: parse_uuid(space_id, "space id")?,
            migration_epoch,
            new_relay_url: canonical_relay_url(new_relay_url)?,
            issued_at_ms,
            issued_by: self.ed_public(),
            signature: [0; SIGNATURE_LEN],
        };
        m.signature = to_array(&self.sign(&m.tbs()?), "signature")?;
        Ok(m)
    }
}

impl TrustStore {
    /// Verifies a declaration: same space (`space_mismatch`), signer trusted and not revoked
    /// (`untrusted_signer` / `revoked_device`), signature (`invalid_signature`). The
    /// anti-rollback rule on `migration_epoch` belongs to the caller, who keeps the last one.
    pub fn verify_relay_migration(&self, m: &RelayMigration) -> Result<()> {
        if format_uuid(&m.space_id) != self.space_id() {
            return Err(CoreError::SpaceMismatch);
        }
        self.require_signer(&m.issued_by)?;
        m.verify_signature()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pin::{seal_item_state, seal_item_state_raw, ItemStateKind};
    use crate::{open_item_state, SpaceKey};

    const SPACE: &str = "11111111-1111-4111-8111-111111111111";
    const OTHER_SPACE: &str = "33333333-3333-4333-8333-333333333333";
    const URL: &str = "https://relay2.example.org:8443/tomi";

    fn stores() -> (DeviceKeys, DeviceKeys, TrustStore) {
        let a = DeviceKeys::generate().unwrap();
        let b = DeviceKeys::generate().unwrap();
        let mut tb = TrustStore::new(SPACE, &b.public(), 1).unwrap();
        tb.add_verified_peer(&a.public()).unwrap();
        (a, b, tb)
    }

    #[test]
    fn roundtrip_and_canonical_url() {
        let (a, _b, tb) = stores();
        let m = a
            .sign_relay_migration(SPACE, 7, "HTTPS://Relay2.Example.org:443/tomi/", 42)
            .unwrap();
        assert_eq!(m.new_relay_url, "https://relay2.example.org/tomi");
        let bytes = m.to_bytes().unwrap();
        assert!(bytes.starts_with(b"tomi/v1/sig/relay-migration\0\x01"));
        let back = RelayMigration::from_bytes(&bytes).unwrap();
        assert_eq!(back, m);
        tb.verify_relay_migration(&back).unwrap();

        let key = SpaceKey::generate(1).unwrap();
        let eid = crate::new_item_id().unwrap();
        let env = seal_item_state(&m, &eid, &key).unwrap();
        // The relay sees nothing of the new address.
        assert!(!env.windows(6).any(|w| w == b"relay2"));
        let opened = open_item_state(&env, &eid, &key).unwrap();
        assert_eq!(opened.state, ItemStateKind::RelayMigration(Box::new(m)));
    }

    #[test]
    fn a_later_version_is_an_unknown_state() {
        let key = SpaceKey::generate(1).unwrap();
        let env = seal_item_state_raw(
            b"tomi/v1/sig/relay-migration\0\x02whatever",
            &[3; 16],
            &key,
            &[4; 24],
        )
        .unwrap();
        let o = open_item_state(&env, &format_uuid(&[3; 16]), &key).unwrap();
        assert_eq!(o.state, ItemStateKind::Unknown);
    }

    #[test]
    fn signature_and_signer() {
        let (a, b, mut tb) = stores();
        let m = a.sign_relay_migration(SPACE, 1, URL, 1).unwrap();
        tb.verify_relay_migration(&m).unwrap();

        for forge in [
            |m: &mut RelayMigration| m.migration_epoch = 2,
            |m: &mut RelayMigration| m.new_relay_url = "https://evil.example.org".into(),
            |m: &mut RelayMigration| m.issued_at_ms += 1,
            |m: &mut RelayMigration| m.signature[0] ^= 1,
        ] {
            let mut forged = m.clone();
            forge(&mut forged);
            assert_eq!(
                tb.verify_relay_migration(&forged).unwrap_err(),
                CoreError::InvalidSignature
            );
        }
        let elsewhere = a.sign_relay_migration(OTHER_SPACE, 1, URL, 1).unwrap();
        assert_eq!(
            tb.verify_relay_migration(&elsewhere).unwrap_err(),
            CoreError::SpaceMismatch
        );
        let stranger = DeviceKeys::generate().unwrap();
        let s = stranger.sign_relay_migration(SPACE, 1, URL, 1).unwrap();
        assert_eq!(
            tb.verify_relay_migration(&s).unwrap_err(),
            CoreError::UntrustedSigner
        );
        let rotation = tb
            .create_rotation(&b, &[a.ed_public().to_vec()], 2)
            .unwrap()
            .rotation;
        tb.apply_rotation(&rotation, &b).unwrap();
        assert_eq!(
            tb.verify_relay_migration(&m).unwrap_err(),
            CoreError::RevokedDevice
        );
    }

    #[test]
    fn bad_urls_and_malformed_bytes_are_refused() {
        let (a, _b, _tb) = stores();
        for url in [
            "",
            "relay.example.org",
            "http://relay.example.org",
            "http://localhost:8080",
            "https://user@relay.example.org",
            "https://relay.example.org/?q=1",
            "https://relay.exämple.org",
        ] {
            assert!(
                a.sign_relay_migration(SPACE, 1, url, 1).is_err(),
                "{url} accepted"
            );
        }
        assert!(a
            .sign_relay_migration(
                SPACE,
                1,
                &format!("https://r.example.org/{}", "a".repeat(600)),
                1
            )
            .is_err());
        assert!(a.sign_relay_migration(SPACE, 0, URL, 1).is_err());

        let good = a.sign_relay_migration(SPACE, 1, URL, 1).unwrap();
        // A statement that carries another spelling of a relay is not read.
        let mut other = good.clone();
        other.new_relay_url = "https://Relay2.example.org".into();
        assert!(other.to_bytes().is_err());
        let bytes = good.to_bytes().unwrap();
        for bad in [
            bytes[..bytes.len() - 1].to_vec(),
            [bytes.clone(), vec![0]].concat(),
        ] {
            assert!(RelayMigration::from_bytes(&bad).is_err());
        }
    }
}
