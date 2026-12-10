import XCTest
@testable import TomiKit

// Port of ContactsViewModelTest.kt and ContactSheetViewModelTest.kt (apps/android/app/src/test/java/eu/shaffe/tomi/ui/contacts/): the state
// of the contact list and the actions of a contact's page, over `FakeContactsCore`.

@MainActor
final class ContactsViewModelTests: XCTestCase {
    private let lea = "00000000-0000-4000-8000-000000000001"
    private let marc = "00000000-0000-4000-8000-000000000002"
    private let ana = "00000000-0000-4000-8000-000000000003"

    private func core() -> FakeContactsCore {
        let fake = FakeContactsCore()
        var leaContact = FakeContactsCore.fakeContact(peer: lea, petname: "Léa")
        leaContact.favourite = true
        fake.state.contacts = [
            leaContact,
            FakeContactsCore.fakeContact(peer: marc, petname: "Marc", state: .suspended),
            FakeContactsCore.fakeContact(peer: ana, petname: "Ana"),
        ]
        return fake
    }

    private func names(_ ui: ContactsUiState) -> [String] { ui.model.sections.flatMap { $0.contacts.map(\.petname) } }

    private func request(_ id: String, _ status: RequestStatus) -> ContactRequest {
        ContactRequest(
            offerId: id, from: nil, status: status, receivedAt: Date(timeIntervalSince1970: 0), expiresAt: Date(timeIntervalSince1970: 0),
            handledElsewhere: false, reason: nil, itemId: nil, preview: nil
        )
    }

    func testTheListIsWhatTheCoreListsByNameAndItIsLoadedOnceTheCoreAnswered() {
        let model = ContactsViewModel(core: core())
        let ui = model.ui
        XCTAssertTrue(ui.loaded)
        XCTAssertEqual(names(ui), ["Ana", "Léa", "Marc"])
        XCTAssertEqual(ui.filter, .all)
        XCTAssertEqual(ui.query, "")
        XCTAssertFalse(ui.noContacts)
    }

    func testAListThatTheCoreHasNotReadYetIsNotLoaded() {
        let fake = FakeContactsCore()
        fake.state.loaded = false
        let ui = ContactsViewModel(core: fake).ui
        XCTAssertFalse(ui.loaded)
        XCTAssertFalse(ui.noContacts)
    }

    func testOpeningTheListAsksTheCoreForNothing() {
        let fake = core()
        _ = ContactsViewModel(core: fake).ui
        XCTAssertTrue(fake.calls.isEmpty, "\(fake.calls)")
    }

    func testTheCountsAreOverEveryContactTheFilterAndTheSearchNarrowTheList() {
        let model = ContactsViewModel(core: core())

        model.filter = .favourites
        XCTAssertEqual(names(model.ui), ["Léa"])
        XCTAssertEqual(model.ui.model.counts, ContactCounts(all: 3, favourites: 1, toVerify: 1))

        model.filter = .toVerify
        XCTAssertEqual(names(model.ui), ["Marc"])

        model.filter = .all
        model.query = "LÉ"
        XCTAssertEqual(names(model.ui), ["Léa"])
        // The search does not change what the chips count.
        XCTAssertEqual(model.ui.model.counts.all, 3)
    }

    func testAnEmptyAddressBookIsNoContactsAtAllASearchWithNoAnswerIsNot() {
        XCTAssertTrue(ContactsViewModel(core: FakeContactsCore()).ui.noContacts)

        let model = ContactsViewModel(core: core())
        model.query = "zzz"
        XCTAssertFalse(model.ui.noContacts)
        XCTAssertTrue(model.ui.model.entries.isEmpty)
    }

    func testAContactThatGoesIsFollowed() {
        let fake = core()
        let model = ContactsViewModel(core: fake)
        XCTAssertEqual(model.ui.model.counts.all, 3)

        fake.state.contacts.removeAll { $0.peerSpaceId == marc }

        XCTAssertEqual(names(model.ui), ["Ana", "Léa"])
    }

    func testThePendingRequestsAreCountedFromTheCoreWhateverTheContacts() {
        let fake = FakeContactsCore()
        let model = ContactsViewModel(core: fake)
        XCTAssertEqual(model.ui.pendingRequests, 0)

        fake.state.requests = [request("a", .pending), request("b", .accepted)]

        XCTAssertEqual(model.ui.pendingRequests, 1)
        // No contact at all, and still a request to answer: the screen keeps the row.
        XCTAssertTrue(model.ui.noContacts)
    }
}

@MainActor
final class ContactSheetViewModelTests: XCTestCase {
    private let peerA = FakeContactsCore.peerA
    private let peerB = "99999999-2222-4333-8444-555555555555"
    private func core() -> FakeContactsCore {
        let fake = FakeContactsCore()
        fake.state.contacts = [
            FakeContactsCore.fakeContact(peer: peerA, petname: "Léa"),
            FakeContactsCore.fakeContact(peer: peerB, petname: "Marc"),
        ]
        return fake
    }

    private func offer(
        _ id: String, peer: String? = nil, state: OfferState = .pending, withdrawable: Bool? = nil, dismissable: Bool? = nil
    ) -> OutgoingOffer {
        OutgoingOffer(
            offerId: id, peerSpaceId: peer ?? peerA, state: state, createdAt: Date(timeIntervalSince1970: 0),
            changedAt: Date(timeIntervalSince1970: 0), expiresAt: Date(timeIntervalSince1970: 7 * 86_400), fileCount: 1, totalBytes: 10,
            names: ["devis.pdf"], withdrawable: withdrawable ?? (state == .pending),
            dismissable: dismissable ?? (state != .pending && state != .uploading)
        )
    }

    private func model(_ core: any ContactsCore, peer: String? = nil) -> ContactSheetViewModel {
        ContactSheetViewModel(core: core, peer: peer ?? peerA)
    }

    private func message(_ failure: ContactFailure) -> String { ContactMessages.key(of: failure) }

    // MARK: what the page shows

    func testThePageShowsThisContactAndTheOffersSentToItOnly() {
        let fake = core()
        fake.state.outgoingOffers = [offer("a"), offer("b", peer: peerB), offer("c", state: .accepted)]
        let ui = model(fake).ui

        XCTAssertTrue(ui.loaded)
        XCTAssertEqual(ui.contact?.peerSpaceId, peerA)
        XCTAssertEqual(ui.offers.map(\.offerId), ["a", "c"])
        XCTAssertFalse(ui.gone)
    }

    func testRefreshReadsTheDevicesOfTheContactAgain() async {
        let fake = core()
        await model(fake).refresh()
        XCTAssertTrue(fake.calls.contains("refresh:\(peerA)"))
    }

    func testAFailedRefreshIsSilent() async {
        let fake = core()
        fake.nextFailure = .network
        let viewModel = model(fake)
        await viewModel.refresh()
        XCTAssertNotNil(viewModel.ui.contact)
        XCTAssertNil(viewModel.failure)
    }

    func testAContactThatWasNeverThereIsNotGone() {
        let ui = model(core(), peer: "unknown").ui
        XCTAssertNil(ui.contact)
        XCTAssertFalse(ui.gone)
    }

    func testAContactThatWasThereAndIsNotAnyMoreIsGoneEvenWhenItIsRemovedElsewhere() {
        let fake = core()
        let viewModel = model(fake)
        XCTAssertFalse(viewModel.ui.gone)

        fake.state.contacts.removeAll { $0.peerSpaceId == peerA }

        XCTAssertTrue(viewModel.ui.gone)
    }

    // MARK: "Send"

    func testSendIsOfferedForAContactTheSendScreenLetsChooseAndFollowsTheRelay() {
        let fake = core()
        let viewModel = model(fake)
        XCTAssertTrue(viewModel.ui.canSend)

        fake.setAvailable(false)
        XCTAssertFalse(viewModel.ui.canSend, "contacts no longer offered")
        fake.setAvailable(true)
        XCTAssertTrue(viewModel.ui.canSend)
    }

    func testSendIsNotOfferedForASuspendedLinkAContactWithNoConfirmedDeviceOrAHalfDoneBlock() {
        var notReady = FakeContactsCore.fakeContact(peer: peerA, petname: "Léa")
        notReady.canSend = false
        var blocked = FakeContactsCore.fakeContact(peer: peerA, petname: "Léa")
        blocked.blocked = true
        for contact in [FakeContactsCore.fakeContact(peer: peerA, petname: "Léa", state: .suspended), notReady, blocked] {
            let fake = FakeContactsCore()
            fake.state.contacts = [contact]
            let ui = model(fake).ui
            XCTAssertNotNil(ui.contact)
            XCTAssertFalse(ui.canSend)
        }
    }

    func testSendIsNotOfferedForAContactThatIsNotThere() {
        XCTAssertFalse(model(core(), peer: "unknown").ui.canSend)
    }

    // MARK: favourite and name

    func testFavouriteIsSetAndCleared() async {
        let fake = core()
        let viewModel = model(fake)

        await viewModel.setFavourite(true)
        XCTAssertEqual(viewModel.ui.contact?.favourite, true)
        XCTAssertTrue(fake.calls.contains("setFavourite:\(peerA):true"))

        await viewModel.setFavourite(false)
        XCTAssertEqual(viewModel.ui.contact?.favourite, false)
    }

    func testARenameIsTrimmedAndABlankOneIsNotSent() async {
        let fake = core()
        let viewModel = model(fake)

        await viewModel.rename("   ")
        XCTAssertFalse(fake.calls.contains { $0.hasPrefix("rename:") })

        await viewModel.rename("  Léa B.  ")
        XCTAssertTrue(fake.calls.contains("rename:\(peerA)"))
        XCTAssertEqual(viewModel.ui.contact?.petname, "Léa B.")
    }

    // MARK: removing and blocking

    func testRemovingCallsTheCoreAndTheContactIsGone() async {
        let fake = core()
        let viewModel = model(fake)

        await viewModel.remove()

        XCTAssertTrue(fake.calls.contains("remove:\(peerA)"))
        XCTAssertTrue(viewModel.ui.gone)
        XCTAssertFalse(fake.calls.contains { $0.hasPrefix("block:") })
    }

    func testBlockingCallsTheCoreAndTheContactIsGone() async {
        let fake = core()
        let viewModel = model(fake)

        await viewModel.block()

        XCTAssertTrue(fake.calls.contains("block:\(peerA)"))
        XCTAssertTrue(viewModel.ui.gone)
    }

    func testARemovalThatFailsIsReportedWithTheMessageOfItsReasonAndTheContactStays() async {
        let fake = core()
        let viewModel = model(fake)
        fake.nextFailure = .network

        await viewModel.remove()

        XCTAssertEqual(viewModel.failure?.messageKey, message(.network))
        XCTAssertNotNil(viewModel.ui.contact)
        XCTAssertFalse(viewModel.ui.busy)
    }

    func testABlockThatFailsOfflineLeavesTheContactListedAsBlockedAndBlockingAgainFinishesIt() async {
        let fake = core()
        let viewModel = model(fake)
        fake.nextFailure = .network

        await viewModel.block()

        XCTAssertEqual(viewModel.failure?.messageKey, message(.network))
        XCTAssertEqual(viewModel.ui.contact?.blocked, true)
        XCTAssertFalse(viewModel.ui.gone)
        XCTAssertFalse(viewModel.ui.busy)

        // The retry is the same action; there is no unblock on the page to undo it by mistake.
        await viewModel.block()
        XCTAssertTrue(viewModel.ui.gone)
        XCTAssertEqual(fake.calls.filter { $0 == "block:\(peerA)" }.count, 2)
        XCTAssertFalse(fake.calls.contains { $0.hasPrefix("unblock:") })
    }

    func testTwoFailuresInARowAreTwoDifferentValues() async {
        let fake = core()
        let viewModel = model(fake)
        fake.nextFailure = .network
        await viewModel.remove()
        let first = viewModel.failure
        fake.nextFailure = .network
        await viewModel.remove()

        XCTAssertEqual(viewModel.failure?.messageKey, first?.messageKey)
        XCTAssertNotEqual(viewModel.failure, first)
    }

    func testAnErrorThatIsNotAContactsFailureIsAnUnexpectedOneNeverACrash() async {
        struct Boom: Error {}
        let wrapped = WrappedContacts(core())
        wrapped.onRemove = { throw Boom() }
        let viewModel = model(wrapped)

        await viewModel.remove()

        XCTAssertEqual(viewModel.failure?.messageKey, message(.unexpected))
        XCTAssertFalse(viewModel.ui.busy)
    }

    func testASecondActionWhileOneTalksToTheRelayDoesNothing() async {
        let wrapped = WrappedContacts(core())
        var release: CheckedContinuation<Void, Never>?
        wrapped.onRemove = { await withCheckedContinuation { release = $0 } }
        let viewModel = model(wrapped)

        let removing = Task { await viewModel.remove() }
        while release == nil { await Task.yield() }
        XCTAssertTrue(viewModel.ui.busy)
        await viewModel.block()
        release?.resume()
        await removing.value

        XCTAssertTrue(wrapped.inner.calls.contains("remove:\(peerA)"))
        XCTAssertFalse(wrapped.inner.calls.contains { $0.hasPrefix("block:") })
        XCTAssertFalse(viewModel.ui.busy)
    }

    // MARK: the sent offers

    func testWithdrawingAnOfferTakesItBack() async {
        let fake = core()
        fake.state.outgoingOffers = [offer("a")]
        let viewModel = model(fake)

        await viewModel.withdraw("a")

        XCTAssertTrue(fake.calls.contains("withdraw:a"))
        let sent = viewModel.ui.offers.first
        XCTAssertEqual(sent?.state, .withdrawn)
        XCTAssertEqual(sent?.withdrawable, false)
    }

    func testAnOfferTheRecipientIsAcceptingCannotBeWithdrawnAndThePersonIsTold() async {
        let fake = core()
        fake.state.outgoingOffers = [offer("a")]
        let viewModel = model(fake)
        fake.nextFailure = .claimed

        await viewModel.withdraw("a")

        XCTAssertEqual(viewModel.failure?.messageKey, message(.claimed))
        XCTAssertEqual(viewModel.ui.offers.first?.state, .pending)
    }

    func testClearingAFinishedOfferTakesItOffTheList() async {
        let fake = core()
        fake.state.outgoingOffers = [offer("done", state: .accepted), offer("open")]
        let viewModel = model(fake)

        await viewModel.dismissOffer("done")

        XCTAssertTrue(fake.calls.contains("dismissOffer:done"))
        XCTAssertEqual(viewModel.ui.offers.map(\.offerId), ["open"])
    }

    func testClearingAnOfferThatIsNotFinishedIsAMessageAndTheOfferStays() async {
        let fake = core()
        fake.state.outgoingOffers = [offer("open")]
        let viewModel = model(fake)

        await viewModel.dismissOffer("open")

        XCTAssertEqual(viewModel.failure?.messageKey, message(.notFinished))
        XCTAssertEqual(viewModel.ui.offers.map(\.offerId), ["open"])
    }

    func testAWithdrawalThatIsNotSettledCannotBeClearedYetAndThePersonIsTold() async {
        let fake = core()
        fake.state.outgoingOffers = [offer("w", state: .withdrawn, withdrawable: false, dismissable: false)]
        let viewModel = model(fake)

        await viewModel.dismissOffer("w")

        XCTAssertEqual(viewModel.failure?.messageKey, message(.notFinished))
        XCTAssertEqual(viewModel.ui.offers.map(\.offerId), ["w"])
    }

    func testASuspendedContactIsShownAsSuch() {
        let fake = core()
        fake.state.contacts = [FakeContactsCore.fakeContact(peer: peerA, petname: "Léa", state: .suspended)]
        XCTAssertEqual(model(fake).ui.contact?.state, .suspended)
    }
}

// A name and a search are content: what the screens hold prints without them (as the model does, `ContactsRedactionTests`).
@MainActor
final class ContactViewStateRedactionTests: XCTestCase {
    func testWhatTheScreensHoldPrintsWithoutANameOrASearch() {
        let fake = FakeContactsCore()
        fake.state.contacts = [FakeContactsCore.fakeContact(petname: "Zacharie Secret")]
        let list = ContactsViewModel(core: fake)
        list.query = "zacharie"
        let sheet = ContactSheetViewModel(core: fake, peer: FakeContactsCore.peerA)
        let ui = list.ui

        let values: [Any] = [
            ui, ui.model, ui.model.sections, ui.model.entries, list, sheet, sheet.ui,
        ]
        for value in values {
            var dumped = ""
            dump(value, to: &dumped)
            for printed in [String(describing: value), String(reflecting: value), dumped] {
                XCTAssertFalse(printed.lowercased().contains("zacharie"), "\(printed) leaks a name or a search")
                XCTAssertFalse(printed.contains("Secret"), "\(printed) leaks a name")
            }
        }
    }
}
