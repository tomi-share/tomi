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

    // MARK: The rules of the form

    func testMyDevicesIsTheDefaultAndEveryQuickPathStaysOnIt() {
        XCTAssertEqual(RecipientLogic.quickPath, .myDevices)
        let rules = RecipientLogic.rules(.myDevices, hasText: true, hasFiles: false, secret: false)
        XCTAssertTrue(rules.canSend)
        XCTAssertEqual(rules.hint, .none)
        XCTAssertTrue(rules.secretSwitchEnabled)
        XCTAssertFalse(rules.expiryIsSuggestion)
    }

    func testAContactGetsAMessageFilesOrBoth() {
        for (hasText, hasFiles) in [(false, true), (true, false), (true, true)] {
            let rules = RecipientLogic.rules(lea, hasText: hasText, hasFiles: hasFiles, secret: false)
            XCTAssertTrue(rules.canSend, "text=\(hasText) files=\(hasFiles)")
            XCTAssertEqual(rules.hint, .approval)
        }
    }

    func testAnEmptyDraftGoesToNobody() {
        let rules = RecipientLogic.rules(lea, hasText: false, hasFiles: false, secret: false)
        XCTAssertFalse(rules.canSend)
        XCTAssertEqual(rules.hint, .approval, "the line still says that the contact accepts first")
    }

    func testAMessageOverTheLimitsOfAContactIsNotSentToOne() {
        let rules = RecipientLogic.rules(lea, hasText: true, hasFiles: true, secret: false, tooLong: true)
        XCTAssertFalse(rules.canSend)
        XCTAssertEqual(rules.hint, .tooLong)
        // The person's own devices take it as it is.
        let mine = RecipientLogic.rules(.myDevices, hasText: true, hasFiles: false, secret: false, tooLong: true)
        XCTAssertTrue(mine.canSend)
        XCTAssertEqual(mine.hint, .none)
        // Hidden content and an incomplete share say so first.
        XCTAssertEqual(RecipientLogic.rules(lea, hasText: true, hasFiles: false, secret: true, tooLong: true).hint, .hiddenContent)
        XCTAssertEqual(
            RecipientLogic.rules(lea, hasText: true, hasFiles: true, secret: false, filesIncomplete: true, tooLong: true).hint,
            .filesIncomplete
        )
    }

    func testTheLimitsOfAContactAreCountedInUTF8BytesAsTheCoreCountsThem() {
        func repeated(_ s: String, _ n: Int) -> String { String(repeating: s, count: n) }
        XCTAssertFalse(RecipientLogic.exceedsContactLimits(title: nil, text: nil, url: nil))
        XCTAssertFalse(RecipientLogic.exceedsContactLimits(
            title: repeated("a", 512), text: repeated("b", 10_240), url: "https://" + repeated("c", 2_040)
        ))
        XCTAssertTrue(RecipientLogic.exceedsContactLimits(title: repeated("a", 513), text: nil, url: nil))
        XCTAssertTrue(RecipientLogic.exceedsContactLimits(title: nil, text: repeated("b", 10_241), url: nil))
        XCTAssertTrue(RecipientLogic.exceedsContactLimits(title: nil, text: nil, url: "https://" + repeated("c", 2_041)))
        // "é" is two bytes: 256 of them fill a title, 257 overflow it.
        XCTAssertFalse(RecipientLogic.exceedsContactLimits(title: repeated("é", 256), text: nil, url: nil))
        XCTAssertTrue(RecipientLogic.exceedsContactLimits(title: repeated("é", 257), text: nil, url: nil))
    }

    func testHiddenContentNeverGoesToAContactWhateverElseIsTrue() {
        let rules = RecipientLogic.rules(lea, hasText: false, hasFiles: true, secret: true)
        XCTAssertFalse(rules.canSend)
        XCTAssertEqual(rules.hint, .hiddenContent)
        XCTAssertFalse(rules.contactsEnabled, "no contact can be chosen while the content is hidden")
        // And on the way to a contact the switch is off, so the content cannot become hidden under a contact.
        XCTAssertFalse(RecipientLogic.rules(lea, hasText: false, hasFiles: true, secret: false).secretSwitchEnabled)
    }

    func testWhileTheContentIsHiddenTheContactsAreDisabledAndSayWhy() {
        let rules = RecipientLogic.rules(.myDevices, hasText: true, hasFiles: false, secret: true)
        XCTAssertFalse(rules.contactsEnabled)
        XCTAssertEqual(rules.hint, .hiddenContent)
        XCTAssertTrue(rules.canSend, "My devices still sends it")
    }

    func testContentTheSendingAppFlaggedBlocksTheContactsToo() {
        let rules = RecipientLogic.rules(.myDevices, hasText: false, hasFiles: true, secret: false, contactsBlocked: true)
        XCTAssertFalse(rules.contactsEnabled)
        XCTAssertEqual(rules.hint, .hiddenContent)
        XCTAssertEqual(RecipientLogic.rules(lea, hasText: false, hasFiles: true, secret: false, contactsBlocked: true).hint, .hiddenContent)
    }

    func testSomeFilesLeftOutMakeTheOfferIncomplete() {
        let rules = RecipientLogic.rules(lea, hasText: false, hasFiles: true, secret: false, filesIncomplete: true)
        XCTAssertFalse(rules.canSend)
        XCTAssertEqual(rules.hint, .filesIncomplete)
    }

    func testTheExpiryChipsOfAContactDropAfterReadingAndMeanASuggestion() {
        let rules = RecipientLogic.rules(lea, hasText: false, hasFiles: true, secret: false)
        XCTAssertEqual(rules.expiryOptions, [.never, .hour1, .day1, .day7, .day30])
        XCTAssertFalse(rules.expiryOptions.contains(.afterFirstRead))
        XCTAssertTrue(rules.expiryIsSuggestion)
        // For the person's own devices the options are the ones of always.
        XCTAssertEqual(
            RecipientLogic.rules(.myDevices, hasText: true, hasFiles: false, secret: true).expiryOptions,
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
