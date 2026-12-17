//! Help while a pairing code is typed: what is wrong with it, and which words can follow.
//!
//! The reading is the one of [`PairingCode::parse`](super::PairingCode::parse) (same fold, same
//! list), so a code said [`Valid`](PairingCodeCheck::Valid) here is read by it. Both functions are
//! pure: no network (nothing says whether a channel exists), nothing stored, nothing logged, and
//! no result echoes the input. The word list is public (`pairing-v1.md` Annex B).

use zeroize::{Zeroize, Zeroizing};

use super::code::{check_channel_id, fold_tokens, word_rank, CODE_WORDS};
use super::wordlist;
use crate::relay_url::parse_pair_link;

/// Fewest letters for which words are suggested.
const SUGGEST_MIN_LEN: usize = 2;
/// Most words suggested at once.
const SUGGEST_MAX: usize = 10;

/// What [`check_pairing_code_input`] says about a typed text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairingCodeCheck {
    /// A channel number and two words, or a pairing link: the pairing can be tried. It says
    /// nothing about whether the code is the right one.
    Valid,
    /// Nothing typed.
    Empty,
    /// Still being typed: a part is missing, or the last word is the start of a listed word.
    Incomplete,
    /// The first part is not a channel number (1 to 9999, no leading zero).
    InvalidChannel,
    /// The first word is not in the list (nor the start of a single word).
    UnknownFirstWord,
    /// The second word is not in the list (nor the start of a single word).
    UnknownSecondWord,
    /// Not the shape of a code: too many parts, a character that cannot be read, or a link that
    /// is not a pairing link.
    InvalidFormat,
}

/// Says what is wrong with `input`, a code being typed or a pasted link.
pub fn check_pairing_code_input(input: &str) -> PairingCodeCheck {
    use PairingCodeCheck as C;
    if input.trim().is_empty() {
        return C::Empty;
    }
    if input.contains("://") {
        return match parse_pair_link(input) {
            Some(mut link) => {
                link.code.zeroize();
                C::Valid
            }
            None => C::InvalidFormat,
        };
    }
    let Some(tokens) = fold_tokens(input).map(Zeroizing::new) else {
        return C::InvalidFormat;
    };
    let Some((channel, words)) = tokens.split_first() else {
        return C::Empty;
    };
    if words.len() > CODE_WORDS {
        return C::InvalidFormat;
    }
    if check_channel_id(channel).is_err() {
        return C::InvalidChannel;
    }
    // A trailing separator (e.g. "4821-cra-") means the last word is no longer being typed.
    let trailing_sep = input.chars().last().is_some_and(|c| !c.is_alphanumeric());
    for (i, token) in words.iter().enumerate() {
        if word_rank(token).is_some() {
            continue;
        }
        // Only what is last (and not closed by a separator) can still be growing.
        if i + 1 == words.len() && !trailing_sep && starts_a_word(token) {
            return C::Incomplete;
        }
        return if i == 0 {
            C::UnknownFirstWord
        } else {
            C::UnknownSecondWord
        };
    }
    if words.len() < CODE_WORDS {
        C::Incomplete
    } else {
        C::Valid
    }
}

/// The words of the list that start with `prefix`, the word being typed (accents and capitals are
/// folded as in a code), in the order of the list: at most `limit`, and never more than 10. Empty
/// for fewer than 2 letters, or for anything that is not one word.
pub fn suggest_pairing_words(prefix: &str, limit: usize) -> Vec<String> {
    let Some(tokens) = fold_tokens(prefix).map(Zeroizing::new) else {
        return Vec::new();
    };
    let [token] = tokens.as_slice() else {
        return Vec::new();
    };
    if token.len() < SUGGEST_MIN_LEN || !token.bytes().all(|b| b.is_ascii_lowercase()) {
        return Vec::new();
    }
    words_starting_with(token)
        .take(limit.min(SUGGEST_MAX))
        .map(str::to_owned)
        .collect()
}

fn words_starting_with(prefix: &str) -> impl Iterator<Item = &'static str> + '_ {
    (0..=u16::MAX)
        .map_while(wordlist::word)
        .filter(move |w| w.starts_with(prefix))
}

fn starts_a_word(token: &str) -> bool {
    words_starting_with(token).next().is_some()
}

#[cfg(test)]
mod tests {
    use super::super::PairingCode;
    use super::PairingCodeCheck as C;
    use super::*;

    #[test]
    fn check_says_what_is_wrong() {
        for (input, want) in [
            ("4821-crayon-renard", C::Valid),
            ("  4821 Crayon RENARD\n", C::Valid),
            ("4821-crayo-rena", C::Valid),
            ("4821-école-élève", C::Valid),
            ("", C::Empty),
            ("   ", C::Empty),
            ("--", C::Empty),
            ("4821", C::Incomplete),
            ("4821-", C::Incomplete),
            ("4821-cra", C::Incomplete),
            ("4821-crayon", C::Incomplete),
            ("4821-crayon-", C::Incomplete),
            ("4821-crayon-ren", C::Incomplete),
            ("0-crayon-renard", C::InvalidChannel),
            ("99999-crayon-renard", C::InvalidChannel),
            ("04821-crayon-renard", C::InvalidChannel),
            ("99999", C::InvalidChannel),
            ("crayon-renard", C::InvalidChannel),
            // A typo, then an ambiguous prefix that is no longer being typed.
            ("4821-crayn-renard", C::UnknownFirstWord),
            ("4821-cra-renard", C::UnknownFirstWord),
            ("4821-cra-", C::UnknownFirstWord),
            ("4821-zz", C::UnknownFirstWord),
            ("4821-crayon-renrad", C::UnknownSecondWord),
            ("4821-crayon-r3nard", C::UnknownSecondWord),
            ("4821-crayon-renard-tomate", C::InvalidFormat),
            ("4821-crayon-ﬂeche", C::InvalidFormat),
            (
                "https://relay.example.org/l/pair#4821-crayon-renard",
                C::Valid,
            ),
            ("tomi-share://pair#4821-crayon-renard", C::Valid),
            (
                "https://relay.example.org/l/pair#4821-crayon",
                C::InvalidFormat,
            ),
            (
                "https://relay.example.org/l/other#4821-crayon-renard",
                C::InvalidFormat,
            ),
            (
                "http://relay.example.org/l/pair#4821-crayon-renard",
                C::InvalidFormat,
            ),
        ] {
            assert_eq!(check_pairing_code_input(input), want, "{input:?}");
        }
    }

    #[test]
    fn valid_is_exactly_what_parse_reads() {
        let parts = [
            "", "0", "7", "9999", "10000", "crayon", "cray", "cra", "renard", "zz", "ﬂ", "é",
        ];
        for a in parts {
            for b in parts {
                for c in parts {
                    let input = format!("{a}-{b}-{c}");
                    assert_eq!(
                        check_pairing_code_input(&input) == C::Valid,
                        PairingCode::parse(&input).is_ok(),
                        "{input:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn suggestions_start_at_two_letters_and_stop_at_ten() {
        assert!(suggest_pairing_words("", 10).is_empty());
        assert!(suggest_pairing_words("c", 10).is_empty());
        assert_eq!(suggest_pairing_words("cray", 10), ["crayon"]);
        assert_eq!(suggest_pairing_words(" Cray ", 10), ["crayon"]);
        assert_eq!(
            suggest_pairing_words("éc", 3),
            suggest_pairing_words("ec", 3)
        );
        assert_eq!(suggest_pairing_words("ab", 3)[0], "abaisser");
        assert_eq!(suggest_pairing_words("ab", 3).len(), 3);
        assert_eq!(suggest_pairing_words("ca", 1_000).len(), SUGGEST_MAX);
        assert!(suggest_pairing_words("ca", 0).is_empty());
        for none in ["zzz", "4821", "c4", "4821-cr", "cr ay", "ﬂe"] {
            assert!(suggest_pairing_words(none, 10).is_empty(), "{none:?}");
        }
    }
}
