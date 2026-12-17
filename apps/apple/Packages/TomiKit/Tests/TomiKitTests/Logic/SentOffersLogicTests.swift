import XCTest
@testable import TomiKit

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/ui/feed/SentOffersLogicTest.kt and of the "Send to a contact" cases of
// ItemMenuLogicTest.kt: the "Sent to contacts" section of the feed, and when an item offers "Send to a contact".
final class SentOffersLogicTests: XCTestCase {
    private let base = Date(timeIntervalSince1970: 1_764_583_200)
    private let peerA = FakeContactsCore.peerA
    private let peerB = "99999999-2222-4333-8444-555555555555"

    @MainActor
    private func contact(_ peer: String, _ name: String) -> Contact { FakeContactsCore.fakeContact(peer: peer, petname: name) }

    private func offer(
        _ id: String, _ state: OfferState, peer: String? = nil, created: Date? = nil, withdrawable: Bool? = nil, dismissable: Bool? = nil,
        names: [String] = ["devis.pdf"]
    ) -> OutgoingOffer {
        let at = created ?? base
        return OutgoingOffer(
            offerId: id, peerSpaceId: peer ?? peerA, state: state, createdAt: at, changedAt: at, expiresAt: at.addingTimeInterval(7 * 86_400),
            fileCount: names.count, totalBytes: Int64(10 * names.count), names: names, withdrawable: withdrawable ?? (state == .pending),
            dismissable: dismissable ?? (state != .pending && state != .uploading)
        )
    }

    // MARK: The rows

    @MainActor
    func testTheSectionIsEmptyWhileContactsAreNotOffered() {
        XCTAssertTrue(SentOffersLogic.rows(available: false, offers: [offer("1", .pending)], contacts: [contact(peerA, "Léa")]).isEmpty)
    }

    @MainActor
    func testTheCardsAreNewestFirstAndKnowTheirRecipientByTheNameGivenNow() {
        let rows = SentOffersLogic.rows(
            available: true,
            offers: [offer("old", .accepted, created: base), offer("new", .pending, peer: peerB, created: base.addingTimeInterval(60))],
            contacts: [contact(peerA, "Léa"), contact(peerB, "Marc")]
        )
        XCTAssertEqual(rows.map(\.offer.offerId), ["new", "old"])
        XCTAssertEqual(rows.map(\.recipientName), ["Marc", "Léa"])
    }

    func testAContactThatIsNotKnownAnyMoreLeavesTheNameEmpty() {
        let rows = SentOffersLogic.rows(available: true, offers: [offer("1", .notAccepted)], contacts: [])
        XCTAssertNil(rows[0].recipientName)
    }

    @MainActor
    func testARowNeverPrintsANameOrAFileName() {
        let rows = SentOffersLogic.rows(
            available: true, offers: [offer("1", .pending, names: ["devis-confidentiel.pdf"])], contacts: [contact(peerA, "Léa")]
        )
        // The three ways Swift prints a value, as for the model of the contacts (`ContactsRedactionTests`).
        var dumped = ""
        dump(rows[0], to: &dumped)
        for printed in [String(describing: rows[0]), String(reflecting: rows[0]), dumped] {
            XCTAssertFalse(printed.contains("Léa"), printed)
            XCTAssertFalse(printed.contains("devis"), printed)
        }
    }

    @MainActor
    func testTheSectionIsHiddenWhenThereIsNoCardAndWhileTheFeedIsFilteredOrSearched() {
        let rows = SentOffersLogic.rows(available: true, offers: [offer("1", .pending)], contacts: [contact(peerA, "Léa")])
        XCTAssertTrue(SentOffersLogic.showsSection(filter: .all, query: "", rows: rows))
        XCTAssertFalse(SentOffersLogic.showsSection(filter: .all, query: "", rows: []))
        XCTAssertFalse(SentOffersLogic.showsSection(filter: .files, query: "", rows: rows))
        XCTAssertFalse(SentOffersLogic.showsSection(filter: .all, query: "devis", rows: rows))
        XCTAssertTrue(SentOffersLogic.showsSection(filter: .all, query: "  ", rows: rows), "a blank search is no search")
    }

    // MARK: The state of a card

    func testEachStateHasItsWords() {
        XCTAssertEqual(OfferCards.label(offer("1", .uploading)), "contact_offer_uploading")
        XCTAssertEqual(OfferCards.label(offer("1", .pending)), "contact_offer_pending")
        XCTAssertEqual(OfferCards.label(offer("1", .accepted)), "contact_offer_accepted")
        XCTAssertEqual(OfferCards.label(offer("1", .withdrawn)), "contact_offer_withdrawn")
        XCTAssertEqual(OfferCards.label(offer("1", .failed)), "contact_offer_failed")
    }

    func testARefusalAnExpiryARemovedOrABlockedContactAllReadNotAccepted() {
        // The core folds them into one state, the sender is never told which; the card has one wording for it, the same as a failed send.
        let states = OfferState.allCases.filter { OfferCards.label(offer("1", $0)) == "contacts_not_accepted" }
        XCTAssertEqual(states, [.notAccepted])
    }

    func testWithdrawWhileItWaitsAndClearWhenItIsFinished() {
        XCTAssertEqual(OfferCards.action(offer("1", .pending)), .withdraw)
        for finished in [OfferState.accepted, .notAccepted, .withdrawn, .failed] {
            XCTAssertEqual(OfferCards.action(offer("1", finished)), .dismiss, "\(finished)")
        }
    }

    // MARK: "Send to a contact" on an item

    private let source = DeviceRef(id: "pc", name: "PC-Bureau")
    private let pdf = [Attachment(name: "devis.pdf", mime: "application/pdf", size: 10)]

    private func item(
        text: RichText? = nil, url: String? = nil, title: String? = nil, attachments: [Attachment] = [], secret: Bool = false,
        readPolicy: ReadPolicy = .normal
    ) -> TomiItem {
        TomiItem.readable(
            id: "1", sourceDevice: source, createdAt: base, title: title, text: text, url: url, attachments: attachments, secret: secret,
            readPolicy: readPolicy
        )
    }

    func testAFileItemOffersSendToAContact() {
        XCTAssertTrue(ContactSending.canSendItem(item(attachments: pdf), contactsAvailable: true))
    }

    func testNoEntryWhileContactsAreNotAvailable() {
        XCTAssertFalse(ContactSending.canSendItem(item(attachments: pdf), contactsAvailable: false))
    }

    func testAHiddenItemOffersItToo() {
        // It goes hidden, after a confirmation and an authentication (RecipientLogic.needsConfirmation).
        XCTAssertTrue(ContactSending.canSendItem(item(attachments: pdf, secret: true), contactsAvailable: true))
        XCTAssertTrue(ContactSending.canSendItem(item(text: RichText(plain: "court"), secret: true), contactsAvailable: true))
    }

    func testNoEntryForAnItemThatIsReadAndErasedOnFirstRead() {
        // Reading it once erases it: it is never sent on, and the core refuses it.
        XCTAssertFalse(ContactSending.canSendItem(item(attachments: pdf, readPolicy: .afterFirstRead), contactsAvailable: true))
        XCTAssertFalse(ContactSending.canSendItem(item(attachments: pdf, secret: true, readPolicy: .afterFirstRead), contactsAvailable: true))
    }

    func testAnItemWithATitleATextOrALinkGoesToAContactToo() {
        // A contact receives a message (title, text, link) with or without files.
        XCTAssertTrue(ContactSending.canSendItem(item(text: RichText(plain: "court")), contactsAvailable: true))
        XCTAssertTrue(ContactSending.canSendItem(item(url: "https://a.example"), contactsAvailable: true))
        XCTAssertTrue(ContactSending.canSendItem(item(text: RichText(plain: "a caption"), attachments: pdf), contactsAvailable: true))
        XCTAssertTrue(ContactSending.canSendItem(item(url: "https://a.example", attachments: pdf), contactsAvailable: true))
        XCTAssertTrue(ContactSending.canSendItem(item(title: "Devis", attachments: pdf), contactsAvailable: true))
    }

    func testNoEntryForAnItemThatCannotBeRead() {
        let unreadable = TomiItem(id: "1", content: .unreadable(.updateRequired), sourceDevice: source, createdAt: base)
        XCTAssertFalse(ContactSending.canSendItem(unreadable, contactsAvailable: true))
    }
}
