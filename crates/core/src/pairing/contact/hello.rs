//! `ContactHello`: what each person presents in a contact exchange (`spec/contacts-v1.md` §4.4).
//!
//! ```text
//! body = tlv*              tlv = u8(tag) || u16be(len) || value(len)
//! 0x01 space_id (16)    0x02 device_set (228..4323)    0x03 presented_name (1..256)
//! 0x04 mode (1)         0x05 reverify (1, optional)    0x06 session_proof (64)
//! ```
//!
//! The TLV rules are those of `pairing-v1.md` §6.2 (`tlv::Fields`): tags strictly increasing,
//! unknown `0x01`-`0x7F` ignored, **any** `0x80`+ tag critical (`pairing_unsupported`). **No tag
//! carries a key to join a space**: the tags above are the only ones read, and the critical range
//! is closed to everything else.
//!
//! The device set is a public statement, so on its own it proves nothing about the person in front
//! of you. `session_proof` is the signature of its signer, the **anchor**, over *this* session, this
//! sender's role and this space: a replayed statement, a statement of someone else, a proof made in
//! another session, with the other role, for another space or by another key all fail.

use super::super::tlv::{Fields, Writer};
use super::{ContactPresentation, ExistingLink, VerificationMode};
use crate::contacts::{
    accept, sanitize_name, AcceptedSet, DeviceSet, SetOutcome, VerificationLevel, LINK_MAX_DEVICES,
};
use crate::crypto::{labels, KEY_LEN};
use crate::device::{verify_signature, DeviceKeys, SIGNATURE_LEN};
use crate::error::{ContactError, CoreError, Result};
use zeroize::Zeroizing;

const T_SPACE_ID: u8 = 0x01;
const T_DEVICE_SET: u8 = 0x02;
const T_PRESENTED_NAME: u8 = 0x03;
const T_MODE: u8 = 0x04;
const T_REVERIFY: u8 = 0x05;
const T_SESSION_PROOF: u8 = 0x06;

/// `role` of the session proof of an inviter.
pub(super) const ROLE_INVITER: u8 = 0;
/// `role` of the session proof of a joiner.
pub(super) const ROLE_JOINER: u8 = 1;

/// A presented name: UTF-8, 1 to 64 characters, no control character (1 to 256 bytes on the
/// wire, which 64 characters never exceed). Blanks at the ends are the person's business.
pub fn is_valid_presented_name(s: &str) -> bool {
    (1..=256).contains(&s.len())
        && (1..=64).contains(&s.chars().count())
        && !s.chars().any(char::is_control)
}

/// What a session proof is bound to: the session and the role of its sender.
#[derive(Clone, Copy)]
pub(super) struct ProofContext {
    pub(super) sid: [u8; 16],
    pub(super) ya: [u8; KEY_LEN],
    pub(super) yb: [u8; KEY_LEN],
    /// `ROLE_INVITER` or `ROLE_JOINER`: the role of the **sender** of the hello.
    pub(super) sender_role: u8,
}

/// `"tomi/contact/v1/sig/xchg-proof" || 0x00 || u8(role) || sid || Ya || Yb || uuid16(space_id)`.
fn proof_message(space_id: &[u8; 16], ctx: &ProofContext) -> Vec<u8> {
    let mut m =
        Vec::with_capacity(labels::CONTACT_SIG_XCHG_PROOF.len() + 1 + 1 + 16 + 32 + 32 + 16);
    m.extend_from_slice(labels::CONTACT_SIG_XCHG_PROOF);
    m.push(0);
    m.push(ctx.sender_role);
    m.extend_from_slice(&ctx.sid);
    m.extend_from_slice(&ctx.ya);
    m.extend_from_slice(&ctx.yb);
    m.extend_from_slice(space_id);
    m
}

/// The presented name of the other person, for a screen: it goes through
/// [`sanitize_name`](crate::contacts::sanitize_name), so that bidirectional and other format
/// characters (U+202E and the like), path characters and runs of blanks never reach a request sheet
/// or a contact list. The wire rule ([`is_valid_presented_name`]) stays the one of the reference:
/// what is checked on the wire is not rewritten, only what is displayed.
pub fn presented_name_for_display(presented: &str) -> String {
    sanitize_name(presented)
}

/// What this side presents, checked: it is the anchor of its space (the signer of its device set).
///
/// Self-consistency only (see [`ContactPresentation`]): the runtime builds the presentation from its
/// stored space and `TrustStore` and requires a live session; "has a space" is not decided here.
pub(super) struct Own {
    /// A copy of the anchor's keys, to sign the session proof once `Ya` and `Yb` are known. Taken
    /// by [`encode_hello`](Self::encode_hello) and cleared by [`wipe`](Self::wipe).
    keys: Option<DeviceKeys>,
    device_set: DeviceSet,
    name: String,
    mode: VerificationMode,
    reverify: bool,
    existing_links: Vec<ExistingLink>,
}

impl Own {
    pub(super) fn new(keys: &DeviceKeys, presentation: ContactPresentation) -> Result<Self> {
        let ContactPresentation {
            device_set,
            presented_name,
            mode,
            reverify,
            existing_links,
        } = presentation;
        // The statement is the one this device just published, signed by itself: a device that is
        // not the signer cannot be the anchor, and a set that does not verify proves nothing.
        device_set.verify_signature()?;
        let anchor = keys.ed_public();
        if device_set.signer != anchor {
            return Err(CoreError::input(
                "contact: the device set must be signed by the presenting device",
            ));
        }
        let listed_x = device_set
            .entries
            .iter()
            .find(|e| e.ed25519 == anchor)
            .map(|e| e.x25519);
        if listed_x != Some(keys.x_public()) {
            return Err(CoreError::input(
                "contact: the device set lists another X25519 key for this device",
            ));
        }
        // A link record holds at most 32 devices of a person (§5.1): such a set cannot be linked.
        if device_set.entries.len() > LINK_MAX_DEVICES {
            return Err(CoreError::Contact(ContactError::DeviceSetTooLarge));
        }
        if !is_valid_presented_name(&presented_name) {
            return Err(CoreError::input("contact: invalid presented name"));
        }
        let ed = Zeroizing::new(keys.ed25519_seed());
        let x = Zeroizing::new(keys.x25519_secret());
        Ok(Self {
            keys: Some(DeviceKeys::from_secrets(&ed, &x)?),
            device_set,
            name: presented_name,
            mode,
            reverify,
            existing_links,
        })
    }

    /// The space of this device (the one of its device set).
    pub(super) fn space_id(&self) -> [u8; 16] {
        self.device_set.space_id
    }

    /// The Ed25519 key of the anchor: this device.
    pub(super) fn anchor(&self) -> [u8; 32] {
        self.device_set.signer
    }

    pub(super) fn mode(&self) -> VerificationMode {
        self.mode
    }

    /// What this side declared (tag `0x05` of a hello written before the peer is known).
    pub(super) fn reverify(&self) -> bool {
        self.reverify
    }

    /// Whether this side re-verifies with `peer_space` / `peer_anchor`: it declared it, or the
    /// peer's space is already linked and the link is suspended or pinned to another anchor.
    pub(super) fn reverify_toward(&self, peer_space: &[u8; 16], peer_anchor: &[u8; 32]) -> bool {
        self.reverify
            || self.existing_links.iter().any(|l| {
                &l.peer_space_id == peer_space && (l.suspended || &l.peer_anchor != peer_anchor)
            })
    }

    /// Erases the signing keys: the session proof is made once.
    pub(super) fn wipe(&mut self) {
        self.keys = None;
    }

    /// The `ContactHello` body, with the proof of the anchor key over `ctx`. `reverify` is the
    /// value of tag `0x05`. The keys are taken: a side presents once.
    pub(super) fn encode_hello(&mut self, ctx: &ProofContext, reverify: bool) -> Result<Vec<u8>> {
        let space_id = self.space_id();
        let keys = self.keys.take().ok_or_else(|| CoreError::Internal {
            reason: "contact hello already written".into(),
        })?;
        let proof = keys.sign(&proof_message(&space_id, ctx));
        let mut w = Writer::new();
        w.put(T_SPACE_ID, &space_id)?;
        w.put(T_DEVICE_SET, self.device_set.to_bytes())?;
        w.put(T_PRESENTED_NAME, self.name.as_bytes())?;
        w.put(T_MODE, &[self.mode.hello_mode()])?;
        if reverify {
            w.put(T_REVERIFY, &[0x01])?;
        }
        w.put(T_SESSION_PROOF, &proof)?;
        Ok(w.finish())
    }
}

impl std::fmt::Debug for Own {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Own").finish_non_exhaustive()
    }
}

/// A `ContactHello` that was read and verified.
pub(super) struct PeerHello {
    pub(super) space_id: [u8; 16],
    /// The anchor: the signer of the device set, which proved it holds the key in this session.
    pub(super) anchor: [u8; 32],
    /// The first accepted set of the link: every entry confirmed by the exchange (§3.4).
    pub(super) accepted: AcceptedSet,
    pub(super) name: String,
    pub(super) mode: VerificationLevel,
    pub(super) reverify: bool,
}

/// Reads the `ContactHello` of the other side (`contacts-v1.md` §4.4, reader rules).
///
/// Order (the reference of the vectors): structure and critical tags, the required tags and their
/// sizes, the name, the device set (§3.2) and its space against tag `0x01`, **`self_link`**, the
/// session proof, the optional flag. `ctx.sender_role` is the role of the *other* side.
pub(super) fn decode_hello(
    body: &[u8],
    own_space: &[u8; 16],
    ctx: &ProofContext,
) -> Result<PeerHello> {
    let fields = Fields::parse(body)?;
    let space: [u8; 16] = fields.required(T_SPACE_ID)?;
    let set_bytes = fields.bytes(T_DEVICE_SET)?;
    let name_bytes = fields.bytes(T_PRESENTED_NAME)?;
    let mode: [u8; 1] = fields.required(T_MODE)?;
    let mode = VerificationLevel::from_hello_mode(mode[0]).ok_or(CoreError::PairingFailed)?;
    let name = std::str::from_utf8(name_bytes).map_err(|_| CoreError::PairingFailed)?;
    if !is_valid_presented_name(name) {
        return Err(CoreError::PairingFailed);
    }
    let set = DeviceSet::from_bytes(set_bytes)?;
    set.verify_signature()?;
    if set.space_id != space {
        return Err(CoreError::PairingFailed);
    }
    if &set.space_id == own_space {
        return Err(CoreError::Contact(ContactError::SelfLink));
    }
    let proof: [u8; SIGNATURE_LEN] = fields.required(T_SESSION_PROOF)?;
    verify_signature(&set.signer, &proof_message(&set.space_id, ctx), &proof)?;
    let reverify = match fields.get(T_REVERIFY) {
        None => false,
        Some([v]) => *v == 1,
        Some(_) => return Err(CoreError::PairingFailed),
    };
    // A link record holds at most 32 devices of the peer (§5.1): refuse now, before the people
    // compare anything, rather than after they confirmed.
    if set.entries.len() > LINK_MAX_DEVICES {
        return Err(CoreError::Contact(ContactError::DeviceSetTooLarge));
    }
    // From the exchange the signer must be the anchor, and every entry is confirmed (§3.3, §3.4).
    let accepted = match accept(&set.space_id, &set.signer, None, set_bytes)? {
        SetOutcome::Accepted(a) => a,
        _ => {
            return Err(CoreError::Internal {
                reason: "first device set was not accepted".into(),
            })
        }
    };
    Ok(PeerHello {
        space_id: set.space_id,
        anchor: set.signer,
        accepted,
        name: name.to_owned(),
        mode,
        reverify,
    })
}
