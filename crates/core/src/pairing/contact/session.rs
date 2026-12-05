//! Channel identifier, engagement, key derivation and the confirmation phase of a contact exchange
//! (`spec/contacts-v1.md` §4.2, §4.3, §4.6).
//!
//! The purpose is bound into the transcript twice: through the labels used here (`CI`, `ADa`,
//! `ADb` and the HKDF infos all differ from pairing, so a pairing session and a contact session
//! that use the same code, `sid`, `ya` and `yb` derive different keys), and through the frame
//! version byte (`frame`). It is never an optional tag.

use zeroize::Zeroizing;

use super::super::cpace::{self, ISK_LEN};
use super::super::info::Sas;
use super::super::session::{SessionKeys, SID_LEN};
use super::super::tlv::{Fields, Writer};
use super::frame::{self, FrameKind, CONTACT_VERSION};
use super::hello::{Own, PeerHello};
use super::{weaker_level, ContactOutcome, ContactPrompt};
use crate::contacts::{pin, safety_code, VerificationLevel};
use crate::crypto::{hkdf_key, hkdf_sha256, labels, sha256};
use crate::error::{ContactError, CoreError, Result};

/// Tag of the `Confirm` body (`contacts-v1.md` §4.4): one byte, `0x01`.
const T_CONFIRM: u8 = 0x01;

/// `CI = lv_cat("tomi/contact/v1/xchg-ci", relay_authority, channel_id)`.
pub(super) fn channel_identifier(relay_authority: &str, channel_id: &str) -> Vec<u8> {
    cpace::lv_cat(&[
        labels::CONTACT_XCHG_CI,
        relay_authority.as_bytes(),
        channel_id.as_bytes(),
    ])
}

/// `AD = label || 0x00 || u8(CONTACT_VERSION)`.
fn associated_data(label: &[u8]) -> Vec<u8> {
    let mut ad = label.to_vec();
    ad.push(0);
    ad.push(CONTACT_VERSION);
    ad
}

/// `ADa` (inviter).
pub(super) fn ad_inviter() -> Vec<u8> {
    associated_data(labels::CONTACT_XCHG_INVITER)
}

/// `ADb` (joiner).
pub(super) fn ad_joiner() -> Vec<u8> {
    associated_data(labels::CONTACT_XCHG_JOINER)
}

/// `commit = SHA-256("tomi/contact/v1/xchg-commit" || 0x00 || sid || Ya)` (§4.3).
pub(super) fn commitment(sid: &[u8; SID_LEN], ya: &[u8; cpace::POINT_LEN]) -> [u8; 32] {
    sha256(&[labels::CONTACT_XCHG_COMMIT, &[0u8], sid, ya])
}

/// `K_I`, `K_J` and the SAS from `ISK` (§4.3).
///
/// ```text
/// K_I = HKDF(∅, ISK, "tomi/contact/v1/hkdf/xchg-inviter", 32)
/// K_J = HKDF(∅, ISK, "tomi/contact/v1/hkdf/xchg-joiner", 32)
/// SAS = u64be(HKDF(∅, ISK, "tomi/contact/v1/hkdf/xchg-sas", 8)) mod 1 000 000
/// ```
pub(super) fn derive(isk: &[u8; ISK_LEN]) -> Result<(SessionKeys, Sas)> {
    let inviter = hkdf_key(None, isk, labels::CONTACT_HKDF_XCHG_INVITER)?;
    let joiner = hkdf_key(None, isk, labels::CONTACT_HKDF_XCHG_JOINER)?;
    let s8 = hkdf_sha256(None, isk, labels::CONTACT_HKDF_XCHG_SAS, 8)?;
    let mut s8_arr: Zeroizing<[u8; 8]> = Zeroizing::new([0u8; 8]);
    if s8.len() != 8 {
        return Err(CoreError::Internal {
            reason: "sas derivation length".into(),
        });
    }
    s8_arr.copy_from_slice(s8.as_slice());
    let value = u64::from_be_bytes(*s8_arr) % Sas::MODULUS;
    // `value` is below 10^6: it fits a u32.
    let sas = Sas::new(u32::try_from(value).map_err(|_| CoreError::Internal {
        reason: "sas range".into(),
    })?);
    Ok((SessionKeys { inviter, joiner }, sas))
}

/// What a machine keeps from the moment the peer's `ContactHello` was read until the exchange is
/// over: the session keys (only the two `Confirm` frames are left to seal and open), what the user
/// is shown, and the two confirmations.
///
/// A side sends its confirm frame **only after its user confirmed** the verification, and the link
/// exists on a side only when it has **sent and received** one (§4.4). The two can come in either
/// order: the peer may confirm before this user did.
pub(super) struct Confirmation {
    keys: SessionKeys,
    sid: [u8; SID_LEN],
    /// The confirm frame this side writes (`InviterConfirm` for the inviter, `JoinerConfirm`).
    own: FrameKind,
    /// The confirm frame this side reads.
    peer: FrameKind,
    prompt: ContactPrompt,
    outcome: Option<ContactOutcome>,
    user_confirmed: bool,
    peer_confirmed: bool,
}

impl Confirmation {
    /// Both hellos were read: what the user is shown and what the runtime gets, from the two
    /// pins, the two declared modes and the two reverify flags. `inviter` says which side this is.
    pub(super) fn settle(
        keys: SessionKeys,
        sid: [u8; SID_LEN],
        inviter: bool,
        own: &Own,
        peer: PeerHello,
        sas: Sas,
    ) -> Self {
        let own_pin = pin(&own.space_id(), &own.anchor());
        let peer_pin = pin(&peer.space_id, &peer.anchor);
        let safety = safety_code(&own_pin, &peer_pin);
        let level = weaker_level(own.mode(), peer.mode);
        let reverify = own.reverify_toward(&peer.space_id, &peer.anchor) || peer.reverify;
        let prompt = ContactPrompt {
            sas,
            safety_code: safety.clone(),
            presented_name: peer.name.clone(),
            level,
            reverify,
            // A remote re-verification compares the full safety code aloud (§4.6).
            full_code_required: reverify && level == VerificationLevel::Remote,
            peer_space_id: peer.space_id,
            peer_anchor: peer.anchor,
            peer_device_count: peer.accepted.entries.len(),
        };
        let outcome = ContactOutcome {
            peer_space_id: peer.space_id,
            peer_anchor: peer.anchor,
            accepted_set: peer.accepted,
            presented_name: peer.name,
            level,
            reverify,
            safety_code: safety,
        };
        let (own, peer) = if inviter {
            (FrameKind::InviterConfirm, FrameKind::JoinerConfirm)
        } else {
            (FrameKind::JoinerConfirm, FrameKind::InviterConfirm)
        };
        Self {
            keys,
            sid,
            own,
            peer,
            prompt,
            outcome: Some(outcome),
            user_confirmed: false,
            peer_confirmed: false,
        }
    }

    pub(super) fn prompt(&self) -> &ContactPrompt {
        &self.prompt
    }

    /// Both confirm frames were sent and received: the link may be created.
    pub(super) fn is_done(&self) -> bool {
        self.user_confirmed && self.peer_confirmed
    }

    /// The frame type this side expects next from the peer, if it has not been received yet.
    pub(super) fn expects(&self, kind: FrameKind) -> bool {
        !self.peer_confirmed && kind == self.peer
    }

    /// The user on this device confirmed (§4.6). Returns the confirm frame to deposit.
    ///
    /// Nothing is sent, and the state does not change, when the rule of §4.6 is not met: a remote
    /// re-verification needs the **full** safety code compared aloud, and six digits are not enough
    /// (`full_code_required`).
    pub(super) fn confirm(&mut self, full_code_compared: bool) -> Result<Vec<u8>> {
        if self.user_confirmed {
            return Err(CoreError::input("already confirmed"));
        }
        if self.prompt.full_code_required && !full_code_compared {
            return Err(CoreError::Contact(ContactError::FullCodeRequired));
        }
        let mut w = Writer::new();
        w.put(T_CONFIRM, &[0x01])?;
        let body = Zeroizing::new(w.finish());
        let boxed = frame::seal_body(&self.keys, self.own, &self.sid, &body)?;
        let out = frame::encode(self.own, &boxed)?;
        self.user_confirmed = true;
        Ok(out)
    }

    /// The peer's confirm frame (`payload` is its box). Anything but tag `0x01` = `0x01` is a
    /// failure: the peer confirms by sending the frame, there is no way to refuse by it.
    pub(super) fn on_peer_confirm(&mut self, payload: &[u8]) -> Result<()> {
        let body = frame::open_body(&self.keys, self.peer, &self.sid, payload)?;
        let fields = Fields::parse(&body)?;
        if fields.required::<1>(T_CONFIRM)? != [0x01] {
            return Err(CoreError::PairingFailed);
        }
        self.peer_confirmed = true;
        Ok(())
    }

    /// The result of a finished exchange. `None` until both confirmations happened, or once taken.
    pub(super) fn take_outcome(&mut self) -> Option<ContactOutcome> {
        if self.is_done() {
            self.outcome.take()
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ci_and_associated_data_match_the_vector() {
        // exchange.json values: relay.example.org, channel 4821.
        let ci = channel_identifier("relay.example.org", "4821");
        assert_eq!(
            hex::encode(&ci),
            "17746f6d692f636f6e746163742f76312f786368672d6369\
             1172656c61792e6578616d706c652e6f7267\
             0434383231"
        );
        assert_eq!(
            hex::encode(ad_inviter()),
            "746f6d692f636f6e746163742f76312f786368672d696e766974657200c1"
        );
        assert_eq!(
            hex::encode(ad_joiner()),
            "746f6d692f636f6e746163742f76312f786368672d6a6f696e657200c1"
        );
    }

    #[test]
    fn commitment_is_a_hash_of_the_contact_label_sid_and_ya() {
        let sid = [7u8; 16];
        let ya = [9u8; 32];
        let mut m = b"tomi/contact/v1/xchg-commit".to_vec();
        m.push(0);
        m.extend_from_slice(&sid);
        m.extend_from_slice(&ya);
        assert_eq!(commitment(&sid, &ya), sha256(&[&m]));
        assert_ne!(commitment(&sid, &ya), commitment(&[8u8; 16], &ya));
        assert_ne!(commitment(&sid, &ya), commitment(&sid, &[8u8; 32]));
    }

    #[test]
    fn derivation_is_not_the_one_of_pairing() {
        let isk = [0x42u8; ISK_LEN];
        let (keys, sas) = derive(&isk).unwrap();
        let (pairing_keys, pairing_sas) = super::super::super::session::derive(&isk).unwrap();
        assert_ne!(*keys.inviter, *keys.joiner);
        assert_ne!(*keys.inviter, *pairing_keys.inviter);
        assert_ne!(*keys.joiner, *pairing_keys.joiner);
        assert!(sas.value() < 1_000_000);
        // The SAS of the two protocols come from different labels (equal with probability 1e-6).
        assert_ne!(sas, pairing_sas);
    }
}
