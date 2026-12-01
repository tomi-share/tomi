//! The contact exchange (`spec/contacts-v1.md` §4), pure part: no network, no database.
//!
//! Two people who already have a space on the **same relay** meet (in person, or in a live call),
//! run the CPace channel of `pairing`, compare a 6-digit verification code and a 20-digit safety
//! code out of band, and **pin each other's anchor**: the space and the Ed25519 key of the device
//! that presented itself. It never carries a space key: there is no `provision` frame and no tag
//! from which one could be derived.
//!
//! ```text
//! inviter (I)                                       joiner (J)
//! start()               commit  0x01  -->           receive(commit)  -> share
//! receive(share)   <--  share   0x02                (AwaitReveal)
//!                       reveal  0x03  -->           receive(reveal)  -> joiner_hello, prompt
//! receive(hello)   <--  joiner_hello 0x04
//! prompt()                                          prompt()
//! confirm()  (after the user compared the codes, in either order)
//!                       inviter_confirm 0x06  -->   receive(inviter_confirm)
//! receive(joiner_confirm) <-- joiner_confirm 0x05   confirm()
//! finish() -> ContactOutcome                        finish() -> ContactOutcome
//! ```
//!
//! This module is a **child of `pairing`**: it reuses the CPace layer, the code, the TLV reader,
//! the entropy script and the session keys without widening any of their visibility, and it has
//! its own labels, version byte (`0xC1`) and frames ([`FrameKind`]). A pairing machine and a
//! contact machine cannot be driven by each other's frames: the first frame of the other protocol
//! is `pairing_unsupported`, a later one is `pairing_failed` (`contacts-v1.md` §4.4).
//!
//! What the apps and the runtime do with the result (registering the link at the relay, storing
//! the pins) is outside: [`ContactOutcome`] holds exactly what they need.

use super::Sas;
use crate::contacts::{AcceptedSet, DeviceSet, VerificationLevel};
use crate::error::CoreError;

mod frame;
mod hello;
mod inviter;
mod joiner;
mod session;

#[doc(hidden)]
pub mod kat;

pub use frame::{FrameKind, CONTACT_VERSION};
pub use hello::{is_valid_presented_name, presented_name_for_display};
pub use inviter::{ContactInviter, ContactInviterParams};
pub use joiner::{ContactJoiner, ContactJoinerParams};

/// What a person declares about how the comparison is done (`contacts-v1.md` §4.6, tag `0x04`):
/// `InPerson` (QR scan, or both screens side by side) or `Remote` (live voice or video call). It is
/// the same pair of values as a [`VerificationLevel`]: the link takes the **weaker** of the two
/// declarations ([`weaker_level`]).
pub type VerificationMode = VerificationLevel;

/// The level of a link made of two declarations: `Remote` as soon as either side declared it,
/// `InPerson` only if both did (`contacts-v1.md` §4.6).
pub fn weaker_level(a: VerificationMode, b: VerificationMode) -> VerificationLevel {
    if a == VerificationLevel::Remote || b == VerificationLevel::Remote {
        VerificationLevel::Remote
    } else {
        VerificationLevel::InPerson
    }
}

/// What this side presents to the other (`ContactHello`), and under which conditions.
///
/// The presenting device is the **anchor**: it must have just published a fresh [`DeviceSet`] signed
/// by itself, listing every member it knows, and presents exactly that statement
/// (`contacts-v1.md` §4.4, "the statement the presenter shows"). A device with no space cannot take
/// part: it has no statement to present, and it would be a pairing.
///
/// **This is a self-consistency check, not proof of membership.** The machine verifies that the
/// statement is signed by the keys it was given, lists them, and is no larger than a link holds; it
/// cannot know that those keys belong to a live member of a space. The runtime must build the
/// presentation from its own stored space and `TrustStore`, publish the statement through a live
/// session of that space, and refuse to start without one.
#[derive(Debug, Clone)]
pub struct ContactPresentation {
    /// The statement of this person's space, signed by the presenting device.
    pub device_set: DeviceSet,
    /// The name this person proposes ("presents themselves as"): see [`is_valid_presented_name`].
    pub presented_name: String,
    /// The verification mode this side declares.
    pub mode: VerificationMode,
    /// This side re-verifies an existing link (suspended, or a new anchor): tag `0x05`.
    pub reverify: bool,
    /// The links this device already has, so that a re-verification is recognised **locally**
    /// whatever either side declared: see [`ExistingLink`].
    pub existing_links: Vec<ExistingLink>,
}

/// A link this device already has, as far as the exchange needs to know it (`contacts-v1.md` §4.6).
///
/// When the other person's space is listed here and the link is suspended, or the anchor they
/// present is not the pinned one, the exchange is a **re-verification** on this side whatever was
/// declared: the joiner writes tag `0x05` in its hello, and on both sides the prompt is marked
/// `reverify`, so a remote one needs the full safety code. A link that is active with the same
/// anchor is a plain exchange. Each side judges from its own links: the inviter writes its hello
/// before it knows who the joiner is, so for the inviter the flag only comes from its declaration,
/// and the other side's judgement travels only from the joiner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExistingLink {
    /// The other person's space.
    pub peer_space_id: [u8; 16],
    /// The anchor pinned for that space.
    pub peer_anchor: [u8; 32],
    /// The link is suspended (a fork, or needs verification).
    pub suspended: bool,
}

/// Where a machine is in the sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContactPhase {
    /// Inviter: the code is shown; waiting for `share`.
    AwaitShare,
    /// Inviter: `reveal` sent; waiting for `joiner_hello`.
    AwaitJoinerHello,
    /// Joiner: waiting for `commit`.
    AwaitCommit,
    /// Joiner: `share` sent; waiting for `reveal`.
    AwaitReveal,
    /// Both hellos were read: the people compare the codes. Each side sends its confirm frame
    /// when its user confirmed and reads the other's, in either order.
    AwaitConfirmations,
    /// Both confirm frames were sent and received: take the [`ContactOutcome`].
    Done,
    /// Cancelled by the user.
    Cancelled,
    /// Failed; the secrets are wiped.
    Failed,
}

/// What a received frame, or the user, did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContactEvent {
    /// Joiner: `commit` accepted, `share` to deposit.
    Shared,
    /// Inviter: `share` accepted, `reveal` to deposit.
    Revealed,
    /// The peer's `ContactHello` was verified: show the [`ContactPrompt`]. The joiner also has a
    /// `joiner_hello` to deposit.
    PeerHello,
    /// This side's user confirmed: the confirm frame is to deposit.
    Confirmed,
    /// The peer's confirm frame was received.
    PeerConfirmed,
    /// A frame after the last expected one: ignored.
    Ignored,
}

/// Result of `receive` and of `confirm`.
#[derive(Debug)]
pub struct ContactStep {
    /// A frame to deposit in the channel, if any.
    pub send: Option<Vec<u8>>,
    pub event: ContactEvent,
}

/// What the user is shown to compare, once the peer's hello was verified (`contacts-v1.md` §4.5,
/// §4.6).
///
/// The `sas` is compared aloud or by eye on both screens. The `safety_code` depends only on the
/// two pins; it is shown, and for a remote re-verification **compared in full**
/// ([`full_code_required`](Self::full_code_required)).
#[derive(Debug, Clone)]
pub struct ContactPrompt {
    /// The 6 digits of this session.
    pub sas: Sas,
    /// The 20 digits of the two pins, in 5 groups of 4 (`"9257 6426 4818 1552 7200"`).
    pub safety_code: String,
    /// The name the other person presents as. Not verified by anything: it is what they claim.
    pub presented_name: String,
    /// The level of the link if it is confirmed: the weaker of the two declared modes.
    pub level: VerificationLevel,
    /// One of the two sides re-verifies an existing link (a suspended link, or a new anchor).
    pub reverify: bool,
    /// A remote re-verification: the full safety code must be compared aloud, six digits are not
    /// enough (`confirm` refuses with `full_code_required` otherwise).
    pub full_code_required: bool,
    /// The other person's space.
    pub peer_space_id: [u8; 16],
    /// The Ed25519 key of the other person's anchor, which proved it holds it in this session.
    pub peer_anchor: [u8; 32],
    /// Devices of the other person that the first statement lists (the anchor included).
    pub peer_device_count: usize,
}

impl ContactPrompt {
    /// The presented name as it may be shown on a screen: [`presented_name_for_display`].
    pub fn display_name(&self) -> String {
        presented_name_for_display(&self.presented_name)
    }
}

/// What the runtime needs to create (or re-pin) the link, once both sides confirmed.
#[derive(Debug, Clone)]
pub struct ContactOutcome {
    /// The other person's space (pin, with the anchor).
    pub peer_space_id: [u8; 16],
    /// The other person's anchor key (pin, with the space).
    pub peer_anchor: [u8; 32],
    /// The first accepted device set of the link, signed by the anchor **inside this exchange**:
    /// every entry is confirmed by the exchange itself (`contacts-v1.md` §3.4).
    pub accepted_set: AcceptedSet,
    /// The name the other person presented as (a default petname; the user may change it).
    pub presented_name: String,
    /// The level of the link: the weaker of the two declarations.
    pub level: VerificationLevel,
    /// One of the two sides declared a re-verification: the runtime re-pins instead of linking.
    pub reverify: bool,
    /// The safety code of the two pins.
    pub safety_code: String,
}

/// What a machine reports for a failed step.
///
/// As in pairing, every protocol failure is `pairing_failed` so that a wrong code, a forged
/// engagement and a bad confirmation are indistinguishable. Kept as they are: an unknown version
/// or critical field (`pairing_unsupported`), a cancellation, the operational errors of the
/// environment, and two refusals that only a verified, authenticated hello can produce and that
/// the user must be told about: `self_link` and `device_set_too_large`.
fn normalize(e: CoreError) -> CoreError {
    use crate::error::ContactError;
    match e {
        CoreError::PairingUnsupported
        | CoreError::PairingCancelled
        | CoreError::Randomness
        | CoreError::Internal { .. }
        | CoreError::Contact(ContactError::SelfLink | ContactError::DeviceSetTooLarge) => e,
        _ => CoreError::PairingFailed,
    }
}

impl ContactOutcome {
    /// The presented name as it may be shown on a screen: [`presented_name_for_display`].
    pub fn display_name(&self) -> String {
        presented_name_for_display(&self.presented_name)
    }
}
