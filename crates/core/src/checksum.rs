//! Text form of secret bytes a person types by hand (a future recovery key or token):
//! Crockford Base32 with a check character per group, in the manner of Syncthing's device ids.
//!
//! Nothing in the `v1` formats uses it.
//!
//! ```text
//! XXXXC-XXXXC-...-XXC      X: up to 4 data characters, C: the check character of the group
//! ```
//!
//! * Alphabet `0123456789ABCDEFGHJKMNPQRSTVWXYZ` (no `I`, `L`, `O`, `U`). The bytes are read most
//!   significant bit first; the last character is completed with zero bits.
//! * Reading ignores case, hyphens and blanks wherever they are, and takes `I` and `L` for `1`,
//!   `O` for `0`.
//! * The check character is Luhn mod 32 over the data characters of its group.
//!
//! What the check characters see: every single wrong character, and every swap of two neighbours
//! except `0` with `Z`. What they do not see: whole groups that are swapped, repeated or missing
//! at the end. A caller that knows how many bytes it expects **must check the length** of what
//! [`decode`] returns, and a format that needs more than typo detection carries its own digest.

use zeroize::Zeroizing;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const BASE: u8 = 32;

/// Data characters of a group, before its check character.
pub const GROUP_DATA_LEN: usize = 4;

/// Why a text was not read. No variant holds any of the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ChecksumError {
    /// A character outside the alphabet.
    #[error("character outside the alphabet")]
    InvalidCharacter,
    /// Not a number of characters that [`encode`] writes: something is missing or extra.
    #[error("invalid length")]
    InvalidLength,
    /// A check character does not match its group (counted from 0), to point at it.
    #[error("check character mismatch in group {group}")]
    CheckMismatch { group: usize },
}

/// The check value of a group of values (`0..32`).
fn luhn(values: &[u8]) -> u8 {
    // From the right, every other value is doubled, starting with the one next to the check.
    let mut sum = 0u32;
    for (i, &v) in values.iter().rev().enumerate() {
        let v = u32::from(v) * if i % 2 == 0 { 2 } else { 1 };
        sum += v / u32::from(BASE) + v % u32::from(BASE);
    }
    let check = (u32::from(BASE) - sum % u32::from(BASE)) % u32::from(BASE);
    // Below 32 by construction.
    check as u8
}

/// The value of a typed character.
fn value_of(c: char) -> Option<u8> {
    let c = match c.to_ascii_uppercase() {
        'I' | 'L' => '1',
        'O' => '0',
        other => other,
    };
    ALPHABET
        .iter()
        .position(|&a| char::from(a) == c)
        .and_then(|i| u8::try_from(i).ok())
}

/// The data characters of `data`, as values: 5 bits each, the last one completed with zeros.
fn to_values(data: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::with_capacity((data.len() * 8).div_ceil(5)));
    let (mut acc, mut bits) = (0u32, 0u32);
    for &byte in data {
        acc = (acc << 8 | u32::from(byte)) & 0x0fff;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push((acc >> bits & 0x1f) as u8);
        }
    }
    if bits > 0 {
        out.push((acc << (5 - bits) & 0x1f) as u8);
    }
    out
}

/// `data` in groups of [`GROUP_DATA_LEN`] characters and a check character, joined by `-`. Empty
/// for no data. The result is wiped when dropped.
pub fn encode(data: &[u8]) -> Zeroizing<String> {
    let values = to_values(data);
    let len = values.len() + 2 * values.len().div_ceil(GROUP_DATA_LEN);
    // Sized at once: a text that grows leaves copies behind.
    let mut out = Zeroizing::new(String::with_capacity(len));
    for (i, group) in values.chunks(GROUP_DATA_LEN).enumerate() {
        if i > 0 {
            out.push('-');
        }
        for &v in group.iter().chain(std::iter::once(&luhn(group))) {
            out.push(char::from(ALPHABET[usize::from(v)]));
        }
    }
    out
}

/// Reads what [`encode`] wrote, as typed (see the module documentation). The result is wiped
/// when dropped; **check its length** against what is expected.
pub fn decode(text: &str) -> Result<Zeroizing<Vec<u8>>, ChecksumError> {
    let mut typed = Zeroizing::new(Vec::with_capacity(text.len()));
    for c in text.chars() {
        if c == '-' || c.is_whitespace() {
            continue;
        }
        typed.push(value_of(c).ok_or(ChecksumError::InvalidCharacter)?);
    }
    let mut values = Zeroizing::new(Vec::with_capacity(typed.len()));
    for (group, chars) in typed.chunks(GROUP_DATA_LEN + 1).enumerate() {
        let Some((&check, data)) = chars.split_last() else {
            continue;
        };
        if data.is_empty() {
            return Err(ChecksumError::InvalidLength);
        }
        if luhn(data) != check {
            return Err(ChecksumError::CheckMismatch { group });
        }
        values.extend_from_slice(data);
    }

    let mut out = Zeroizing::new(Vec::with_capacity(values.len() * 5 / 8));
    let (mut acc, mut bits) = (0u32, 0u32);
    for &v in values.iter() {
        acc = (acc << 5 | u32::from(v)) & 0x0fff;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits & 0xff) as u8);
        }
    }
    // What is left is the completion of the last character: less than one character, all zero.
    if bits >= 5 || acc & ((1 << bits) - 1) != 0 {
        return Err(ChecksumError::InvalidLength);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i * 151 + 7) as u8).collect()
    }

    /// The text without its hyphens.
    fn bare(text: &str) -> Vec<char> {
        text.chars().filter(|c| *c != '-').collect()
    }

    fn read(chars: &[char]) -> Result<Zeroizing<Vec<u8>>, ChecksumError> {
        decode(&chars.iter().collect::<String>())
    }

    #[test]
    fn known_values() {
        assert_eq!(encode(b"").as_str(), "");
        // 0xff: `ZW`, then the check of [31, 28] (28 doubled is 56, 1 + 24; 31 + 25 = 56).
        assert_eq!(encode(&[0xff]).as_str(), "ZW8");
        assert_eq!(encode(&[0; 5]).as_str(), "00000-00000");
    }

    #[test]
    fn every_length_round_trips() {
        for len in 0..80 {
            let data = sample(len);
            let text = encode(&data);
            assert_eq!(*decode(&text).unwrap(), data, "{len}: {}", text.as_str());
            assert!(text.split('-').all(|g| g.len() <= GROUP_DATA_LEN + 1));
        }
        for byte in 0..=255u8 {
            let data = [byte; 7];
            assert_eq!(*decode(&encode(&data)).unwrap(), data);
        }
    }

    #[test]
    fn case_blanks_hyphens_and_look_alikes_are_tolerated() {
        let data = [0x08, 0x42, 0x10, 0x84, 0x21, 0x00, 0x00, 0x00];
        let text = encode(&data);
        assert!(
            text.contains('0') && text.contains('1'),
            "{}",
            text.as_str()
        );
        for typed in [
            text.to_lowercase(),
            text.replace('-', ""),
            text.replace('-', "  "),
            format!("  {}\n", text.replace('-', " - ")),
            text.replace('1', "i").replace('0', "o"),
            text.replace('1', "L").replace('0', "O"),
        ] {
            assert_eq!(*decode(&typed).unwrap(), data, "{typed:?}");
        }
    }

    #[test]
    fn every_single_wrong_character_is_detected() {
        for len in [1, 5, 16, 20, 32] {
            let text = bare(&encode(&sample(len)));
            for i in 0..text.len() {
                for &other in ALPHABET {
                    if char::from(other) == text[i] {
                        continue;
                    }
                    let mut typo = text.clone();
                    typo[i] = char::from(other);
                    assert!(
                        matches!(read(&typo), Err(ChecksumError::CheckMismatch { group })
                            if group == i / (GROUP_DATA_LEN + 1)),
                        "length {len}, position {i}"
                    );
                }
            }
        }
    }

    #[test]
    fn neighbours_swapped_are_detected_except_zero_and_z() {
        // Every pair of values, at every place of a group (check character included).
        for place in 0..GROUP_DATA_LEN {
            for a in 0..BASE {
                for b in 0..BASE {
                    let mut group = [5u8, 17, 9, 22];
                    group[place] = a;
                    if place + 1 < GROUP_DATA_LEN {
                        group[place + 1] = b;
                    }
                    let mut chars = group.to_vec();
                    chars.push(luhn(&group));
                    if chars[place] == chars[place + 1] {
                        continue;
                    }
                    let mut swapped = chars.clone();
                    swapped.swap(place, place + 1);
                    let seen = luhn(&swapped[..GROUP_DATA_LEN]) != swapped[GROUP_DATA_LEN];
                    let pair = [chars[place], chars[place + 1]];
                    let blind = pair == [0, 31] || pair == [31, 0];
                    assert_eq!(seen, !blind, "{chars:?} at {place}");
                }
            }
        }
        // And on a whole text, across the edges of the groups.
        let text = bare(&encode(&sample(20)));
        for i in 0..text.len() - 1 {
            let pair = [text[i], text[i + 1]];
            if pair[0] == pair[1] || pair == ['0', 'Z'] || pair == ['Z', '0'] {
                continue;
            }
            let mut swapped = text.clone();
            swapped.swap(i, i + 1);
            // Across a group edge both groups get one wrong character; either way it is refused.
            assert!(read(&swapped).is_err(), "position {i}");
        }
    }

    #[test]
    fn refuses_bad_characters_lengths_and_padding() {
        for bad in ["U", "ZW8!", "ZW_8", "ＺＷ8"] {
            assert_eq!(
                decode(bad).unwrap_err(),
                ChecksumError::InvalidCharacter,
                "{bad}"
            );
        }
        // A lone check character; a first group followed by a lone one.
        assert_eq!(decode("0").unwrap_err(), ChecksumError::InvalidLength);
        assert_eq!(decode("00000-0").unwrap_err(), ChecksumError::InvalidLength);
        // One data character holds no whole byte.
        let one = format!("Z{}", char::from(ALPHABET[usize::from(luhn(&[31]))]));
        assert_eq!(decode(&one).unwrap_err(), ChecksumError::InvalidLength);
        // Completion bits that are not zero are not what `encode` writes.
        let odd = format!("ZZ{}", char::from(ALPHABET[usize::from(luhn(&[31, 31]))]));
        assert_eq!(decode(&odd).unwrap_err(), ChecksumError::InvalidLength);
    }
}
