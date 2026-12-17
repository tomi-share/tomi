import XCTest
@testable import TomiKit

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/core/FakeContactsCoreTest.kt: the in-memory contacts of the tests, and the
// default of a core that has none (`UnavailableContacts`).
@MainActor
final class FakeContactsCoreTests: XCTestCase {
    private let peer = FakeContactsCore.peerA

    private func reasonOf(_ block: () async throws -> Void, file: StaticString = #filePath, line: UInt = #line) async -> ContactFailure? {
        do {
            try await block()
        } catch let failure as ContactFailure {
            return failure
        } catch {
            XCTFail("a ContactFailure was expected", file: file, line: line)
        }
        XCTFail("a ContactFailure was expected", file: file, line: line)
        return nil
    }

    func testACoreWithoutContactsIsUnavailableAndEveryCallSaysSo() async {
        let none = UnavailableContacts.shared
        XCTAssertFalse(none.state.available)
        let reasons = [
            await reasonOf { _ = try await none.contact(peer: self.peer) },
            await reasonOf { _ = try await none.sendOffer(peer: self.peer, files: [], keep: nil, message: .empty, secret: false) },
            await reasonOf { _ = try await none.startInvite(mode: .inPerson) },
            await reasonOf { _ = try await none.accept(offerId: "o", keep: false) },
            await reasonOf { _ = try await none.presentedName() },
        ]
        XCTAssertEqual(reasons, Array(repeating: .unavailable, count: 5))
    }

    func testAnExchangeAddsAContactAndNeedsAPresentedName() async throws {
        let fake = FakeContactsCore()
        let refused = await reasonOf { _ = try await fake.startInvite(mode: .inPerson) }
        XCTAssertEqual(refused, .presentedNameRequired)
        let none = try await fake.presentedName()
        XCTAssertNil(none)
        try await fake.setPresentedName("Alex")
        let session = try await fake.startInvite(mode: .inPerson)
        XCTAssertEqual(session.code()?.reveal(), "4821-crayon-renard")
        let prompt = try await session.awaitPeer()
        XCTAssertEqual(prompt, FakeContactsCore.defaultPrompt)
        try await session.confirm(petname: "Léa", fullCodeCompared: false)
        let contact = try await session.awaitDone()
        XCTAssertEqual(contact.petname, "Léa")
        XCTAssertEqual(fake.state.contacts.map(\.petname), ["Léa"])
    }

    func testARemoteReverificationNeedsTheFullCodeLikeTheCore() async throws {
        let fake = FakeContactsCore()
        try await fake.setPresentedName("Alex")
        var prompt = FakeContactsCore.defaultPrompt
        prompt.fullCodeRequired = true
        fake.nextPrompt = prompt
        let session = try await fake.join(codeOrLink: SensitiveText("4821-crayon-renard"), mode: .remote)
        _ = try await session.awaitPeer()
        let refused = await reasonOf { try await session.confirm(petname: nil, fullCodeCompared: false) }
        XCTAssertEqual(refused, .fullCodeRequired)
        try await session.confirm(petname: nil, fullCodeCompared: true)
        XCTAssertEqual(session.phase(), .awaitConfirmation)
    }

    func testAnUnreadableCodeIsInvalidAndConsumesNothing() async throws {
        let fake = FakeContactsCore()
        try await fake.setPresentedName("Alex")
        let refused = await reasonOf { _ = try await fake.join(codeOrLink: SensitiveText("  "), mode: .inPerson) }
        XCTAssertEqual(refused, .invalidCode)
        XCTAssertTrue(fake.exchanges.isEmpty)
    }

    func testCancellingAnExchangeIsIdempotent() async throws {
        let fake = FakeContactsCore()
        try await fake.setPresentedName("Alex")
        let session = try await fake.startInvite(mode: .remote)
        XCTAssertNil(session.qr(), "no QR code in a remote exchange")
        await session.cancel()
        await session.cancel()
        XCTAssertEqual(session.phase(), .cancelled)
        XCTAssertNil(session.code())
    }

    func testSendingTracksAnOfferThatCanBeWithdrawnOnce() async throws {
        let fake = FakeContactsCore()
        fake.state.contacts = [FakeContactsCore.fakeContact()]
        let file = OfferFile(path: "/p/a", name: "a.pdf")
        let id = try await fake.sendOffer(peer: peer, files: [file], keep: .seconds(3600), message: .empty, secret: false)
        XCTAssertEqual(fake.state.outgoingOffers.map(\.offerId), [id])
        XCTAssertEqual(fake.state.outgoingOffers.first?.state, .pending)
        XCTAssertEqual(fake.sentFiles, [[file]])
        XCTAssertEqual(fake.sentKeeps, [.seconds(3600)])
        XCTAssertEqual(fake.sentPeers, [peer])
        try await fake.withdraw(offerId: id)
        XCTAssertEqual(fake.state.outgoingOffers.first?.state, .withdrawn)
        let again = await reasonOf { try await fake.withdraw(offerId: id) }
        XCTAssertEqual(again, .closed)
    }

    func testABlockThatFailsLeavesTheContactListedAsBlockedAndABlockThatWorksRemovesIt() async throws {
        let fake = FakeContactsCore()
        fake.state.contacts = [FakeContactsCore.fakeContact()]
        fake.nextFailure = .network
        let refused = await reasonOf { try await fake.block(peer: self.peer) }
        XCTAssertEqual(refused, .network)
        // Like the core: the flag holds even though the relay was not reached.
        XCTAssertEqual(fake.state.contacts.first?.blocked, true)
        try await fake.block(peer: peer)
        XCTAssertTrue(fake.state.contacts.isEmpty)
    }

    func testAFinishedSentOfferIsClearedAnUnfinishedOneIsNot() async throws {
        let fake = FakeContactsCore()
        fake.state.contacts = [FakeContactsCore.fakeContact()]
        let file = OfferFile(path: "/p/a", name: "a.pdf")
        let id = try await fake.sendOffer(peer: peer, files: [file], keep: nil, message: .empty, secret: false)
        let other = try await fake.sendOffer(peer: peer, files: [OfferFile(path: "/p/b", name: "b.pdf")], keep: nil, message: .empty, secret: false)
        let unfinished = await reasonOf { try await fake.dismissOffer(offerId: id) }
        XCTAssertEqual(unfinished, .notFinished)
        XCTAssertEqual(fake.state.outgoingOffers.count, 2)
        try await fake.withdraw(offerId: id)
        try await fake.dismissOffer(offerId: id)
        XCTAssertEqual(fake.state.outgoingOffers.map(\.offerId), [other])
        let gone = await reasonOf { try await fake.dismissOffer(offerId: id) }
        XCTAssertEqual(gone, .offerNotFound)
        let unknown = await reasonOf { try await fake.dismissOffer(offerId: "nope") }
        XCTAssertEqual(unknown, .offerNotFound)
    }

    func testAContactThatCannotReceiveIsRefusedLikeTheCore() async throws {
        let fake = FakeContactsCore()
        let old = ContactDevice(key: Data(count: 32), fingerprint: "1111 2222 3333 4444", capable: false, confirmed: true)
        fake.state.contacts = [
            FakeContactsCore.fakeContact(devices: [old]),
            FakeContactsCore.fakeContact(peer: "other", state: .suspended),
        ]
        let notCapable = await reasonOf { _ = try await fake.sendItem(peer: self.peer, itemId: "item", hidden: false) }
        XCTAssertEqual(notCapable, .noConfirmedRecipient)
        let suspended = await reasonOf { _ = try await fake.sendItem(peer: "other", itemId: "item", hidden: false) }
        XCTAssertEqual(suspended, .suspended)
        let unknown = await reasonOf { _ = try await fake.sendItem(peer: "nobody", itemId: "item", hidden: false) }
        XCTAssertEqual(unknown, .contactNotFound)
        // Once the contact has a device that can receive, it is possible.
        fake.state.contacts = [FakeContactsCore.fakeContact()]
        let id = try await fake.sendItem(peer: peer, itemId: "item", hidden: false)
        XCTAssertEqual(id, "offer-1")
        // Hidden content needs a Tomi that reads it.
        var older = FakeContactsCore.fakeContact()
        older.canSendHidden = false
        fake.state.contacts = [older]
        let noHidden = await reasonOf { _ = try await fake.sendItem(peer: self.peer, itemId: "item", hidden: true) }
        XCTAssertEqual(noHidden, .hiddenNotSupported)
    }

    func testARequestIsAcceptedOnceAndForgottenOnDismiss() async throws {
        let fake = FakeContactsCore()
        let epoch = Date(timeIntervalSince1970: 0)
        fake.state.requests = [
            ContactRequest(
                offerId: "o1", from: nil, status: .pending, receivedAt: epoch, expiresAt: epoch, handledElsewhere: false,
                reason: nil, itemId: nil, preview: nil
            ),
        ]
        let item = try await fake.accept(offerId: "o1", keep: true)
        XCTAssertEqual(item, "item-of-o1")
        XCTAssertEqual(fake.state.requests.first?.status, .accepted)
        let closed = await reasonOf { try await fake.refuse(offerId: "o1") }
        XCTAssertEqual(closed, .closed)
        let unknown = await reasonOf { _ = try await fake.accept(offerId: "nope", keep: false) }
        XCTAssertEqual(unknown, .offerNotFound)
        try await fake.dismiss(offerId: "o1")
        XCTAssertTrue(fake.state.requests.isEmpty)
    }

    func testTheNextFailureHitsTheNextCallOnly() async throws {
        let fake = FakeContactsCore()
        fake.nextFailure = .network
        let refused = await reasonOf { _ = try await fake.syncInbox() }
        XCTAssertEqual(refused, .network)
        _ = try await fake.syncInbox()
        XCTAssertEqual(fake.calls, ["syncInbox", "syncInbox"])
    }

    func testTheSyncReportHasACountAndNothingElse() {
        XCTAssertEqual(SyncReport.none, SyncReport(newRequests: 0))
        XCTAssertEqual(SyncReport(newRequests: 3).newRequests, 3)
        // A count, nothing else: there is nothing in the report to leak into a notification.
        XCTAssertEqual(Mirror(reflecting: SyncReport.none).children.map { $0.label ?? "" }, ["newRequests"])
    }
}
