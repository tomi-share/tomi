import XCTest
@testable import TomiKit

// Port of ContactsViewModelTest.kt and ContactSheetViewModelTest.kt (apps/android/app/src/test/java/eu/shaffe/tomi/ui/contacts/): the state
// of the contact list and the actions of a contact's page, over `FakeContactsCore`.

/// A core that forwards every call to `inner`, except `remove`, which a test can slow down or make throw anything.
@MainActor
private final class WrappedContacts: ContactsCore {
    let inner: FakeContactsCore
    var onRemove: (() async throws -> Void)?
    var state: ContactsState { inner.state }

    init(_ inner: FakeContactsCore) { self.inner = inner }

    func presentedName() async throws -> String? { try await inner.presentedName() }
    func setPresentedName(_ name: String) async throws { try await inner.setPresentedName(name) }
    func startInvite(mode: VerificationLevel) async throws -> any ContactExchangeSession { try await inner.startInvite(mode: mode) }
    func join(codeOrLink: SensitiveText, mode: VerificationLevel) async throws -> any ContactExchangeSession {
        try await inner.join(codeOrLink: codeOrLink, mode: mode)
    }
    func contact(peer: String) async throws -> Contact { try await inner.contact(peer: peer) }
    func recent(limit: Int) async throws -> [Contact] { try await inner.recent(limit: limit) }
    func rename(peer: String, petname: String) async throws -> Contact { try await inner.rename(peer: peer, petname: petname) }
    func setFavourite(peer: String, favourite: Bool) async throws -> Contact {
        try await inner.setFavourite(peer: peer, favourite: favourite)
    }
    func confirmDevice(peer: String, key: Data) async throws -> Contact { try await inner.confirmDevice(peer: peer, key: key) }
    func refreshAll() async throws { try await inner.refreshAll() }
    func refreshDevices(peer: String) async throws -> Contact { try await inner.refreshDevices(peer: peer) }
    func remove(peer: String) async throws {
        if let onRemove { try await onRemove() }
        try await inner.remove(peer: peer)
    }
    func block(peer: String) async throws { try await inner.block(peer: peer) }
    func unblock(peer: String) async throws { try await inner.unblock(peer: peer) }
    func sendOffer(peer: String, files: [OfferFile], keep: Duration?) async throws -> String {
        try await inner.sendOffer(peer: peer, files: files, keep: keep)
    }
    func sendItem(peer: String, itemId: String) async throws -> String { try await inner.sendItem(peer: peer, itemId: itemId) }
    func withdraw(offerId: String) async throws { try await inner.withdraw(offerId: offerId) }
    func dismissOffer(offerId: String) async throws { try await inner.dismissOffer(offerId: offerId) }
    func syncInbox() async throws -> InboxReport { try await inner.syncInbox() }
    func accept(offerId: String, keep: Bool) async throws -> String { try await inner.accept(offerId: offerId, keep: keep) }
    func refuse(offerId: String) async throws { try await inner.refuse(offerId: offerId) }
    func dismiss(offerId: String) async throws { try await inner.dismiss(offerId: offerId) }
}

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
    private let confirmedKey = Data(repeating: 7, count: 32)
    private let newKey = Data(repeating: 9, count: 32)

    private var confirmed: ContactDevice {
        ContactDevice(key: confirmedKey, fingerprint: "AAAA BBBB CCCC DDDD", capable: true, confirmed: true)
    }

    private var unconfirmed: ContactDevice {
        ContactDevice(key: newKey, fingerprint: "1111 2222 3333 4444", capable: true, confirmed: false)
    }

    private func core(_ devices: [ContactDevice]? = nil) -> FakeContactsCore {
        let fake = FakeContactsCore()
        fake.state.contacts = [
            FakeContactsCore.fakeContact(peer: peerA, petname: "Léa", devices: devices ?? [confirmed]),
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

    // MARK: devices

    func testConfirmingADeviceHandsTheCoreTheKeyOfThatDeviceAndNoOther() async {
        let other = ContactDevice(key: Data(repeating: 5, count: 32), fingerprint: "5555 6666 7777 8888", capable: true, confirmed: false)
        let fake = core([confirmed, unconfirmed, other])
        let viewModel = model(fake)

        await viewModel.confirmDevice(unconfirmed)

        XCTAssertTrue(fake.calls.contains("confirmDevice:\(peerA)"))
        let devices = viewModel.ui.contact?.devices ?? []
        XCTAssertEqual(devices.count, 3)
        XCTAssertTrue(devices.first { $0.key == newKey }?.confirmed == true)
        XCTAssertTrue(devices.first { $0.key == other.key }?.confirmed == false)
    }

    func testADeviceThatCouldNotBeConfirmedIsAMessage() async {
        let fake = core([confirmed, unconfirmed])
        let viewModel = model(fake)
        fake.nextFailure = .suspended

        await viewModel.confirmDevice(unconfirmed)

        XCTAssertEqual(viewModel.failure?.messageKey, message(.suspended))
        XCTAssertFalse(viewModel.ui.contact?.devices.allSatisfy(\.confirmed) ?? true)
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
