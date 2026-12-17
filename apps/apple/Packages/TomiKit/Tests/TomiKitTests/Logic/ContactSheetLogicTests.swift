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

    private func sent(
        names: [String] = [], message: OfferMessage = .empty, sizes: [Int64]? = nil, fileCount: Int? = nil
    ) -> OutgoingOffer {
        var o = offer(.pending, names: names)
        o.fileCount = fileCount ?? names.count
        o.message = message
        o.hasMessage = !message.isEmpty
        o.sizes = sizes ?? names.map { _ in 1 }
        return o
    }

    func testACardIsNamedByItsTitleThenItsFilesThenItsLinkThenItsText() {
        let all = OfferMessage(title: " Devis ", text: "Bonjour", url: "https://a.example")
        XCTAssertEqual(OfferCards.heading(sent(names: ["a.pdf"], message: all)), .title("Devis"))
        var noTitle = all
        noTitle.title = nil
        XCTAssertEqual(OfferCards.heading(sent(names: ["a.pdf", "b.pdf", "c.pdf"], message: noTitle)), .file(name: "a.pdf", more: 2))
        var blankTitle = all
        blankTitle.title = "  "
        XCTAssertEqual(OfferCards.heading(sent(message: blankTitle)), .title("https://a.example"))
        XCTAssertEqual(OfferCards.heading(sent(message: OfferMessage(text: "\n  \n Bonjour \nla suite"))), .title("Bonjour"))
    }

    func testAnOfferOfAnotherDeviceIsNamedByWhatIsKnownOfIt() {
        // Names unknown: the count. A message with no title known here: "Text".
        XCTAssertEqual(OfferCards.heading(sent(names: ["", "", ""], sizes: [])), .count(files: 3))
        var elsewhere = offer(.pending, names: [])
        elsewhere.hasMessage = true
        XCTAssertEqual(OfferCards.heading(elsewhere), .message)
        // Hidden content says that it is, whatever else the offer holds, and is not "known only in part": no device knows more.
        var hidden = sent(names: ["", ""], sizes: [])
        hidden.hidden = true
        XCTAssertEqual(OfferCards.heading(hidden), .hidden(files: 2))
        XCTAssertFalse(OfferCards.knownInPart(hidden))
        XCTAssertTrue(OfferCards.files(hidden).isEmpty)
    }

    func testTheFirstLineOfATextIsItsFirstNonBlankLine() {
        XCTAssertEqual(OfferCards.firstLine("  \n\tdeux \ntrois"), "deux")
        XCTAssertNil(OfferCards.firstLine(" \n "))
        XCTAssertNil(OfferCards.firstLine(nil))
    }

    func testTheDetailListsTheKnownFilesWithTheirSizesAndSaysWhenItKnowsOnlyPart() {
        func pairs(_ o: OutgoingOffer) -> [String] {
            OfferCards.files(o).map { file in
                let size = file.size.map { String($0) } ?? "?"
                return file.name + "=" + size
            }
        }
        let mine = sent(names: ["a.pdf", "b.png"], sizes: [5, 6])
        XCTAssertEqual(pairs(mine), ["a.pdf=5", "b.png=6"])
        XCTAssertFalse(OfferCards.knownInPart(mine))
        XCTAssertFalse(OfferCards.knownInPart(sent(message: OfferMessage(text: "x"))), "a message alone is known whole")
        let elsewhere = sent(names: ["a.pdf", ""], sizes: [])
        XCTAssertEqual(pairs(elsewhere), ["a.pdf=?"])
        XCTAssertTrue(OfferCards.knownInPart(elsewhere))
        // A message sent from another device: this one knows only that there is one.
        var message = offer(.pending, names: [])
        message.hasMessage = true
        XCTAssertTrue(OfferCards.knownInPart(message))
    }

    func testAHeadingNeverPrintsWhatItNames() {
        XCTAssertFalse(String(describing: OfferHeading.title("Devis-SECRET")).contains("SECRET"))
        XCTAssertFalse(String(describing: OfferHeading.file(name: "a-SECRET.pdf", more: 1)).contains("SECRET"))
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
        XCTAssertNotEqual(key(.hiddenNotAllowed), key(.filesOnly))
        XCTAssertNotEqual(key(.hiddenNotAllowed), key(.hiddenNotSupported))
        XCTAssertEqual(key(.closed), key(.offerNotFound))
        XCTAssertNotEqual(key(.claimed), key(.closed))
        XCTAssertNotEqual(key(.notFinished), key(.closed))
        XCTAssertNotEqual(key(.suspended), key(.noConfirmedRecipient))
        // Devices are no longer confirmed by the person: no device that can receive yet is "not ready", as an older app is.
        XCTAssertEqual(key(.noConfirmedRecipient), key(.recipientNotCapable))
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
