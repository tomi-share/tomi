import XCTest
@testable import TomiKit

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/ui/contacts/ContactListLogicTest.kt: the rules of the contact list: search,
// filters and counts, letters, index, recents. Pure logic.
@MainActor
final class ContactListLogicTests: XCTestCase {
    private var counter = 0

    private func contact(
        _ name: String, favourite: Bool = false, state: ContactLinkState = .active, needsVerification: Bool = false,
        level: VerificationLevel? = .inPerson, lastUsed: Date? = nil, presented: String? = nil, devices: [ContactDevice]? = nil
    ) -> Contact {
        counter += 1
        let digits = String(counter)
        let id = "00000000-0000-4000-8000-" + String(repeating: "0", count: 12 - digits.count) + digits
        var base = devices.map { FakeContactsCore.fakeContact(peer: id, petname: name, state: state, devices: $0) }
            ?? FakeContactsCore.fakeContact(peer: id, petname: name, state: state)
        base.favourite = favourite
        base.needsVerification = needsVerification
        base.level = level
        base.lastUsed = lastUsed
        base.presentedName = presented ?? name
        return base
    }

    private func names(_ contacts: [Contact]) -> [String] { contacts.map(\.petname) }

    private func request(_ status: RequestStatus) -> ContactRequest {
        counter += 1
        return ContactRequest(
            offerId: "offer-\(counter)", from: nil, status: status, receivedAt: Date(timeIntervalSince1970: 0),
            expiresAt: Date(timeIntervalSince1970: 0), handledElsewhere: false, reason: nil, itemId: nil, preview: nil
        )
    }

    // MARK: search

    func testFoldDropsAccentsAndCaseAndKeepsTheLetters() {
        XCTAssertEqual(ContactListLogic.fold("Élodie"), "elodie")
        XCTAssertEqual(ContactListLogic.fold("ÇAĞLAR"), "caglar")
        XCTAssertEqual(ContactListLogic.fold("Łukasz"), "lukasz")
        XCTAssertEqual(ContactListLogic.fold("Straße"), "strasse")
        XCTAssertEqual(ContactListLogic.fold("Adrien Roux"), "adrien roux")
        // A letter without a Latin base stays itself.
        XCTAssertEqual(ContactListLogic.fold("Иван"), "иван")
    }

    func testSearchIgnoresAccentsAndCaseInBothDirections() {
        let elodie = contact("Élodie")
        let adrien = contact("Adrien")
        for query in ["elo", "ÉLO", "élodie", "ELODIE", "  elodie  "] {
            XCTAssertTrue(ContactListLogic.matches(elodie, query: query), query)
            XCTAssertFalse(ContactListLogic.matches(adrien, query: query), query)
        }
        // The stored name has no accent, the person types one.
        XCTAssertTrue(ContactListLogic.matches(contact("Lea"), query: "Léa"))
    }

    func testEveryWordTypedMustBeFoundInAnyOrder() {
        let adrien = contact("Adrien Roux")
        XCTAssertTrue(ContactListLogic.matches(adrien, query: "roux adrien"))
        XCTAssertTrue(ContactListLogic.matches(adrien, query: "dri ou"))
        XCTAssertFalse(ContactListLogic.matches(adrien, query: "adrien martin"))
    }

    func testTheNameTheContactPresentsIsSearchedTooAndABlankSearchMatchesEveryone() {
        let marc = contact("Marc du bureau", presented: "Marcel Dupont")
        XCTAssertTrue(ContactListLogic.matches(marc, query: "dupont"))
        XCTAssertTrue(ContactListLogic.matches(marc, query: ""))
        XCTAssertTrue(ContactListLogic.matches(marc, query: "   "))
        XCTAssertFalse(ContactListLogic.matches(marc, query: "zoé"))
    }

    // MARK: filters and counts

    func testTheFiltersAndTheirCounts() {
        let all = [
            contact("Ana", favourite: true),
            contact("Bea"),
            contact("Cleo", favourite: true, state: .suspended),
            contact("Dan", needsVerification: true),
            contact("Eve"),
        ]
        let counts = ContactListLogic.counts(all)
        XCTAssertEqual(counts, ContactCounts(all: 5, favourites: 2, toVerify: 2))
        XCTAssertEqual(counts.of(.all), 5)
        XCTAssertEqual(counts.of(.favourites), 2)
        XCTAssertEqual(counts.of(.toVerify), 2)

        XCTAssertEqual(names(ContactListLogic.filter(all, .favourites, query: "")), ["Ana", "Cleo"])
        XCTAssertEqual(names(ContactListLogic.filter(all, .toVerify, query: "")), ["Cleo", "Dan"])
        XCTAssertEqual(ContactListLogic.filter(all, .all, query: "").count, 5)
    }

    func testAFilterAndASearchNarrowTogetherAndTheCountsDoNotFollowTheSearch() {
        let all = [contact("Ana", favourite: true), contact("Anouk"), contact("Bea", favourite: true)]
        let model = ContactListLogic.build(all, filter: .favourites, query: "an")
        XCTAssertEqual(model.sections.flatMap { names($0.contacts) }, ["Ana"])
        XCTAssertEqual(model.matching, 1)
        XCTAssertEqual(model.counts, ContactCounts(all: 3, favourites: 2, toVerify: 0))
    }

    func testASuspendedLinkAndALinkThatNeedsVerificationBothReadToVerifyAgain() {
        XCTAssertTrue(ContactListLogic.needsReverification(contact("A", state: .suspended)))
        XCTAssertTrue(ContactListLogic.needsReverification(contact("A", needsVerification: true)))
        XCTAssertFalse(ContactListLogic.needsReverification(contact("A")))
    }

    // MARK: the status line

    func testTheStatusLineSaysTheMostUrgentThingFirst() {
        let newDevice = [
            ContactDevice(key: Data(repeating: 1, count: 32), fingerprint: "AAAA BBBB CCCC DDDD", capable: true, confirmed: true),
            ContactDevice(key: Data(repeating: 2, count: 32), fingerprint: "1111 2222 3333 4444", capable: true, confirmed: false),
        ]
        let oldDevice = [ContactDevice(key: Data(repeating: 3, count: 32), fingerprint: "9999 8888 7777 6666", capable: false, confirmed: false)]
        XCTAssertEqual(
            ContactListLogic.statusOf(contact("A", state: .suspended, needsVerification: true, devices: newDevice)), .suspended
        )
        XCTAssertEqual(ContactListLogic.statusOf(contact("A", needsVerification: true, devices: newDevice)), .needsVerification)
        XCTAssertEqual(ContactListLogic.statusOf(contact("A", devices: newDevice)), .newDevice)
        // A device that cannot receive files yet is nothing to confirm.
        XCTAssertEqual(ContactListLogic.statusOf(contact("A", devices: oldDevice)), .inPerson)
        XCTAssertEqual(ContactListLogic.statusOf(contact("A", level: .remote)), .remote)
        XCTAssertEqual(ContactListLogic.statusOf(contact("A", level: nil)), ContactStatus.none)
    }

    // MARK: letters and the index

    func testSectionsAreTheLettersOfTheNamesWithoutTheirAccentsAndTheOthersComeLast() {
        let all = [
            contact("Élodie"), contact("Adrien"), contact("Amélie"), contact("42 rue"), contact("Zoé"), contact("😀 Smiley"),
            contact("émile"),
        ]
        let sections = ContactListLogic.sections(ContactListLogic.filter(all, .all, query: ""))
        XCTAssertEqual(sections.map(\.letter), ["A", "E", "Z", "#"])
        XCTAssertEqual(names(sections[0].contacts), ["Adrien", "Amélie"])
        // Élodie and émile share the E, in the order of their names without accents.
        XCTAssertEqual(names(sections[1].contacts), ["Élodie", "émile"])
        XCTAssertEqual(names(sections[sections.count - 1].contacts), ["42 rue", "😀 Smiley"])
        XCTAssertEqual(ContactListLogic.letterOf("Straße"), "S")
        XCTAssertEqual(ContactListLogic.letterOf("   "), "#")
    }

    func testTheIndexListsTheLettersInTheListAndSaysWhereEachHeaderStands() {
        let all = ["Ana", "Bea", "Cleo", "Dan", "Eve", "Fay"].map { contact($0) }
        let model = ContactListLogic.build(all, filter: .all, query: "")
        XCTAssertEqual(model.letters, ["A", "B", "C", "D", "E", "F"])
        XCTAssertTrue(model.showsIndex)
        // One header and one row per letter.
        XCTAssertEqual(model.indexOfLetter("A"), 0)
        XCTAssertEqual(model.indexOfLetter("C"), 4)
        XCTAssertNil(model.indexOfLetter("Z"))

        let short = ContactListLogic.build(Array(all.prefix(ContactListLogic.indexMinSections - 1)), filter: .all, query: "")
        XCTAssertFalse(short.showsIndex)
    }

    func testAnEmptyResultHasNoSectionAndNoEntry() {
        let model = ContactListLogic.build([contact("Ana")], filter: .all, query: "zzz")
        XCTAssertTrue(model.entries.isEmpty)
        XCTAssertEqual(model.matching, 0)
        XCTAssertEqual(model.counts.all, 1)
    }

    // MARK: recents

    private func addressBook(_ size: Int, used: [Int: TimeInterval] = [:]) -> [Contact] {
        (0 ..< size).map { i in
            let letter = String(UnicodeScalar(UInt8(65 + i)))
            return contact("Person \(letter)", lastUsed: used[i].map { Date(timeIntervalSince1970: $0) })
        }
    }

    func testRecentsAreTheContactsLastSentToNewestFirstAtMostThree() {
        let book = addressBook(10, used: [0: 100, 3: 400, 5: 300, 7: 200, 9: 50])
        XCTAssertEqual(names(ContactListLogic.recents(book)), ["Person D", "Person F", "Person H"])
    }

    func testTheRecentSectionIsOnlyOnALongFullListWithoutASearch() {
        let used: [Int: TimeInterval] = [1: 10, 2: 20]
        let long = addressBook(ContactListLogic.recentsMinContacts, used: used)
        let withRecents = ContactListLogic.build(long, filter: .all, query: "")
        XCTAssertEqual(names(withRecents.recents), ["Person C", "Person B"])
        XCTAssertEqual(withRecents.entries.first, ContactListEntry.recentHeader)
        // The section is not counted twice, and no key repeats: a contact can be in the recents and in its letter.
        XCTAssertEqual(withRecents.matching, long.count)
        let keys = withRecents.entries.map(\.key)
        XCTAssertEqual(keys.count, Set(keys).count)

        XCTAssertTrue(ContactListLogic.build(long, filter: .all, query: "person").recents.isEmpty)
        XCTAssertTrue(ContactListLogic.build(long, filter: .favourites, query: "").recents.isEmpty)
        let short = addressBook(ContactListLogic.recentsMinContacts - 1, used: used)
        XCTAssertTrue(ContactListLogic.build(short, filter: .all, query: "").recents.isEmpty)
    }

    func testAHeaderIndexCountsTheRecentRowsThatComeBeforeIt() {
        let long = addressBook(ContactListLogic.recentsMinContacts, used: [0: 10])
        let model = ContactListLogic.build(long, filter: .all, query: "")
        // The header of the recents and its one row come first.
        XCTAssertEqual(model.indexOfLetter("P"), 2)
    }

    func testContactsSentToAtTheSameTimeKeepTheOrderOfTheList() {
        let same = Date(timeIntervalSince1970: 500)
        let book = [contact("A", lastUsed: same), contact("B", lastUsed: same), contact("C", lastUsed: same), contact("D", lastUsed: same)]
        XCTAssertEqual(names(ContactListLogic.recents(book)), ["A", "B", "C"])
    }

    // MARK: the rest

    func testOnlyTheRequestsThatWaitForAnAnswerArePending() {
        let requests = [
            request(.pending), request(.pending), request(.accepting), request(.accepted), request(.refused), request(.rejected),
            request(.expired),
        ]
        XCTAssertEqual(ContactListLogic.pendingRequests(requests), 2)
        XCTAssertEqual(ContactListLogic.pendingRequests([]), 0)
    }

    func testTheAvatarShowsTheFirstCharacterAsItIsWritten() {
        XCTAssertEqual(ContactListLogic.initialOf("  élodie"), "É")
        XCTAssertEqual(ContactListLogic.initialOf("😀 Smiley"), "😀")
        XCTAssertEqual(ContactListLogic.initialOf("   "), "?")
    }
}
