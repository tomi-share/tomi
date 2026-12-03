import XCTest
@testable import TomiKit

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/ui/contacts/ContactSheetLogicTest.kt and ContactMessagesTest.kt: the "Sent" cards of
// a contact's page, the name a person may type, and the message of every failure.
final class ContactSheetLogicTests: XCTestCase {
    private func offer(
        _ state: OfferState, withdrawable: Bool = false, names: [String] = ["a.pdf"], dismissable: Bool? = nil
    ) -> OutgoingOffer {
        OutgoingOffer(
            offerId: "offer-1", peerSpaceId: "peer", state: state, createdAt: Date(timeIntervalSince1970: 0),
            changedAt: Date(timeIntervalSince1970: 0), expiresAt: Date(timeIntervalSince1970: 0), fileCount: names.count, totalBytes: 10,
            names: names, withdrawable: withdrawable, dismissable: dismissable ?? (state != .uploading && state != .pending)
        )
    }

    // MARK: the cards

    func testEachStateOfAnOfferHasItsOwnWordsAndNotAcceptedIsTheSingleWording() {
        XCTAssertEqual(OfferCards.stateLabel(.uploading), "contact_offer_uploading")
        XCTAssertEqual(OfferCards.stateLabel(.pending), "contact_offer_pending")
        XCTAssertEqual(OfferCards.stateLabel(.accepted), "contact_offer_accepted")
        XCTAssertEqual(OfferCards.stateLabel(.notAccepted), "contacts_not_accepted")
        XCTAssertEqual(OfferCards.stateLabel(.withdrawn), "contact_offer_withdrawn")
        XCTAssertEqual(OfferCards.stateLabel(.failed), "contact_offer_failed")
        XCTAssertEqual(Set(OfferState.allCases.map { OfferCards.stateLabel($0) }).count, OfferState.allCases.count)
    }

    func testAnOfferThatCanBeTakenBackOffersWithdrawOneThatCanBeClearedOffersClearAnyOtherNothing() {
        XCTAssertEqual(OfferCards.action(offer(.pending, withdrawable: true)), .withdraw)
        XCTAssertEqual(OfferCards.action(offer(.uploading, withdrawable: true)), .withdraw)
        XCTAssertEqual(OfferCards.action(offer(.pending)), OfferAction.none)
        XCTAssertEqual(OfferCards.action(offer(.uploading)), OfferAction.none)
        for finished in [OfferState.accepted, .notAccepted, .withdrawn, .failed] {
            XCTAssertEqual(OfferCards.action(offer(finished)), .dismiss, "\(finished)")
        }
    }

    func testAWithdrawalThatIsNotSettledReadsBeingWithdrawnAndOffersNothingASettledOneReadsWithdrawnAndOffersClear() {
        let unsettled = offer(.withdrawn, dismissable: false)
        XCTAssertTrue(OfferCards.isBeingWithdrawn(unsettled))
        XCTAssertEqual(OfferCards.label(unsettled), "contact_offer_withdrawing")
        XCTAssertEqual(OfferCards.action(unsettled), OfferAction.none)
        XCTAssertEqual(OfferCards.detail(unsettled), OfferDetail.none)

        let settled = offer(.withdrawn, dismissable: true)
        XCTAssertFalse(OfferCards.isBeingWithdrawn(settled))
        XCTAssertEqual(OfferCards.label(settled), "contact_offer_withdrawn")
        XCTAssertEqual(OfferCards.action(settled), .dismiss)
        XCTAssertEqual(OfferCards.detail(settled), .changedAt)
    }

    func testOnlyAWithdrawnOfferCanBeBeingWithdrawnTheOthersKeepTheWordsOfTheirState() {
        for state in OfferState.allCases where state != .withdrawn {
            let card = offer(state, dismissable: false)
            XCTAssertFalse(OfferCards.isBeingWithdrawn(card), "\(state)")
            XCTAssertEqual(OfferCards.label(card), OfferCards.stateLabel(state), "\(state)")
        }
    }

    func testTheDetailIsTheWaitWhileTheOfferGoesAndTheTimeOfTheChangeOnceItIsOver() {
        XCTAssertEqual(OfferCards.detail(offer(.pending)), .expiresIn)
        XCTAssertEqual(OfferCards.detail(offer(.uploading)), .expiresIn)
        for over in [OfferState.accepted, .notAccepted, .failed] {
            XCTAssertEqual(OfferCards.detail(offer(over)), .changedAt, "\(over)")
        }
    }

    func testTheFirstNameIsTheFirstOneThisDeviceKnows() {
        XCTAssertEqual(OfferCards.firstName(offer(.pending)), "a.pdf")
        XCTAssertEqual(OfferCards.firstName(offer(.pending, names: ["", "b.pdf"])), "b.pdf")
        // An offer another device made: only some names are known.
        XCTAssertNil(OfferCards.firstName(offer(.pending, names: ["", ""])))
        XCTAssertNil(OfferCards.firstName(offer(.pending, names: [])))
    }

    // MARK: the name

    func testATypedNameLosesItsControlCharactersAndIsCutTo255Bytes() {
        XCTAssertEqual(PetnameInput.clamp("Léa"), "Léa")
        XCTAssertEqual(PetnameInput.clamp("a\u{0000}b\n"), "ab")
        let clamped = PetnameInput.clamp(String(repeating: "é", count: 200))
        XCTAssertLessThanOrEqual(clamped.utf8.count, PetnameInput.maxBytes)
        // 2 bytes each: 127 fit, the cut is never inside a character.
        XCTAssertEqual(clamped.unicodeScalars.count, 127)
        // A character of four bytes is kept whole or left out.
        let emoji = PetnameInput.clamp("a" + String(repeating: "😀", count: 100))
        XCTAssertLessThanOrEqual(emoji.utf8.count, PetnameInput.maxBytes)
        XCTAssertEqual(emoji, "a" + String(repeating: "😀", count: 63))
    }

    func testTheNameSentToTheCoreIsTrimmedAndABlankOneIsNotSent() {
        XCTAssertEqual(PetnameInput.submitted("  Léa  "), "Léa")
        XCTAssertNil(PetnameInput.submitted("   "))
        XCTAssertNil(PetnameInput.submitted("\n\t"))
        XCTAssertNil(PetnameInput.submitted(""))
    }

    // MARK: the messages

    func testEveryFailureHasAMessageKeyAndNotAcceptedIsOneWording() {
        for failure in ContactFailure.allCases {
            XCTAssertFalse(ContactMessages.key(of: failure).isEmpty, "\(failure)")
        }
        XCTAssertEqual(ContactMessages.key(of: ContactFailure.notAccepted), "contacts_not_accepted")
        XCTAssertEqual(ContactMessages.key(of: ContactFailure.offerExpired), "contacts_not_accepted")
        // The state of a sent offer says the very same thing.
        XCTAssertEqual(OfferCards.stateLabel(.notAccepted), "contacts_not_accepted")
    }

    func testNoOtherFailureReadsLikeNotAcceptedAndNoneTellsRemovedBlockedOrRefusedApart() {
        let same = ContactFailure.allCases.filter { ContactMessages.key(of: $0) == "contacts_not_accepted" }
        XCTAssertEqual(Set(same), [.notAccepted, .offerExpired])
        let notAccepted = ContactMessages.key(of: ContactFailure.notAccepted)
        XCTAssertNotEqual(notAccepted, ContactMessages.key(of: ContactFailure.contactNotFound))
        XCTAssertNotEqual(notAccepted, ContactMessages.key(of: ContactFailure.contactBlocked))
        XCTAssertNotEqual(notAccepted, ContactMessages.key(of: ContactFailure.closed))
    }

    func testFailuresThatMeanTheSameThingToThePersonShareAMessageTheOthersDoNot() {
        func key(_ failure: ContactFailure) -> String { ContactMessages.key(of: failure) }
        XCTAssertEqual(key(.exchangeBusy), key(.channelLimit))
        XCTAssertEqual(key(.hiddenNotAllowed), key(.filesOnly))
        XCTAssertEqual(key(.closed), key(.offerNotFound))
        XCTAssertNotEqual(key(.claimed), key(.closed))
        XCTAssertNotEqual(key(.notFinished), key(.closed))
        XCTAssertNotEqual(key(.suspended), key(.noConfirmedRecipient))
        XCTAssertNotEqual(key(.noConfirmedRecipient), key(.recipientNotCapable))
        XCTAssertNotEqual(key(.wrongCode), key(.invalidCode))
    }

    func testANetworkFailureSaysToCheckTheConnectionAnUnknownOneIsUnexpected() {
        XCTAssertEqual(ContactMessages.key(of: ContactFailure.network), "snackbar_action_failed")
        XCTAssertEqual(ContactMessages.key(of: ContactFailure.unexpected), "contacts_error_unexpected")
    }

    func testAContactFailureSaysWhyAnyOtherErrorIsUnexpected() {
        struct Boom: Error {}
        XCTAssertEqual(ContactMessages.key(of: ContactFailure.suspended as Error), "contacts_error_suspended")
        XCTAssertEqual(ContactMessages.key(of: Boom()), "contacts_error_unexpected")
        XCTAssertEqual(ContactMessages.key(of: CancellationError()), "contacts_error_unexpected")
    }
}

// The layout of the safety code (Android keeps it in the screen: `chunked(3).joinToString`).
final class SafetyCodeLayoutTests: XCTestCase {
    func testTwentyDigitsAreThreeGroupsThenTwo() {
        let groups = SafetyCode("9257 6426 4818 1552 7200").groups()
        XCTAssertEqual(groups.count, 5)
        XCTAssertEqual(SafetyCodeLayout.lines(groups), ["9257 6426 4818", "1552 7200"])
    }

    func testAnyOtherSeparatorGivesTheSameLines() {
        let groups = SafetyCode("9257-6426\u{00A0}4818\u{202F}1552 7200").groups()
        XCTAssertEqual(SafetyCodeLayout.lines(groups), ["9257 6426 4818", "1552 7200"])
    }

    func testNoGroupsIsNoLine() {
        XCTAssertEqual(SafetyCodeLayout.lines([]), [])
    }
}
