import XCTest
@testable import TomiKit

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/ui/contacts/RequestsViewModelTest.kt: what the Requests screen asks of the core,
// and what a failure leaves behind.
@MainActor
final class RequestsViewModelTests: XCTestCase {
    private let lea = "00000000-0000-4000-8000-00000000000a"
    private let marc = "00000000-0000-4000-8000-00000000000b"
    private let t0 = Date(timeIntervalSince1970: 1_764_583_200)

    private func request(
        _ id: String, peer: String? = nil, noSender: Bool = false, status: RequestStatus = .pending, at: Date? = nil, keep: Duration? = nil,
        files: [String] = ["devis.pdf"], newDevice: Bool = false, handledElsewhere: Bool = false, reason: String? = nil
    ) -> ContactRequest {
        let received = at ?? t0
        let sender = peer ?? lea
        let open = status == .pending || status == .accepting
        return ContactRequest(
            offerId: id,
            from: noSender ? nil : RequestSender(peerSpaceId: sender, petname: sender == lea ? "Léa" : "Marc", level: .inPerson, fromNewDevice: newDevice),
            status: status, receivedAt: received, expiresAt: received.addingTimeInterval(7 * 86_400), handledElsewhere: handledElsewhere,
            reason: reason, itemId: nil,
            preview: open ? RequestPreview(files: files.map { RequestFile(name: $0, size: 100) }, totalBytes: Int64(100 * files.count), keepSuggestion: keep) : nil
        )
    }

    private func core(_ requests: ContactRequest...) -> FakeContactsCore {
        let fake = FakeContactsCore()
        fake.state.requests = requests
        fake.state.contacts = [FakeContactsCore.fakeContact(peer: lea, petname: "Léa"), FakeContactsCore.fakeContact(peer: marc, petname: "Marc")]
        return fake
    }

    private func openIds(_ model: RequestsViewModel) -> [String] { model.ui.open.map(\.request.offerId) }
    private let week: Duration = .seconds(7 * 86_400)

    // MARK: The state

    func testTheStateIsLoadedOnceTheCoreAnswersAndShowsTheNewestFirst() {
        let model = RequestsViewModel(core: core(request("old", at: t0), request("new", at: t0.addingTimeInterval(60))))
        let ui = model.ui
        XCTAssertTrue(ui.loaded)
        XCTAssertEqual(ui.open.map(\.request.offerId), ["new", "old"])
        XCTAssertEqual(ui.open.map(\.expanded), [true, false])
        XCTAssertEqual(ui.pendingCount, 2)
    }

    func testAnAnsweredRequestIsInItsOwnSectionAndNotCounted() {
        let model = RequestsViewModel(core: core(request("p"), request("done", status: .accepted), request("no", status: .refused)))
        let ui = model.ui
        XCTAssertEqual(ui.open.map(\.request.offerId), ["p"])
        XCTAssertEqual(Set(ui.answered.map(\.offerId)), ["done", "no"])
        XCTAssertEqual(ui.pendingCount, 1)
    }

    func testOpeningAnotherCardExpandsItAndCollapsesTheFirst() {
        let model = RequestsViewModel(core: core(request("old", at: t0), request("new", at: t0.addingTimeInterval(60))))
        model.expand("old")
        XCTAssertEqual(model.ui.open.map(\.expanded), [false, true])
    }

    func testACardOfASuspendedContactCannotBeAccepted() async {
        let fake = core(request("r"))
        fake.state.contacts = [FakeContactsCore.fakeContact(peer: lea, petname: "Léa", state: .suspended)]
        let model = RequestsViewModel(core: fake)

        let card = model.ui.open[0]
        XCTAssertTrue(card.contactSuspended)
        XCTAssertFalse(card.canAccept)

        await model.accept("r")
        XCTAssertTrue(fake.calls.isEmpty, "\(fake.calls)")
    }

    // MARK: Accept

    func testAcceptAsksForNoExpiryByDefault() async {
        let fake = core(request("r", keep: week))
        let model = RequestsViewModel(core: fake)

        await model.accept("r")

        XCTAssertEqual(fake.calls, ["accept:r:false"])
        XCTAssertEqual(fake.state.requests[0].status, .accepted)
    }

    func testAcceptKeepsTheSuggestionOnlyWhenTheBoxIsTicked() async {
        let fake = core(request("r", keep: week))
        let model = RequestsViewModel(core: fake)

        model.setKeep("r", true)
        XCTAssertTrue(model.ui.open[0].keep)
        await model.accept("r")

        XCTAssertEqual(fake.calls, ["accept:r:true"])
    }

    func testAnUntickedBoxIsTheDefaultOfACardWithASuggestion() {
        // "Keep them for N days" is never on until the person turns it on.
        let model = RequestsViewModel(core: core(request("r", keep: week)))
        XCTAssertFalse(model.ui.open[0].keep)
    }

    func testATickedBoxWithoutASuggestionNeverBecomesAnExpiry() async {
        let fake = core(request("r", keep: nil))
        let model = RequestsViewModel(core: fake)

        model.setKeep("r", true)
        XCTAssertFalse(model.ui.open[0].keep)
        await model.accept("r")

        XCTAssertEqual(fake.calls, ["accept:r:false"])
    }

    func testTheBoxIsPerRequestAndCanBeUnticked() {
        let model = RequestsViewModel(core: core(request("a", at: t0, keep: week), request("b", at: t0.addingTimeInterval(1), keep: week)))

        model.setKeep("a", true)
        XCTAssertEqual(Dictionary(uniqueKeysWithValues: model.ui.open.map { ($0.request.offerId, $0.keep) }), ["a": true, "b": false])
        model.setKeep("a", false)
        XCTAssertEqual(Dictionary(uniqueKeysWithValues: model.ui.open.map { ($0.request.offerId, $0.keep) }), ["a": false, "b": false])
    }

    func testAcceptingOneRequestDoesNotAcceptTheOthers() async {
        let fake = core(request("a", at: t0), request("b", at: t0.addingTimeInterval(1)))
        let model = RequestsViewModel(core: fake)

        await model.accept("b")

        XCTAssertEqual(fake.calls, ["accept:b:false"])
        XCTAssertEqual(fake.state.requests.first { $0.offerId == "a" }?.status, .pending)
    }

    func testARequestAnotherDeviceIsAcceptingIsNotAcceptedFromHere() async {
        let fake = core(request("r", handledElsewhere: true))
        await RequestsViewModel(core: fake).accept("r")
        XCTAssertTrue(fake.calls.isEmpty, "\(fake.calls)")
    }

    func testOfferClaimedShowsItsMessageAndKeepsTheRequest() async {
        let fake = core(request("r"))
        let model = RequestsViewModel(core: fake)

        fake.nextFailure = .claimed
        await model.accept("r")

        XCTAssertEqual(model.failure?.messageKey, "requests_error_claimed")
        // Still there, still pending, and the buttons are back: nothing was imported and nothing was lost.
        XCTAssertEqual(openIds(model), ["r"])
        let card = model.ui.open[0]
        XCTAssertEqual(card.request.status, .pending)
        XCTAssertFalse(card.working)
        XCTAssertTrue(card.canAccept)
    }

    func testANetworkFailureLeavesTheRequestPendingAndSaysSo() async {
        let fake = core(request("r", keep: week))
        let model = RequestsViewModel(core: fake)

        fake.nextFailure = .network
        await model.accept("r")

        XCTAssertEqual(model.failure?.messageKey, "snackbar_action_failed")
        XCTAssertEqual(fake.state.requests[0].status, .pending)
        XCTAssertTrue(model.ui.open[0].canAccept)
        // The box the person ticked is still there for the next try.
        model.setKeep("r", true)
        await model.accept("r")
        XCTAssertEqual(fake.calls, ["accept:r:false", "accept:r:true"])
        XCTAssertEqual(fake.state.requests[0].status, .accepted)
    }

    func testATransferThatEndedMeanwhileReadsAlreadyOver() async {
        let fake = core(request("r"))
        let model = RequestsViewModel(core: fake)

        fake.nextFailure = .offerExpired
        await model.accept("r")

        XCTAssertEqual(model.failure?.messageKey, "contacts_error_offer_over")
    }

    func testASecondTapWhileTheFirstRunsDoesNothingAndTheButtonsWait() async {
        let inner = core(request("a", at: t0), request("b", at: t0.addingTimeInterval(1)))
        let wrapped = WrappedContacts(inner)
        let gate = FakeGate()
        var accepts = 0
        wrapped.onAccept = { _, _ in
            accepts += 1
            await gate.wait()
        }
        let model = RequestsViewModel(core: wrapped)

        let first = Task { await model.accept("b") }
        _ = await eventually(model.ui.open.first { $0.request.offerId == "b" }?.working == true)
        await model.accept("b")

        XCTAssertEqual(accepts, 1)
        let running = model.ui.open.first { $0.request.offerId == "b" }
        XCTAssertEqual(running?.working, true)
        XCTAssertEqual(running?.canAccept, false)
        XCTAssertEqual(running?.canRefuse, false)
        // The other request stays answerable meanwhile.
        XCTAssertEqual(model.ui.open.first { $0.request.offerId == "a" }?.canAccept, true)

        gate.open()
        await first.value
        XCTAssertTrue(model.ui.open.contains { $0.request.offerId == "a" })
        XCTAssertTrue(model.ui.answered.contains { $0.offerId == "b" && $0.status == .accepted })
    }

    // MARK: Refuse, block, dismiss

    func testRefuseAnswersTheRequestAndNothingElse() async {
        let fake = core(request("r"))
        let model = RequestsViewModel(core: fake)

        await model.refuse("r")

        XCTAssertEqual(fake.calls, ["refuse:r"])
        XCTAssertEqual(model.ui.answered.map(\.offerId), ["r"])
        XCTAssertTrue(model.ui.open.isEmpty)
    }

    func testBlockRefusesTheRequestThenBlocksItsSender() async {
        let fake = core(request("r"))
        let model = RequestsViewModel(core: fake)

        await model.block("r")

        XCTAssertEqual(fake.calls, ["refuse:r", "block:\(lea)"])
        XCTAssertEqual(fake.state.contacts.map(\.peerSpaceId), [marc])
    }

    func testARefusalThatFailsDoesNotKeepTheBlockFromGoingThrough() async {
        let fake = core(request("r"))
        let model = RequestsViewModel(core: fake)

        fake.nextFailure = .network
        await model.block("r")

        XCTAssertEqual(fake.calls, ["refuse:r", "block:\(lea)"])
        XCTAssertNil(model.failure)
        XCTAssertEqual(fake.state.contacts.map(\.peerSpaceId), [marc])
    }

    func testARequestWithoutAContactHasNoOneToBlock() async {
        let fake = core(request("r", noSender: true))
        await RequestsViewModel(core: fake).block("r")
        XCTAssertTrue(fake.calls.isEmpty, "\(fake.calls)")
    }

    func testDismissForgetsAnAnsweredRequest() async {
        let fake = core(request("done", status: .accepted))
        let model = RequestsViewModel(core: fake)
        XCTAssertEqual(model.ui.answered.map(\.offerId), ["done"])

        await model.dismiss("done")

        XCTAssertEqual(fake.calls, ["dismiss:done"])
        XCTAssertTrue(model.ui.answered.isEmpty)
    }

    func testAFailureIsAMessageNeverACrash() async {
        let fake = core(request("done", status: .accepted))
        let model = RequestsViewModel(core: fake)

        fake.nextFailure = .unexpected
        await model.dismiss("done")

        XCTAssertEqual(model.failure?.messageKey, "contacts_error_unexpected")
        XCTAssertEqual(model.ui.answered.count, 1)
    }

    func testTwoFailuresInARowAreTwoDifferentValues() async {
        let fake = core(request("done", status: .accepted))
        let model = RequestsViewModel(core: fake)
        fake.nextFailure = .network
        await model.dismiss("done")
        let first = model.failure
        fake.nextFailure = .network
        await model.dismiss("done")
        XCTAssertEqual(model.failure?.messageKey, first?.messageKey)
        XCTAssertNotEqual(model.failure, first)
    }

    // MARK: What the states print

    func testNoStatePrintsANameOrAFileName() {
        let fake = core(request("r", files: ["SECRET-FILE.pdf"]))
        let model = RequestsViewModel(core: fake)
        let ui = model.ui
        for value in [ui, ui.open[0], model] as [Any] {
            var dumped = ""
            dump(value, to: &dumped)
            for printed in [String(describing: value), String(reflecting: value), dumped] {
                XCTAssertFalse(printed.contains("SECRET-FILE"), "\(printed) leaks a file name")
                XCTAssertFalse(printed.contains("Léa"), "\(printed) leaks a name")
            }
        }
    }
}
