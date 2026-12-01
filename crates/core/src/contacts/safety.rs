//! Pin of a link and safety code (`spec/contacts-v1.md` §4.5).
//!
//! ```text
//! pin(P)  = uuid16(space_id_P) || anchor_ed_pk_P                                 // 48 bytes
//! digest  = SHA-256("tomi/contact/v1/safety-code" || 0x00 || min(pinI, pinJ) || max(pinI, pinJ))
//! code    = u128be(digest[0..16]) mod 10^20, as 20 decimal digits with leading zeros, in 5 groups of 4
//! ```
//!
//! The code depends only on the two pins, so both people compute the same one, and it does not
//! change when a contact adds or removes other devices. It changes when either anchor changes.

use crate::crypto::{labels, sha256};

/// Length of a pin: `uuid16(space_id) || anchor_ed_pk`.
pub const PIN_LEN: usize = 16 + 32;
/// Number of decimal digits of a safety code.
pub const SAFETY_CODE_DIGITS: usize = 20;
/// Digits per group.
const GROUP: usize = 4;

/// The pin of one person for a link: their space and their anchor key.
pub fn pin(space_id: &[u8; 16], anchor_ed25519: &[u8; 32]) -> [u8; PIN_LEN] {
    let mut out = [0u8; PIN_LEN];
    out[..16].copy_from_slice(space_id);
    out[16..].copy_from_slice(anchor_ed25519);
    out
}

/// The safety code of two pins: 20 decimal digits in 5 groups of 4 separated by one space
/// (`"0123 4567 8901 2345 6789"`). Symmetric: `safety_code(a, b) == safety_code(b, a)`.
pub fn safety_code(pin_a: &[u8; PIN_LEN], pin_b: &[u8; PIN_LEN]) -> String {
    // Byte-wise order, as the specification says.
    let (lo, hi) = if pin_a <= pin_b {
        (pin_a, pin_b)
    } else {
        (pin_b, pin_a)
    };
    let digest = sha256(&[labels::CONTACT_SAFETY_CODE, &[0u8], lo, hi]);
    let mut head = [0u8; 16];
    head.copy_from_slice(&digest[..16]);
    let n = u128::from_be_bytes(head) % 10u128.pow(SAFETY_CODE_DIGITS as u32);
    let digits = format!("{n:0width$}", width = SAFETY_CODE_DIGITS);
    digits
        .as_bytes()
        .chunks(GROUP)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}
