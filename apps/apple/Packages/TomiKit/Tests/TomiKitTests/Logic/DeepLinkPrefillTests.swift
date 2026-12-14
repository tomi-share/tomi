import XCTest
@testable import TomiKit

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/ui/send/DeepLinkPrefillTest.kt: a `tomi-share://send` link from a
// web page must never replace what the person is writing.
final class DeepLinkPrefillTests: XCTestCase {
    private func apply(
        _ currentTitle: String, _ currentText: String, hasAttachments: Bool = false,
        title: String? = "Page", url: String? = "https://a.example", text: String? = nil
    ) -> DeepLinkPrefill.Result {
        DeepLinkPrefill.apply(
            currentTitle: currentTitle, currentText: currentText, hasAttachments: hasAttachments, title: title, url: url, text: text
        )
    }

    func testAnEmptyDraftIsFilledByTheLink() {
        let result = apply("", "", text: "note")
        XCTAssertEqual(result.title, "Page")
        XCTAssertEqual(result.text, "https://a.example\nnote")
        XCTAssertFalse(result.appended)
    }

    func testABlankDraftCountsAsEmpty() {
        XCTAssertFalse(apply("  ", "\n ").appended)
    }

    func testADraftInProgressIsKeptAndTheLinkIsAppended() {
        let result = apply("Mon titre", "mot de passe: hunter2")
        XCTAssertEqual(result.title, "Mon titre")
        XCTAssertEqual(result.text, "mot de passe: hunter2\nhttps://a.example")
        XCTAssertTrue(result.appended)
    }

    func testTheLinkGoesOnItsOwnLineWhateverEndsTheDraft() {
        XCTAssertEqual(apply("", "ligne\n\n").text, "ligne\nhttps://a.example")
    }

    func testADraftWithOnlyAttachmentsKeepsThemAndGetsTheLinkAsText() {
        let result = apply("", "", hasAttachments: true)
        XCTAssertEqual(result.text, "https://a.example")
        XCTAssertTrue(result.appended)
        XCTAssertTrue(result.keepsDraft)
    }

    func testTheLinkTitleOnlyFillsAMissingTitle() {
        XCTAssertEqual(apply("", "texte").title, "Page")
        XCTAssertEqual(apply("Mien", "texte").title, "Mien")
    }

    func testTheAppendedTextStaysWithinTheLimit() {
        let result = apply("", String(repeating: "x", count: SharePayloadParser.maxText))
        XCTAssertEqual(result.text.count, SharePayloadParser.maxText)
    }

    func testALinkWithNothingToAddLeavesTheDraftAlone() {
        let result = apply("T", "texte", title: nil, url: nil, text: nil)
        XCTAssertEqual(result.title, "T")
        XCTAssertEqual(result.text, "texte")
        XCTAssertFalse(result.appended)
        // The caller must not reset the draft (secret switch, attachments) when nothing was appended.
        XCTAssertTrue(result.keepsDraft)
    }

    func testAnEmptyDraftIsNotKept() {
        XCTAssertFalse(apply("", "").keepsDraft)
    }
}
