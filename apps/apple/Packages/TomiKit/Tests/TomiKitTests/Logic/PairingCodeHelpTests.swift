import XCTest
@testable import TomiKit

/// The help under the code field: what is asked of the core, and what is said. The answers of the core itself are tested in Rust.
/// Mirrors `PairingCodeHelpTest` of Android.
final class PairingCodeHelpTests: XCTestCase {
    /// A reader whose answers are set by the test, and that records what it was asked.
    private final class Reader: LinkReading, @unchecked Sendable {
        let check: PairingCodeCheck
        let words: [String]
        private(set) var asked: [String] = []
        private(set) var suggested: (prefix: String, limit: Int)?

        init(check: PairingCodeCheck = .empty, words: [String] = []) {
            self.check = check
            self.words = words
        }

        func readPairLink(_ text: String) -> ParsedPairLink? { nil }
        func readSetupLink(_ text: String) -> ParsedSetupLink? { nil }
        func hasTokenShape(_ text: String) -> Bool { false }

        func checkCode(_ text: String) -> PairingCodeCheck {
            asked.append(text)
            return check
        }

        func wordsFitting(_ prefix: String, limit: Int) -> [String] {
            suggested = (prefix, limit)
            return words
        }
    }

    func testTheWordBeingTypedIsTheLastRunOfLettersAfterANumber() {
        XCTAssertEqual(PairingCodeHelp.typedWord("4821-cra"), "cra")
        XCTAssertEqual(PairingCodeHelp.typedWord("4821 Crayon RENA"), "rena")
        // Accents and capitals are folded as the core folds them.
        XCTAssertEqual(PairingCodeHelp.typedWord("12-Éléphant"), "elephant")
        // Nothing to suggest: no number before, one letter, a separator closes the word, a link, nothing.
        for text in ["cra", "4821-c", "4821-crayon-", "4821-crayon ", "https://relay.example/l/pair#4821-cra", "", "4821"] {
            XCTAssertNil(PairingCodeHelp.typedWord(text), text)
        }
    }

    func testTheCoreIsAskedForTheWordsThatFit() {
        let reader = Reader(words: ["crayon", "crabe"])
        XCTAssertEqual(PairingCodeHelp.suggestions("4821-cra", reader: reader), ["crayon", "crabe"])
        XCTAssertEqual(reader.suggested?.prefix, "cra")
        XCTAssertEqual(reader.suggested?.limit, PairingCodeHelp.maxSuggestions)
    }

    func testNoSuggestionIsMadeWhenNoWordIsBeingTypedOrTheOnlyWordIsTyped() {
        let reader = Reader(words: ["crayon"])
        XCTAssertTrue(PairingCodeHelp.suggestions("4821-", reader: reader).isEmpty)
        XCTAssertNil(reader.suggested)
        XCTAssertTrue(PairingCodeHelp.suggestions("4821-crayon", reader: reader).isEmpty)
    }

    func testASuggestedWordReplacesTheLettersBeingTyped() {
        XCTAssertEqual(PairingCodeHelp.complete("4821-cra", with: "crayon"), "4821-crayon")
        XCTAssertEqual(PairingCodeHelp.complete("4821 CRÀ", with: "crayon"), "4821 crayon")
        XCTAssertEqual(PairingCodeHelp.complete("4821-crayon-ren", with: "renard"), "4821-crayon-renard")
        XCTAssertEqual(PairingCodeHelp.complete("4821", with: "crayon"), "4821")
    }

    func testALinkIsNotJudgedWhenAskedToSkipIt() {
        let reader = Reader(check: .invalidFormat)
        XCTAssertEqual(PairingCodeHelp.check("https://relay.example/l/contact#x", skipLinks: true, reader: reader), .empty)
        XCTAssertTrue(reader.asked.isEmpty)
        XCTAssertEqual(PairingCodeHelp.check("https://relay.example/l/contact#x", skipLinks: false, reader: reader), .invalidFormat)
        XCTAssertEqual(PairingCodeHelp.check("4821-a-b-c", skipLinks: true, reader: reader), .invalidFormat)
    }

    func testOnlyAWrongOrCompleteCodeSaysSomething() {
        XCTAssertNil(PairingCodeHelp.messageKey(.empty))
        XCTAssertNil(PairingCodeHelp.messageKey(.incomplete))
        XCTAssertEqual(PairingCodeHelp.messageKey(.valid), "pair_check_ok")
        XCTAssertEqual(PairingCodeHelp.messageKey(.invalidChannel), "pair_check_channel")
        XCTAssertEqual(PairingCodeHelp.messageKey(.unknownFirstWord), "pair_check_first_word")
        XCTAssertEqual(PairingCodeHelp.messageKey(.unknownSecondWord), "pair_check_second_word")
        XCTAssertEqual(PairingCodeHelp.messageKey(.invalidFormat), "pair_check_format")
        XCTAssertTrue(PairingCodeHelp.isGood(.valid))
        XCTAssertFalse(PairingCodeHelp.isGood(.invalidFormat))
        let silent: Set<PairingCodeCheck> = [.empty, .incomplete]
        for check in PairingCodeCheck.allCases {
            XCTAssertEqual(silent.contains(check), PairingCodeHelp.messageKey(check) == nil, "\(check)")
        }
    }

    func testAReaderThatKnowsNothingSaysNothing() {
        let reader = UnavailableLinkReader()
        XCTAssertEqual(PairingCodeHelp.check("4821-crayon-renard", reader: reader), .empty)
        XCTAssertTrue(PairingCodeHelp.suggestions("4821-cra", reader: reader).isEmpty)
    }
}
