import XCTest
@testable import TomiKit

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/ui/contacts/RequestLogicTest.kt: the rules of the Requests screen: order,
// expansion, the warnings that cannot be skipped, the keep flag, and what Accept needs.
final class RequestLogicTests: XCTestCase {
    private let t0 = Date(timeIntervalSince1970: 1_764_583_200)
    private let lea = RequestSender(peerSpaceId: "peer-lea", petname: "Léa", level: .inPerson)

    private func preview(_ names: String..., keep: Duration? = nil) -> RequestPreview {
        RequestPreview(files: names.map { RequestFile(name: $0, size: 10) }, totalBytes: Int64(10 * names.count), keepSuggestion: keep)
    }

    private func request(
        _ id: String, _ status: RequestStatus = .pending, at: Date? = nil, from: RequestSender?? = nil, preview: RequestPreview?? = nil,
        handledElsewhere: Bool = false, reason: String? = nil
    ) -> ContactRequest {
        let received = at ?? t0
        return ContactRequest(
            offerId: id, from: from ?? lea, status: status, receivedAt: received, expiresAt: received.addingTimeInterval(7 * 86_400),
            handledElsewhere: handledElsewhere, reason: reason, itemId: nil, preview: preview ?? self.preview("devis.pdf")
        )
    }

    private func ids(_ requests: [ContactRequest]) -> [String] { requests.map(\.offerId) }

    // MARK: Order and sections

    func testTheRequestsAreNewestFirstWhateverOrderTheCoreGave() {
        let list = [request("old", at: t0), request("new", at: t0.addingTimeInterval(60)), request("mid", at: t0.addingTimeInterval(30))]
        XCTAssertEqual(ids(RequestLogic.newestFirst(list)), ["new", "mid", "old"])
    }

    func testRequestsReceivedAtTheSameTimeKeepTheOrderOfTheCore() {
        let list = [request("a"), request("b"), request("c")]
        XCTAssertEqual(ids(RequestLogic.newestFirst(list)), ["a", "b", "c"])
    }

    func testOpenAndAnsweredAreTwoSectionsAndNothingIsInBoth() {
        let list = [
            request("p", .pending), request("a", .accepting), request("ok", .accepted), request("no", .refused),
            request("rej", .rejected), request("exp", .expired),
        ]
        XCTAssertEqual(Set(ids(RequestLogic.open(list))), ["p", "a"])
        XCTAssertEqual(Set(ids(RequestLogic.answered(list))), ["ok", "no", "rej", "exp"])
    }

    func testTheCounterCountsOnlyWhatWaitsForAnAnswer() {
        let list = [request("p1"), request("p2"), request("a", .accepting), request("done", .accepted)]
        XCTAssertEqual(RequestLogic.pendingCount(list), 2)
        XCTAssertEqual(RequestLogic.pendingCount([]), 0)
    }

    func testTheBannerCountsNothingWhileTheRelayOffersNoContacts() {
        let list = [request("p1"), request("p2")]
        XCTAssertEqual(RequestLogic.bannerCount(available: true, requests: list), 2)
        XCTAssertEqual(RequestLogic.bannerCount(available: false, requests: list), 0)
    }

    // MARK: Which card is expanded

    func testTheFirstPendingRequestIsExpandedAndTheOthersCollapsed() {
        let open = RequestLogic.open([request("old", at: t0), request("new", at: t0.addingTimeInterval(5))])
        XCTAssertEqual(RequestLogic.expandedId(open, chosen: nil), "new")
    }

    func testACardThePersonOpenedStaysOpenAndAGoneOneFallsBackToTheFirst() {
        let open = RequestLogic.open([request("old", at: t0), request("new", at: t0.addingTimeInterval(5))])
        XCTAssertEqual(RequestLogic.expandedId(open, chosen: "old"), "old")
        XCTAssertEqual(RequestLogic.expandedId(open, chosen: "answered-meanwhile"), "new")
        XCTAssertNil(RequestLogic.expandedId([], chosen: "x"))
    }

    func testARequestBeingAcceptedIsExpandedWhenItIsTheOnlyOne() {
        let open = RequestLogic.open([request("a", .accepting)])
        XCTAssertEqual(RequestLogic.expandedId(open, chosen: nil), "a")
    }

    // MARK: Warnings: computed from the request, never skipped

    func testAPlainRequestFromAContactHasNoWarning() {
        XCTAssertEqual(RequestLogic.warnings(request("r")), [])
    }

    func testAProgramInTheFilesWarns() {
        XCTAssertEqual(RequestLogic.warnings(request("r", preview: .some(preview("notes.pdf", "invoice.pdf.exe")))), [.executable])
        XCTAssertEqual(RequestLogic.warnings(request("r", preview: .some(preview("a.tar.gz", "b.pdf")))), [])
    }

    func testARequestThatCouldNotBeAttributedWarnsAsAnUnknownSender() {
        XCTAssertEqual(RequestLogic.warnings(request("r", from: .some(nil))), [.unknownSender])
    }

    func testTheWarningsAddUpInTheOrderTheyAreShown() {
        XCTAssertEqual(
            RequestLogic.warnings(request("u", from: .some(nil), preview: .some(preview("a.sh")))), [.unknownSender, .executable]
        )
    }

    func testTheWarningsOfACardDoNotDependOnWhatThePersonDid() {
        let risky = request("r", from: .some(nil), preview: .some(preview("setup.exe", keep: .seconds(7 * 86_400))))
        for expanded in [true, false] {
            for keep in [true, false] {
                for working in [true, false] {
                    let card = RequestCardState(request: risky, expanded: expanded, keep: keep, working: working, contactSuspended: false)
                    XCTAssertEqual(card.warnings, [.unknownSender, .executable])
                }
            }
        }
    }

    // MARK: The keep flag

    func testTheKeepTimeAppliesOnlyWhenTickedAndSuggested() {
        let suggested = request("s", preview: .some(preview("a.pdf", keep: .seconds(7 * 86_400))))
        let none = request("n", preview: .some(preview("a.pdf")))
        XCTAssertTrue(RequestLogic.keepApplies(suggested, ticked: true))
        // The default: the copies never expire.
        XCTAssertFalse(RequestLogic.keepApplies(suggested, ticked: false))
        // A tick that outlived its suggestion (it vanished from the request) never becomes an expiry.
        XCTAssertFalse(RequestLogic.keepApplies(none, ticked: true))
        XCTAssertFalse(RequestLogic.keepApplies(request("p", preview: .some(nil)), ticked: true))
    }

    // MARK: What Accept, Refuse and Block need

    func testAPendingRequestCanBeAcceptedRefusedAndItsSenderBlocked() {
        let r = request("r")
        XCTAssertTrue(RequestLogic.canAccept(r, contactSuspended: false, working: false))
        XCTAssertTrue(RequestLogic.canRefuse(r, working: false))
        XCTAssertTrue(RequestLogic.canBlock(r, working: false))
    }

    func testAcceptIsOffWhileThisDeviceImports() {
        let r = request("r", .accepting)
        XCTAssertFalse(RequestLogic.canAccept(r, contactSuspended: false, working: false))
        XCTAssertFalse(RequestLogic.canRefuse(r, working: false))
        XCTAssertFalse(RequestLogic.canBlock(r, working: false))
    }

    func testAcceptIsOffWhileAnotherDeviceAcceptsButTheRequestCanStillBeRefused() {
        let r = request("r", handledElsewhere: true)
        XCTAssertFalse(RequestLogic.canAccept(r, contactSuspended: false, working: false))
        XCTAssertTrue(RequestLogic.canRefuse(r, working: false))
    }

    func testAcceptIsOffForASuspendedContact() {
        XCTAssertFalse(RequestLogic.canAccept(request("r"), contactSuspended: true, working: false))
    }

    func testEveryButtonWaitsWhileACallOfTheScreenRuns() {
        let r = request("r")
        XCTAssertFalse(RequestLogic.canAccept(r, contactSuspended: false, working: true))
        XCTAssertFalse(RequestLogic.canRefuse(r, working: true))
        XCTAssertFalse(RequestLogic.canBlock(r, working: true))
    }

    func testARequestThatCouldNotBeAttributedCannotBeAccepted() {
        let unknown = request("r", from: .some(nil))
        XCTAssertFalse(RequestLogic.canAccept(unknown, contactSuspended: false, working: false))
        // It can still be refused.
        XCTAssertTrue(RequestLogic.canRefuse(unknown, working: false))
    }

    func testARequestWithoutAContactHasNoOneToBlock() {
        XCTAssertFalse(RequestLogic.canBlock(request("r", from: .some(nil)), working: false))
    }

    func testTheStateOfACardAppliesTheRules() {
        var card = RequestCardState(request: request("r", handledElsewhere: true), expanded: true, keep: false, working: false, contactSuspended: false)
        XCTAssertFalse(card.canAccept)
        XCTAssertTrue(card.canRefuse)
        XCTAssertTrue(card.canBlock)
        card.request = request("r")
        card.contactSuspended = true
        XCTAssertFalse(card.canAccept)
        card.contactSuspended = false
        XCTAssertTrue(card.canAccept)
    }

    // MARK: Answered requests

    func testAnAnsweredRequestReadsAsWhatItBecame() {
        XCTAssertEqual(RequestLogic.answeredLine(request("a", .accepted)), .accepted)
        XCTAssertEqual(RequestLogic.answeredLine(request("b", .refused)), .refused)
        XCTAssertEqual(RequestLogic.answeredLine(request("c", .expired)), .expired)
    }

    func testEveryAutomaticRefusalReadsTheSame() {
        // Whatever the stable reason, the person is told one thing: it could not be verified. The reason is not shown.
        let reasons = [
            "offer_stale", "offer_malformed", "offer_unsupported", "offer_sender_unknown", "offer_decryption_failed", "offer_secret_refused",
            "something_new",
        ]
        for reason in reasons {
            XCTAssertEqual(RequestLogic.answeredLine(request("r", .rejected, reason: reason)), .rejectedUnverified, reason)
        }
    }

    // MARK: Hidden content

    func testAHiddenRequestSaysSoAndStillWarnsOfAProgramWhoseNameIsNotShown() {
        var hidden = RequestPreview(files: [], totalBytes: 10, keepSuggestion: nil, hidden: true, fileCount: 1)
        XCTAssertTrue(RequestLogic.isHidden(request("h", preview: .some(hidden))))
        XCTAssertFalse(RequestLogic.isHidden(request("r")))
        XCTAssertFalse(RequestLogic.isHidden(request("x", preview: .some(nil))), "an answered request has no preview")
        XCTAssertEqual(RequestLogic.warnings(request("h", preview: .some(hidden))), [])
        hidden.hasExecutable = true
        XCTAssertEqual(RequestLogic.warnings(request("h", preview: .some(hidden))), [.executable])
    }

    func testARequestClosedWithItsContactReadsAsARefusal() {
        // Removing or blocking a contact closes its open requests as local refusals, with no reason: not "could not be verified".
        XCTAssertEqual(RequestLogic.answeredLine(request("r", .rejected, reason: nil)), .refused)
    }

    func testEachLineHasItsOwnWords() {
        let labels = AnsweredLine.allCases.map(RequestLogic.answeredLabel)
        XCTAssertEqual(labels.count, Set(labels).count)
        XCTAssertEqual(RequestLogic.answeredLabel(.rejectedUnverified), "requests_rejected")
    }

    // MARK: Messages

    func testARequestAnotherDeviceIsAcceptingHasItsOwnMessage() {
        XCTAssertEqual(RequestLogic.failureMessage(ContactFailure.claimed), "requests_error_claimed")
        XCTAssertEqual(RequestLogic.failureMessage(ContactFailure.claimed as Error), "requests_error_claimed")
    }

    func testATransferThatEndedReadsAlreadyOverNotNotAccepted() {
        for failure in [ContactFailure.offerExpired, .closed, .offerNotFound, .notAccepted] {
            XCTAssertEqual(RequestLogic.failureMessage(failure), "contacts_error_offer_over", "\(failure)")
        }
    }

    func testTheOtherFailuresKeepTheirUsualMessage() {
        XCTAssertEqual(RequestLogic.failureMessage(ContactFailure.network), ContactMessages.key(of: ContactFailure.network))
        struct Boom: Error {}
        XCTAssertEqual(RequestLogic.failureMessage(Boom()), "contacts_error_unexpected")
    }

    func testTheFooterLimitsAreTheOnesOfTheSpec() {
        // spec/contacts-v1.md 6.1: 5 offers per link, 7 days.
        XCTAssertEqual(RequestLogic.maxPendingPerContact, 5)
        XCTAssertEqual(RequestLogic.offerLifetimeDays, 7)
    }
}
