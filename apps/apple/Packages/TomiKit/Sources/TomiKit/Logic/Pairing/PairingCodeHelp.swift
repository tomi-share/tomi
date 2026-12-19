import Foundation

// Port of `PairingCodeHelp` in apps/android/app/src/main/java/eu/shaffe/tomi/ui/pairing/PairingCodeHelp.kt. The Windows form
// (`apps/windows/src/lib/pairing/CodeFeedback.svelte`) does the same. Keep the three aligned.

/// What the core says about a pairing code being typed: the same reading as the join, so `valid` is a code it will read. It says
/// nothing about whether the code is the right one. Help only: no screen blocks on it.
public enum PairingCodeCheck: Sendable, Equatable, CaseIterable {
    case valid
    case empty
    /// Still being typed: a part is missing, or the last word is only started.
    case incomplete
    case invalidChannel
    case unknownFirstWord
    case unknownSecondWord
    /// Not the shape of a code: too many parts, a character that cannot be read, or a link that is not a pairing link.
    case invalidFormat
}

/// Help while a pairing code is typed (spec/pairing-v1.md 4.4): what the core says about the text, and the words of the list that fit the
/// letters being typed. The reading is the core's (`LinkReading.checkCode`, `LinkReading.wordsFitting`), so the three platforms agree;
/// this type only decides what to ask and what to say.
///
/// It never blocks: a partial code says nothing, the join button keeps its own rule, and a code judged wrong is still sent if the person
/// insists (the core has the last word). Nothing here is stored or logged, and no answer echoes the text.
public enum PairingCodeHelp {
    /// Most words offered at once.
    public static let maxSuggestions = 6

    /// What the core says about `text`; `.empty` when `skipLinks` and the text is a link (read elsewhere: the contact exchange also
    /// takes contact links).
    public static func check(_ text: String, skipLinks: Bool = false, reader: any LinkReading = DeepLinkParser.reader) -> PairingCodeCheck {
        skipLinks && text.contains("://") ? .empty : reader.checkCode(text)
    }

    /// The word being typed, folded as the core folds a code (accents and capitals do not count): the last run of letters, once a
    /// number came before it, and only while the text ends on a letter (a separator closes the word). Nil when no word is being typed.
    public static func typedWord(_ text: String) -> String? {
        guard !text.contains("://"), let last = text.last, last.isLetter else { return nil }
        let folded = text.folding(options: [.diacriticInsensitive, .caseInsensitive], locale: nil).lowercased()
        let tokens = folded.split(whereSeparator: { !($0.isASCII && ($0.isLetter || $0.isNumber)) }).map(String.init)
        guard tokens.count >= 2, let word = tokens.last, word.count >= 2, word.allSatisfy({ $0.isASCII && $0.isLetter }) else { return nil }
        return word
    }

    /// The words that fit the word being typed; none when the only one is already typed in full.
    public static func suggestions(_ text: String, reader: any LinkReading = DeepLinkParser.reader) -> [String] {
        guard let word = typedWord(text) else { return [] }
        let words = reader.wordsFitting(word, limit: maxSuggestions)
        return words.count == 1 && words[0] == word ? [] : words
    }

    /// `text` with the last run of letters (accents included) replaced by `word`; what follows it stays.
    public static func complete(_ text: String, with word: String) -> String {
        var end = text.endIndex
        // What follows the last run of letters (separators, digits...).
        while end > text.startIndex {
            let before = text.index(before: end)
            if text[before].isLetter { break }
            end = before
        }
        var start = end
        while start > text.startIndex {
            let before = text.index(before: start)
            guard text[before].isLetter else { break }
            start = before
        }
        guard start < end else { return text }
        return String(text[..<start]) + word + String(text[end...])
    }

    /// The text key of the sentence for `check`, or nil when there is nothing to say (nothing typed, or a code still being typed).
    public static func messageKey(_ check: PairingCodeCheck) -> String? {
        switch check {
        case .valid: "pair_check_ok"
        case .invalidChannel: "pair_check_channel"
        case .unknownFirstWord: "pair_check_first_word"
        case .unknownSecondWord: "pair_check_second_word"
        case .invalidFormat: "pair_check_format"
        case .empty, .incomplete: nil
        }
    }

    /// Whether the sentence of `check` is a good sign (shown calmly) rather than a warning.
    public static func isGood(_ check: PairingCodeCheck) -> Bool { check == .valid }
}
