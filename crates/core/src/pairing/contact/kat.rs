//! Known-answer-test hooks of the contact exchange, used only by the tests.
//!
//! **Never call these from application code**: they fix the randomness of a session, or run a
//! CPace transcript with explicit scalars. Not part of the UniFFI surface. They exist so that the
//! frozen vectors (`spec/vectors/contacts-v1/exchange.json`) can be replayed byte for byte, and so
//! that the **domain separation** between the two protocols can be checked: the same code, `sid`,
//! `ya` and `yb` give a different `ISK` under the pairing labels and under the contact labels.

use super::super::code::LinkPurpose;
use super::super::entropy::Entropy;
use super::super::kat::{self as pairing_kat, CpaceTrace};
use super::super::session as pairing_session;
use super::inviter::{ContactInviter, ContactInviterParams};
use super::joiner::{ContactJoiner, ContactJoinerParams};
use super::session;
use crate::device::DeviceKeys;
use crate::error::Result;

/// Starts an invitation with scripted randomness. One chunk per draw, in this order: rank 1
/// (2 bytes, big endian, 11 bits used), rank 2 (2 bytes), `sid` (16), `ya` (32).
pub fn inviter_start(
    params: ContactInviterParams,
    keys: &DeviceKeys,
    script: Vec<Vec<u8>>,
) -> Result<ContactInviter> {
    ContactInviter::start_with(params, keys, Entropy::scripted(script))
}

/// Starts a joining session with scripted randomness: one chunk, `yb` (32 bytes).
pub fn joiner_new(
    params: ContactJoinerParams,
    keys: &DeviceKeys,
    script: Vec<Vec<u8>>,
) -> Result<ContactJoiner> {
    ContactJoiner::new_with(params, keys, Entropy::scripted(script))
}

/// `CI` of a purpose: `lv_cat("tomi/v1/pair-ci" or "tomi/contact/v1/xchg-ci", authority, channel)`.
pub fn channel_identifier(
    purpose: LinkPurpose,
    relay_authority: &str,
    channel_id: &str,
) -> Vec<u8> {
    match purpose {
        LinkPurpose::Pair => pairing_session::channel_identifier(relay_authority, channel_id),
        LinkPurpose::Contact => session::channel_identifier(relay_authority, channel_id),
    }
}

/// `(ADa, ADb)` of a purpose.
pub fn associated_data(purpose: LinkPurpose) -> (Vec<u8>, Vec<u8>) {
    match purpose {
        LinkPurpose::Pair => (pairing_session::ad_inviter(), pairing_session::ad_joiner()),
        LinkPurpose::Contact => (session::ad_inviter(), session::ad_joiner()),
    }
}

/// One complete CPace run of a purpose with explicit scalars (little endian, below 2^252): the
/// code is `ranks`, the channel identifier and the associated data are those of the purpose.
#[allow(clippy::too_many_arguments)]
pub fn cpace_trace(
    purpose: LinkPurpose,
    relay_authority: &str,
    channel_id: &str,
    ranks: [u16; 2],
    sid: &[u8; 16],
    ya: &[u8; 32],
    yb: &[u8; 32],
) -> Result<CpaceTrace> {
    let mut prs = [0u8; 4];
    prs[..2].copy_from_slice(&ranks[0].to_be_bytes());
    prs[2..].copy_from_slice(&ranks[1].to_be_bytes());
    let ci = channel_identifier(purpose, relay_authority, channel_id);
    let (ada, adb) = associated_data(purpose);
    pairing_kat::cpace_trace(&prs, &ci, sid, &ada, &adb, ya, yb)
}
