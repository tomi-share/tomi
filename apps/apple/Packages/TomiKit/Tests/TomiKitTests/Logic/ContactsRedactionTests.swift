import XCTest
@testable import TomiKit

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/core/ContactsRedactionTest.kt.
//
// A name is content (AGENTS.md, golden rule 3) and a code is a secret: nothing of the contacts model prints one, in a log line, a crash
// report or a `"\(state)"`. Every type that holds a name, a path or a code is checked with distinctive values, through the three ways
// Swift prints a value (`String(describing:)`, `String(reflecting:)`, `dump`).
final class ContactsRedactionTests: XCTestCase {
    private let needles = ["PETNAME", "PRESENTED", "DISPLAY", "SECRET-FILE", "SECRET-PATH", "SECRET-TITLE", "SECRET-TEXT", "SECRET-LINK", "9257", "6426", "482913", "482 913", "4821-crayon", "AAAA BBBB"]
    private let peer = "11111111-2222-4333-8444-555555555555"
    private let epoch = Date(timeIntervalSince1970: 0)

    private func assertClean(_ values: Any..., file: StaticString = #filePath, line: UInt = #line) {
        for value in values {
            var dumped = ""
            dump(value, to: &dumped)
            for printed in [String(describing: value), String(reflecting: value), dumped] {
                for needle in needles {
                    XCTAssertFalse(printed.contains(needle), "\(printed) leaks \(needle)", file: file, line: line)
                }
            }
        }
    }

    private var safety: SafetyCode { SafetyCode("9257 6426 4818 1552 7200") }
    private var device: ContactDevice {
        ContactDevice(key: Data(repeating: 7, count: 32), fingerprint: "AAAA BBBB CCCC DDDD", capable: true, confirmed: true)
    }

    private var contact: Contact {
        Contact(
            peerSpaceId: peer, petname: "Léa-PETNAME", presentedName: "Léa-PRESENTED", state: .active, level: .inPerson,
            favourite: true, blocked: false, lastUsed: epoch, safetyCode: safety, devices: [device], needsVerification: false,
            canSend: true
        )
    }

    private var sender: RequestSender { RequestSender(peerSpaceId: peer, petname: "Léa-PETNAME", level: .remote) }
    private var preview: RequestPreview {
        RequestPreview(
            files: [RequestFile(name: "a-SECRET-FILE.pdf", size: 5)], totalBytes: 5, keepSuggestion: .seconds(3600), message: message
        )
    }

    private var message: OfferMessage {
        OfferMessage(title: "a-SECRET-TITLE", text: "a-SECRET-TEXT", markdown: true, url: "https://SECRET-LINK.example")
    }

    private var request: ContactRequest {
        ContactRequest(
            offerId: "offer-1", from: sender, status: .pending, receivedAt: epoch, expiresAt: epoch, handledElsewhere: false,
            reason: nil, itemId: nil, preview: preview
        )
    }

    private var offer: OutgoingOffer {
        OutgoingOffer(
            offerId: "offer-2", peerSpaceId: peer, state: .pending, createdAt: epoch, changedAt: epoch, expiresAt: epoch, fileCount: 1,
            totalBytes: 5, names: ["a-SECRET-FILE.pdf"], withdrawable: true, dismissable: false, message: message, hasMessage: true,
            sizes: [5]
        )
    }

    private var provenance: Provenance { Provenance(peerSpaceId: peer, petname: "Léa-PETNAME", level: .inPerson, acceptedAt: epoch) }
    private var prompt: ContactExchangePrompt {
        ContactExchangePrompt(
            verificationCode: VerificationCode("482 913"), safetyCode: safety, displayName: "Léa-DISPLAY", level: .inPerson,
            reverify: false, fullCodeRequired: false, peerSpaceId: peer, peerDeviceCount: 1
        )
    }

    func testTheRecordsOfTheModelNeverPrintANameOrACode() {
        assertClean(contact, device, sender, preview, request, offer, provenance, prompt, safety, VerificationCode("482 913"))
        assertClean(SensitiveText("4821-crayon-renard"), RequestFile(name: "a-SECRET-FILE.pdf", size: 5))
        assertClean(OfferFile(path: "/SECRET-PATH/a-SECRET-FILE.pdf", name: "a-SECRET-FILE.pdf"), message)
    }

    func testTheContainersOfThemDoNotEither() {
        assertClean(
            [contact], [request], [offer], ["k": contact], (contact, request), Optional(contact),
            TomiItem.readable(id: "i", sourceDevice: DeviceRef(id: "d", name: "n"), createdAt: epoch, provenance: provenance)
        )
    }

    func testTheSafetyCodeIsOnlyReachableOnPurpose() {
        XCTAssertFalse(safety.groups().isEmpty)
        XCTAssertFalse(safety.description.contains("9257"))
        XCTAssertFalse(contact.description.contains("1552"))
        XCTAssertEqual(safety.groups(), ["9257", "6426", "4818", "1552", "7200"])
    }

    func testTheShapeIsStillThere() {
        // What is printed is useful to read a log, and carries no content.
        XCTAssertTrue(contact.description.contains("devices=1"))
        XCTAssertTrue(request.description.contains("offer-1"))
        XCTAssertTrue(offer.description.contains("fileCount=1"))
        XCTAssertTrue(provenance.description.contains("inPerson"))
        XCTAssertTrue(sender.description.contains("level=remote"))
    }

    func testTheFailuresOfTheContactsCarryNoNameEither() {
        // A failure is a bare case: there is nothing in it to print but its name.
        for failure in ContactFailure.allCases { assertClean(failure) }
        XCTAssertEqual(String(describing: ContactFailure.notAccepted), "notAccepted")
    }

    func testAnItemWithAProvenanceKeepsItsNameOutOfItsDescription() {
        let item = TomiItem.readable(id: "i", sourceDevice: DeviceRef(id: "d", name: "n"), createdAt: epoch, provenance: provenance)
        assertClean(item)
        XCTAssertEqual(item.provenance, provenance)
    }

    func testTheProvenanceDefaultsToNoneInTheModel() {
        XCTAssertNil(TomiItem.readable(id: "i", sourceDevice: DeviceRef(id: "d", name: "n"), createdAt: epoch).provenance)
        XCTAssertNil(TomiItem(id: "u", content: .unreadable(.updateRequired), sourceDevice: DeviceRef(id: "d", name: "n"), createdAt: epoch).provenance)
    }

    func testTheProvenanceIsPartOfTheEqualityOfAnItem() {
        let plain = TomiItem.readable(id: "i", sourceDevice: DeviceRef(id: "d", name: "n"), createdAt: epoch)
        let accepted = TomiItem.readable(id: "i", sourceDevice: DeviceRef(id: "d", name: "n"), createdAt: epoch, provenance: provenance)
        XCTAssertNotEqual(plain, accepted)
        XCTAssertEqual(accepted, accepted)
        // A reuse of the previous read keeps the provenance of the fresh one.
        XCTAssertEqual(ItemReuse.reuseUnchanged(previous: [plain], fresh: [accepted]).first?.provenance, provenance)
    }

    func testTheVerificationCodeIsShownInGroupsAndOnlyOnPurpose() {
        let code = VerificationCode("305 718")
        XCTAssertEqual(code.digits, "305718")
        XCTAssertEqual(code.grouped, "305 718")
        XCTAssertEqual(VerificationCode("12345").grouped, "123 45")
        XCTAssertEqual(VerificationCode("").grouped, "")
        XCTAssertEqual(SensitiveText("4821-crayon-renard").reveal(), "4821-crayon-renard")
        XCTAssertTrue(SensitiveText("  ").isBlank)
        XCTAssertFalse(SensitiveText("x").isBlank)
    }

    func testTheSafetyCodeIsReadInItsGroups() {
        XCTAssertEqual(SafetyCode("9257 6426").groups(), ["9257", "6426"])
        XCTAssertEqual(SafetyCode("9257  6426 ").groups(), ["9257", "6426"])
        XCTAssertEqual(SafetyCode("9257-6426").groups(), ["9257", "6426"])
        XCTAssertEqual(SafetyCode("9257\u{00A0}6426").groups(), ["9257", "6426"])
        XCTAssertEqual(SafetyCode("").groups(), [])
    }
}
