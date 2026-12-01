//! Contact exchange frames: header, sealing and opening (`spec/contacts-v1.md` §4.3, §4.4).
//!
//! ```text
//! frame    = u8(CONTACT_VERSION = 0xC1) || u8(type) || payload
//! nonce(n) = zero_bytes(20) || u32be(n)
//! AAD(t)   = "tomi/contact/v1/aad/xchg" || 0x00 || u8(CONTACT_VERSION) || u8(t) || sid
//! box      = XC_Seal(K_dir, nonce(n), AAD(t), body)
//! ```
//!
//! Same layout and same size limit as `pairing::frame`, but its own version byte, its own AAD
//! label and **six** frame types: there is no `provision` and no acknowledgement of a batch, and a
//! type above `0x06` is a failure. A pairing machine reading a frame of version `0xC1` fails on it
//! (`pairing_unsupported` when it is the first one), and a contact machine fails on version `1`:
//! neither can be driven by the frames of the other.
//!
//! The deterministic nonces are the same assumed exception as in pairing: `K_I` and `K_J` belong to
//! one session (fresh `ya`, `yb`) and each seals at most two frames of distinct types.

use zeroize::Zeroizing;

use super::super::frame::{nonce, Direction, HEADER_LEN, MAX_FRAME_LEN, TAG_LEN};
use super::super::session::{SessionKeys, SID_LEN};
use crate::crypto::{aead_open, aead_seal, labels, KEY_LEN};
use crate::error::{CoreError, Result};

/// Version byte of the contact exchange frames (`CONTACT_VERSION`).
pub const CONTACT_VERSION: u8 = crate::contacts::CONTACT_VERSION;

/// Length of `AAD(t)`.
const AAD_LEN: usize = labels::CONTACT_AAD_XCHG.len() + 1 + 1 + 1 + SID_LEN;

/// The six frame types of a contact exchange.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameKind {
    /// I -> J: `sid`, engagement on `Ya`.
    Commit = 0x01,
    /// J -> I: `Yb`.
    Share = 0x02,
    /// I -> J: `Ya` and the sealed inviter `ContactHello`.
    Reveal = 0x03,
    /// J -> I: the sealed joiner `ContactHello`.
    JoinerHello = 0x04,
    /// J -> I: the user on J confirmed the verification.
    JoinerConfirm = 0x05,
    /// I -> J: the user on I confirmed the verification.
    InviterConfirm = 0x06,
}

impl FrameKind {
    /// The kind of a type byte; `None` for everything else (a contact reader fails on it).
    pub fn from_byte(b: u8) -> Option<Self> {
        Some(match b {
            0x01 => Self::Commit,
            0x02 => Self::Share,
            0x03 => Self::Reveal,
            0x04 => Self::JoinerHello,
            0x05 => Self::JoinerConfirm,
            0x06 => Self::InviterConfirm,
            _ => return None,
        })
    }

    /// The type byte.
    pub fn byte(self) -> u8 {
        self as u8
    }

    /// Key and counter `n` of a sealed frame (`contacts-v1.md` §4.4); `None` for the two frames
    /// that travel in clear.
    pub(super) fn sealing(self) -> Option<(Direction, u32)> {
        match self {
            Self::Commit | Self::Share => None,
            Self::Reveal => Some((Direction::FromInviter, 0)),
            Self::InviterConfirm => Some((Direction::FromInviter, 1)),
            Self::JoinerHello => Some((Direction::FromJoiner, 0)),
            Self::JoinerConfirm => Some((Direction::FromJoiner, 1)),
        }
    }
}

/// `header || payload`, checked against the size limit of the relay.
pub(super) fn encode(kind: FrameKind, payload: &[u8]) -> Result<Vec<u8>> {
    let len = HEADER_LEN + payload.len();
    if len > MAX_FRAME_LEN {
        return Err(CoreError::PairingFailed);
    }
    let mut out = Vec::with_capacity(len);
    out.push(CONTACT_VERSION);
    out.push(kind.byte());
    out.extend_from_slice(payload);
    Ok(out)
}

/// Splits a received frame into its type byte and payload.
///
/// `first` is true for the first frame this side receives: a version other than `0xC1` there is
/// `pairing_unsupported` (it is a pairing frame, or a newer protocol); in a later frame it is a
/// protocol violation (`contacts-v1.md` §4.4).
pub(super) fn split(frame: &[u8], first: bool) -> Result<(u8, &[u8])> {
    let [version, kind, payload @ ..] = frame else {
        return Err(CoreError::PairingFailed);
    };
    if frame.len() > MAX_FRAME_LEN {
        return Err(CoreError::PairingFailed);
    }
    if *version != CONTACT_VERSION {
        return Err(if first {
            CoreError::PairingUnsupported
        } else {
            CoreError::PairingFailed
        });
    }
    Ok((*kind, payload))
}

/// `AAD(t)`: binds a sealed body to its type, to the version and to the session.
pub(super) fn aad(kind: FrameKind, sid: &[u8; SID_LEN]) -> [u8; AAD_LEN] {
    let mut out = [0u8; AAD_LEN];
    let label = labels::CONTACT_AAD_XCHG;
    out[..label.len()].copy_from_slice(label);
    // out[label.len()] stays 0x00.
    out[label.len() + 1] = CONTACT_VERSION;
    out[label.len() + 2] = kind.byte();
    out[label.len() + 3..].copy_from_slice(sid);
    out
}

fn key_for(keys: &SessionKeys, direction: Direction) -> &[u8; KEY_LEN] {
    match direction {
        Direction::FromInviter => &keys.inviter,
        Direction::FromJoiner => &keys.joiner,
    }
}

/// `box = XC_Seal(K_dir, nonce(n), AAD(t), body)` for a sealed frame type.
pub(super) fn seal_body(
    keys: &SessionKeys,
    kind: FrameKind,
    sid: &[u8; SID_LEN],
    body: &[u8],
) -> Result<Vec<u8>> {
    let (direction, n) = kind.sealing().ok_or(CoreError::PairingFailed)?;
    aead_seal(key_for(keys, direction), &nonce(n), &aad(kind, sid), body)
        .map_err(|_| CoreError::PairingFailed)
}

/// Opens a `box`. Any failure is `pairing_failed`: after the PAKE, this is the key confirmation,
/// and a failure means the other side does not hold the same `ISK` (a wrong code, or a session of
/// another protocol, whose keys come from other labels).
pub(super) fn open_body(
    keys: &SessionKeys,
    kind: FrameKind,
    sid: &[u8; SID_LEN],
    boxed: &[u8],
) -> Result<Zeroizing<Vec<u8>>> {
    let (direction, n) = kind.sealing().ok_or(CoreError::PairingFailed)?;
    if boxed.len() < TAG_LEN {
        return Err(CoreError::PairingFailed);
    }
    aead_open(key_for(keys, direction), &nonce(n), &aad(kind, sid), boxed)
        .map(Zeroizing::new)
        .map_err(|_| CoreError::PairingFailed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> SessionKeys {
        SessionKeys {
            inviter: Zeroizing::new([1u8; KEY_LEN]),
            joiner: Zeroizing::new([2u8; KEY_LEN]),
        }
    }

    fn sid() -> [u8; SID_LEN] {
        std::array::from_fn(|i| i as u8)
    }

    #[test]
    fn aad_has_the_contact_label_and_version() {
        let a = aad(FrameKind::Reveal, &sid());
        assert_eq!(a.len(), 24 + 1 + 1 + 1 + 16);
        let mut want = b"tomi/contact/v1/aad/xchg".to_vec();
        want.extend_from_slice(&[0x00, 0xc1, 0x03]);
        want.extend_from_slice(&sid());
        assert_eq!(a.to_vec(), want);
    }

    #[test]
    fn six_types_only_and_each_sealed_type_has_its_own_key_and_counter() {
        use Direction::*;
        let all = [
            (FrameKind::Reveal, Some((FromInviter, 0))),
            (FrameKind::InviterConfirm, Some((FromInviter, 1))),
            (FrameKind::JoinerHello, Some((FromJoiner, 0))),
            (FrameKind::JoinerConfirm, Some((FromJoiner, 1))),
            (FrameKind::Commit, None),
            (FrameKind::Share, None),
        ];
        let mut used = std::collections::BTreeSet::new();
        for (kind, want) in all {
            assert_eq!(kind.sealing(), want);
            assert_eq!(FrameKind::from_byte(kind.byte()), Some(kind));
            if let Some((d, n)) = want {
                assert!(used.insert((d == FromInviter, n)));
            }
        }
        // Nothing above 0x06: there is no provision and no acknowledgement.
        assert_eq!(FrameKind::from_byte(0x00), None);
        for b in 0x07..=0xffu8 {
            assert_eq!(FrameKind::from_byte(b), None, "{b:#04x}");
        }
    }

    #[test]
    fn seal_open_round_trip_and_bindings() {
        let k = keys();
        let s = sid();
        let boxed = seal_body(&k, FrameKind::JoinerHello, &s, b"hello").unwrap();
        assert_eq!(boxed.len(), 5 + TAG_LEN);
        let opened = open_body(&k, FrameKind::JoinerHello, &s, &boxed).unwrap();
        assert_eq!(opened.as_slice(), b"hello");
        let other_sid = [9u8; SID_LEN];
        for result in [
            open_body(&k, FrameKind::JoinerConfirm, &s, &boxed),
            open_body(&k, FrameKind::JoinerHello, &other_sid, &boxed),
            open_body(&k, FrameKind::Reveal, &s, &boxed),
            open_body(&k, FrameKind::JoinerHello, &s, &boxed[..10]),
            open_body(&k, FrameKind::Commit, &s, &boxed),
        ] {
            assert_eq!(result.unwrap_err(), CoreError::PairingFailed);
        }
        assert!(seal_body(&k, FrameKind::Commit, &s, b"x").is_err());
    }

    #[test]
    fn split_checks_size_and_version() {
        let ok = encode(FrameKind::Share, &[7u8; 32]).unwrap();
        assert_eq!(ok.len(), 34);
        assert_eq!(split(&ok, true).unwrap(), (0x02, &[7u8; 32][..]));
        assert_eq!(split(&[], true).unwrap_err(), CoreError::PairingFailed);
        assert_eq!(split(&[0xc1], true).unwrap_err(), CoreError::PairingFailed);
        // A pairing frame: unsupported when first, a violation afterwards.
        let pairing = [1u8, 2, 0];
        assert_eq!(
            split(&pairing, true).unwrap_err(),
            CoreError::PairingUnsupported
        );
        assert_eq!(
            split(&pairing, false).unwrap_err(),
            CoreError::PairingFailed
        );
        let mut huge = vec![0xc1u8, 2];
        huge.resize(MAX_FRAME_LEN, 0);
        assert!(split(&huge, false).is_ok());
        huge.push(0);
        assert_eq!(split(&huge, false).unwrap_err(), CoreError::PairingFailed);
    }
}
