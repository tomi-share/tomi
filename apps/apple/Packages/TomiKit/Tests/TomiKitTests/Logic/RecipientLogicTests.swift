import XCTest
@testable import TomiKit

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/ui/send/RecipientLogicTest.kt: the "Recipient" section: who the chips show, who can
// be chosen, and what choosing a contact does to the rest of the form.
@MainActor
final class RecipientLogicTests: XCTestCase {
    private func peer(_ n: Int) -> String { "00000000-0000-4000-8000-00000000000\(n)" }

    private func contact(
        _ n: Int, _ name: String, used: TimeInterval? = nil, favourite: Bool = false, state: ContactLinkState = .active
    ) -> Contact {
        var contact = FakeContactsCore.fakeContact(peer: peer(n), petname: name, state: state, lastUsed: used.map { Date(timeIntervalSince1970: $0) })
        contact.favourite = favourite
        return contact
    }

    private var lea: Recipient { .contact(peer: peer(1), petname: "Léa") }
    private func names(_ contacts: [Contact]) -> [String] { contacts.map(\.petname) }

    private func formRules(
        _ recipient: Recipient, hasText: Bool, hasFiles: Bool, secret: Bool, receivesHidden: Bool = true, filesIncomplete: Bool = false
    ) -> RecipientRules {
        RecipientLogic.rules(
            recipient, hasText: hasText, hasFiles: hasFiles, secret: secret, receivesHidden: receivesHidden, filesIncomplete: filesIncomplete
        )
    }

    // MARK: The rules of the form

    func testMyDevicesIsTheDefaultAndEveryQuickPathStaysOnIt() {
        XCTAssertEqual(RecipientLogic.quickPath, .myDevices)
        for secret in [false, true] {
            let rules = formRules(.myDevices, hasText: true, hasFiles: false, secret: secret)
            XCTAssertTrue(rules.canSend)
            XCTAssertEqual(rules.hint, .none)
            XCTAssertFalse(rules.expiryIsSuggestion)
            XCTAssertFalse(RecipientLogic.needsConfirmation(.myDevices, hidden: secret), "nothing to confirm")
        }
    }

    func testAContactGetsAMessageFilesOrBoth() {
        for (hasText, hasFiles) in [(false, true), (true, false), (true, true)] {
            let rules = formRules(lea, hasText: hasText, hasFiles: hasFiles, secret: false, receivesHidden: false)
            XCTAssertTrue(rules.canSend, "text=\(hasText) files=\(hasFiles)")
            XCTAssertEqual(rules.hint, .approval)
        }
    }

    func testAnEmptyDraftGoesToNobody() {
        let empty = formRules(lea, hasText: false, hasFiles: false, secret: false)
        XCTAssertFalse(empty.canSend)
        XCTAssertEqual(empty.hint, .approval, "the line still says that the contact accepts first")
        XCTAssertFalse(formRules(lea, hasText: false, hasFiles: false, secret: true).canSend)
    }

    func testHiddenContentThatCannotBeReadThenAnIncompleteShareAreSaidBeforeTheApproval() {
        // The length of the message is no rule of the form: a contact has the limit of an item (1 MiB in all), which the core checks.
        XCTAssertEqual(
            formRules(lea, hasText: true, hasFiles: true, secret: true, receivesHidden: false, filesIncomplete: true).hint,
            .hiddenNotSupported
        )
        for secret in [false, true] {
            let incomplete = formRules(lea, hasText: true, hasFiles: true, secret: secret, filesIncomplete: true)
            XCTAssertFalse(incomplete.canSend)
            XCTAssertEqual(incomplete.hint, .filesIncomplete)
        }
    }

    func testHiddenContentGoesOnlyToAContactWhoCanReadItAndIsAlwaysConfirmed() {
        for (hasText, hasFiles) in [(false, true), (true, false), (true, true)] {
            let hidden = formRules(lea, hasText: hasText, hasFiles: hasFiles, secret: true)
            XCTAssertTrue(hidden.canSend, "text=\(hasText) files=\(hasFiles)")
            XCTAssertEqual(hidden.hint, .approval)
            XCTAssertFalse(hidden.expiryOptions.contains(.afterFirstRead), "never After reading")
            let older = formRules(lea, hasText: hasText, hasFiles: hasFiles, secret: true, receivesHidden: false)
            XCTAssertFalse(older.canSend)
            XCTAssertEqual(older.hint, .hiddenNotSupported)
        }
        XCTAssertTrue(RecipientLogic.needsConfirmation(lea, hidden: true))
        XCTAssertFalse(RecipientLogic.needsConfirmation(lea, hidden: false))
    }

    func testAContactWhoCannotReadHiddenContentIsDisabledForItOnlyAndStaysChosen() {
        var older = contact(1, "Léa")
        older.canSendHidden = false
        XCTAssertEqual(RecipientLogic.availability(older), .ready)
        XCTAssertEqual(RecipientLogic.availability(older, hidden: true), .noHidden)
        XCTAssertEqual(RecipientLogic.unavailableKey(.noHidden), "recipient_contact_no_hidden")
        XCTAssertEqual(RecipientLogic.availability(contact(1, "Léa"), hidden: true), .ready)
        XCTAssertFalse(RecipientLogic.receivesHidden(lea, contacts: [older]))
        XCTAssertTrue(RecipientLogic.receivesHidden(lea, contacts: [contact(1, "Léa")]))
        XCTAssertTrue(RecipientLogic.receivesHidden(lea, contacts: []), "not listed yet: looked up again when sending")
        XCTAssertTrue(RecipientLogic.receivesHidden(.myDevices, contacts: [older]))
        // Chosen before the content became hidden: never replaced behind the person's back.
        XCTAssertEqual(RecipientLogic.resolve(lea, contacts: [older]), lea)
        older.blocked = true
        XCTAssertEqual(RecipientLogic.availability(older, hidden: true), .blocked, "the other reasons come first")
    }

    func testSomeFilesLeftOutMakeTheOfferIncomplete() {
        let rules = formRules(lea, hasText: false, hasFiles: true, secret: false, filesIncomplete: true)
        XCTAssertFalse(rules.canSend)
        XCTAssertEqual(rules.hint, .filesIncomplete)
    }

    func testTheExpiryChipsOfAContactDropAfterReadingAndMeanASuggestion() {
        let forLea = formRules(lea, hasText: false, hasFiles: true, secret: false)
        XCTAssertEqual(forLea.expiryOptions, [.never, .hour1, .day1, .day7, .day30])
        XCTAssertFalse(forLea.expiryOptions.contains(.afterFirstRead))
        XCTAssertTrue(forLea.expiryIsSuggestion)
        // For the person's own devices the options are the ones of always.
        XCTAssertEqual(
            formRules(.myDevices, hasText: true, hasFiles: false, secret: true).expiryOptions,
            ExpiryPolicy.options(secret: true, hasAttachment: false)
        )
    }

    func testTheKeepTimeSentToTheCoreIsANumberOfSecondsAndNoneForNever() {
        XCTAssertNil(ExpiryPolicy.keepSecs(.never))
        XCTAssertEqual(ExpiryPolicy.keepSecs(.hour1), 3_600)
        XCTAssertEqual(ExpiryPolicy.keepSecs(.day1), 86_400)
        XCTAssertEqual(ExpiryPolicy.keepSecs(.day7), 7 * 86_400)
        // 30 days is the core's own maximum (2 592 000 s).
        XCTAssertEqual(ExpiryPolicy.keepSecs(.day30), 2_592_000)
        // "After first read" has no duration: never a suggestion.
        XCTAssertNil(ExpiryPolicy.keepSecs(.afterFirstRead))
        // Only a contact is given a suggestion.
        XCTAssertNil(RecipientLogic.keepSecs(.myDevices, expiry: .day7))
        XCTAssertEqual(RecipientLogic.keepSecs(lea, expiry: .day7), 7 * 86_400)
    }

    func testTurningToAContactKeepsAChoiceItCanHaveAndDropsTheOthersToNever() {
        XCTAssertEqual(ExpiryPolicy.onRecipientIsContact(.day7), .day7)
        XCTAssertEqual(ExpiryPolicy.onRecipientIsContact(.afterFirstRead), .never)
    }

    // MARK: The chip row

    func testTheSectionIsHiddenWithNoContact() {
        XCTAssertFalse(RecipientLogic.showsSection([]))
        XCTAssertTrue(RecipientLogic.showsSection([contact(1, "Léa")]))
    }

    func testTheChipRowShowsTheContactsLastSentToMostRecentFirst() {
        let all = [contact(1, "Adrien", used: 10), contact(2, "Bruno", used: 40), contact(3, "Camille", used: 30), contact(4, "Dina", used: 20)]
        XCTAssertEqual(names(RecipientLogic.chipRow(all)), ["Bruno", "Camille", "Dina"])
    }

    func testFewerThanThreeRecentsAreFilledWithFavouritesThenAToZ() {
        let all = [
            contact(1, "Zoé", used: 10), contact(2, "Yann", favourite: true), contact(3, "Alice"), contact(4, "Bruno"),
            contact(5, "Xavier", favourite: true),
        ]
        // One recent (Zoé), then the favourites A to Z (Xavier, Yann): the row is full, Alice and Bruno stay behind "All".
        XCTAssertEqual(names(RecipientLogic.chipRow(all)), ["Zoé", "Xavier", "Yann"])
    }

    func testWithNoRecentAndNoFavouriteTheRowIsTheFirstThreeByName() {
        let all = [contact(1, "Émile"), contact(2, "Bruno"), contact(3, "Alice"), contact(4, "Zoé")]
        // Accent-insensitive order: Alice, Bruno, Émile.
        XCTAssertEqual(names(RecipientLogic.chipRow(all)), ["Alice", "Bruno", "Émile"])
    }

    func testAContactIsInTheRowOnceEvenWhenItIsRecentAndAFavourite() {
        let all = [contact(1, "Léa", used: 5, favourite: true), contact(2, "Marc")]
        XCTAssertEqual(names(RecipientLogic.chipRow(all)), ["Léa", "Marc"])
    }

    func testTheThreeArgumentFormFillsTheSameWay() {
        let recents = [contact(1, "Léa", used: 9)]
        let favourites = [contact(2, "Marc", favourite: true)]
        let all = [contact(1, "Léa", used: 9), contact(2, "Marc", favourite: true), contact(3, "Nina"), contact(4, "Omar")]
        XCTAssertEqual(names(RecipientLogic.chipRow(recents: recents, favourites: favourites, all: all)), ["Léa", "Marc", "Nina"])
    }

    func testAContactChosenInThePickerTakesTheFirstPlaceOfTheRowAndTheLastChipMakesRoom() {
        let all = [contact(1, "Alice"), contact(2, "Bruno"), contact(3, "Camille"), contact(4, "Zoé")]
        let row = RecipientLogic.chipRow(all, selectedPeer: peer(4))
        XCTAssertEqual(names(row), ["Zoé", "Alice", "Bruno"])
        XCTAssertEqual(row.count, 3)
    }

    func testTheAllChipIsThereOnlyWhenTheRowDoesNotShowEverybody() {
        let three = [contact(1, "Alice"), contact(2, "Bruno"), contact(3, "Camille")]
        XCTAssertFalse(RecipientLogic.showsAllChip(three, row: RecipientLogic.chipRow(three)))
        let four = three + [contact(4, "Dina")]
        XCTAssertTrue(RecipientLogic.showsAllChip(four, row: RecipientLogic.chipRow(four)))
    }

    // MARK: Who can be chosen

    func testASuspendedLinkAContactWithNoConfirmedDeviceAndABlockedOneCannotBeChosen() {
        XCTAssertEqual(RecipientLogic.availability(contact(1, "Léa")), .ready)
        XCTAssertEqual(RecipientLogic.availability(contact(1, "Léa", state: .suspended)), .suspended)
        var notReady = contact(1, "Léa")
        notReady.canSend = false
        XCTAssertEqual(RecipientLogic.availability(notReady), .notReady)
        var blocked = contact(1, "Léa")
        blocked.blocked = true
        XCTAssertEqual(RecipientLogic.availability(blocked), .blocked)
        XCTAssertNil(RecipientLogic.unavailableKey(.ready))
        XCTAssertEqual(RecipientLogic.unavailableKey(.blocked), "recipient_contact_blocked")
        XCTAssertEqual(RecipientLogic.unavailableKey(.notReady), "recipient_contact_not_ready")
    }

    func testAContactCanBeChosenOnlyWhileTheRelayOffersContactsAndItsLinkWorks() {
        XCTAssertTrue(RecipientLogic.canChoose(contact(1, "Léa"), offered: true))
        XCTAssertFalse(RecipientLogic.canChoose(contact(1, "Léa"), offered: false), "contacts not offered")
        XCTAssertFalse(RecipientLogic.canChoose(contact(1, "Léa", state: .suspended), offered: true))
        var notReady = contact(1, "Léa")
        notReady.canSend = false
        XCTAssertFalse(RecipientLogic.canChoose(notReady, offered: true))
        var blocked = contact(1, "Léa")
        blocked.blocked = true
        XCTAssertFalse(RecipientLogic.canChoose(blocked, offered: true))
    }

    func testAChosenContactThatIsGoneOrCannotReceiveAnyMoreIsBackToMyDevices() {
        let contacts = [contact(1, "Léa"), contact(2, "Marc", state: .suspended)]
        XCTAssertEqual(RecipientLogic.resolve(.myDevices, contacts: contacts), .myDevices)
        XCTAssertEqual(RecipientLogic.resolve(lea, contacts: contacts), .contact(peer: peer(1), petname: "Léa"))
        XCTAssertEqual(RecipientLogic.resolve(.contact(peer: peer(2), petname: "Marc"), contacts: contacts), .myDevices)
        XCTAssertEqual(RecipientLogic.resolve(.contact(peer: peer(9), petname: "Gone"), contacts: contacts), .myDevices)
        // A rename since the choice is followed.
        XCTAssertEqual(RecipientLogic.resolve(lea, contacts: [contact(1, "Léa M.")]), .contact(peer: peer(1), petname: "Léa M."))
    }

    func testARecipientNeverPrintsAName() {
        var dumped = ""
        dump(lea, to: &dumped)
        for printed in [String(describing: lea), String(reflecting: lea), dumped] { XCTAssertFalse(printed.contains("Léa"), printed) }
    }

    func testOnlyTheContactsOfARelayThatOffersContactsAreSelectable() {
        let fake = FakeContactsCore(available: true)
        fake.state.contacts = [contact(1, "Léa")]
        XCTAssertEqual(fake.selectable.count, 1)
        fake.setAvailable(false)
        XCTAssertTrue(fake.selectable.isEmpty)
    }

    // MARK: The picker

    private func shape(_ model: PickerModel) -> [String] {
        model.entries.map {
            switch $0 {
            case .myDevices: "devices"
            case .recentHeader: "recent"
            case .favouritesHeader: "favourites"
            case let .allHeader(count): "all:\(count)"
            case let .letter(letter): "letter:\(letter)"
            case let .row(contact, _): "row:\(contact.petname)"
            }
        }
    }

    func testThePickerListsMyDevicesTheRecentsTheFavouritesThenEverybodyByLetter() {
        let all = [contact(1, "Alice", used: 5), contact(2, "Bruno", favourite: true), contact(3, "Camille")]
        let model = RecipientLogic.pickerModel(all, query: "", myDevices: true)
        XCTAssertEqual(
            shape(model),
            ["devices", "recent", "row:Alice", "favourites", "row:Bruno", "all:3", "letter:A", "row:Alice", "letter:B", "row:Bruno", "letter:C", "row:Camille"]
        )
        XCTAssertEqual(model.letters, ["A", "B", "C"])
        // A contact in several parts has a key per part.
        let keys = model.entries.map(\.key)
        XCTAssertEqual(keys.count, Set(keys).count)
    }

    func testThePickerOfAnItemHasNoMyDevicesRow() {
        let model = RecipientLogic.pickerModel([contact(1, "Alice")], query: "", myDevices: false)
        XCTAssertFalse(model.entries.contains(.myDevices))
    }

    func testTheSearchIgnoresAccentsAndCaseAndShowsOnlyTheAnswers() {
        let all = [contact(1, "Élodie", used: 3), contact(2, "Bruno"), contact(3, "Elodie Martin")]
        let model = RecipientLogic.pickerModel(all, query: "elo", myDevices: true)
        let rows = model.entries.compactMap { entry -> String? in if case let .row(contact, _) = entry { contact.petname } else { nil } }
        XCTAssertEqual(rows, ["Élodie", "Elodie Martin"])
        // A search wants the answer, not a second copy of it: no my devices, no recents, no favourites.
        XCTAssertFalse(model.entries.contains(.myDevices) || model.entries.contains(.recentHeader) || model.entries.contains(.favouritesHeader))
        XCTAssertEqual(model.matching, 2)
        XCTAssertTrue(RecipientLogic.pickerModel(all, query: "zzz", myDevices: true).entries.isEmpty)
    }

    func testTheIndexRailAppearsOnALongListAndFindsALetter() {
        let all = "ABCDEFG".enumerated().map { contact($0.offset + 1, "\($0.element)-name") }
        let model = RecipientLogic.pickerModel(all, query: "", myDevices: false)
        XCTAssertTrue(model.showsIndex)
        let index = try? XCTUnwrap(model.indexOfLetter("D"))
        XCTAssertEqual(index.map { model.entries[$0] }, PickerEntry.letter("D"))
        XCTAssertNil(model.indexOfLetter("Z"))
        XCTAssertFalse(RecipientLogic.pickerModel(Array(all.prefix(2)), query: "", myDevices: false).showsIndex)
    }

    func testTheAccessorsOfARecipientSayWhoItIs() {
        XCTAssertNil(Recipient.myDevices.contactPeer)
        XCTAssertEqual(Recipient.myDevices.contactName, "")
        let contact = Recipient.contact(peer: "peer-1", petname: "Léa")
        XCTAssertEqual(contact.contactPeer, "peer-1")
        XCTAssertEqual(contact.contactName, "Léa")
    }
}
