import XCTest
@testable import TomiKit

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/notify/RequestNotifierTest.kt and RequestNotificationContentTest.kt: the generic
// "New request" notification: when it is posted, when it is taken down, that it is handed nothing, and what it is made of.
final class RequestNotifierStateTests: XCTestCase {
    private let t0 = Date(timeIntervalSince1970: 1_764_583_200)
    private func request(_ id: String, _ status: RequestStatus = .pending) -> ContactRequest {
        ContactRequest(
            offerId: id, from: RequestSender(peerSpaceId: "peer", petname: "Léa-PETNAME", level: .inPerson, fromNewDevice: false),
            status: status, receivedAt: t0, expiresAt: t0.addingTimeInterval(3600), handledElsewhere: false, reason: nil, itemId: nil,
            preview: RequestPreview(files: [RequestFile(name: "SECRET-FILE.pdf", size: 123)], totalBytes: 123, keepSuggestion: nil)
        )
    }

    /// One reading, as the app does it after every change of the requests.
    @discardableResult
    private func read(
        _ state: inout RequestNotifierState, _ requests: [ContactRequest], available: Bool = true, visible: Bool = false,
        enabled: Bool = true
    ) -> RequestNotifierState.Update {
        state.update(requests: requests, available: available, appVisible: visible, enabled: enabled)
    }

    // MARK: History

    func testTheFirstReadingIsHistoryAndPostsNothing() {
        var s = RequestNotifierState()
        XCTAssertEqual(read(&s, [request("old1"), request("old2")]), RequestNotifierState.Update())
    }

    func testTheFirstReadingWithNoRequestAtAllPostsNothing() {
        var s = RequestNotifierState()
        XCTAssertFalse(read(&s, []).announce)
    }

    // MARK: A new request

    func testANewPendingRequestWhileTheAppIsNotVisiblePostsOnce() {
        var s = RequestNotifierState()
        read(&s, [request("old")])
        XCTAssertTrue(read(&s, [request("old"), request("new")]).announce)
    }

    func testAReReadOfTheSameListPostsNothingMore() {
        var s = RequestNotifierState()
        read(&s, [])
        var announced = 0
        for list in [[request("a")], [request("a")], [request("a")]] {
            if read(&s, list).announce { announced += 1 }
        }
        XCTAssertEqual(announced, 1)
    }

    func testNothingIsPostedWhileTheAppIsOnScreen() {
        var s = RequestNotifierState()
        read(&s, [])
        XCTAssertFalse(read(&s, [request("a")], visible: true).announce)
    }

    func testNothingIsPostedInTheDemo() {
        var s = RequestNotifierState()
        read(&s, [], enabled: false)
        let update = read(&s, [request("a")], enabled: false)
        XCTAssertFalse(update.announce)
        XCTAssertFalse(s.synced(SyncReport(newRequests: 2), after: update, requests: [request("a")], appVisible: false, enabled: false))
    }

    func testARequestThatIsNotPendingIsNotNews() {
        var s = RequestNotifierState()
        read(&s, [])
        // Refused without asking, or accepted on another device: nobody has to answer it.
        XCTAssertFalse(read(&s, [request("r1", .rejected), request("r2", .accepted), request("r3", .expired)]).announce)
    }

    func testTwoNewRequestsAtOnceStillPostOneNotification() {
        var s = RequestNotifierState()
        read(&s, [])
        // One reading, one decision: the notification is one fixed identifier and never says how many.
        XCTAssertTrue(read(&s, [request("a"), request("b")]).announce)
    }

    func testARequestThatWasSeenWhileVisibleIsNotAnnouncedWhenTheAppLeaves() {
        var s = RequestNotifierState()
        read(&s, [])
        read(&s, [request("a")], visible: true)
        XCTAssertFalse(read(&s, [request("a")], visible: false).announce)
    }

    // MARK: Taking it down

    func testTheNotificationIsTakenDownWhenNothingIsPendingAnyMore() {
        var s = RequestNotifierState()
        read(&s, [])
        XCTAssertTrue(read(&s, [request("a")]).announce)
        // Answered here or on another device: nothing waits any more.
        XCTAssertTrue(read(&s, [request("a", .accepted)]).cancel)
    }

    func testTheNotificationStaysWhileAnotherRequestIsStillPending() {
        var s = RequestNotifierState()
        read(&s, [])
        read(&s, [request("a"), request("b")])
        XCTAssertFalse(read(&s, [request("a", .refused), request("b")]).cancel)
    }

    func testAPendingRequestThatWasThereAtStartKeepsItsNotificationOfAPreviousRun() {
        var s = RequestNotifierState()
        let update = read(&s, [request("old")])
        // Pending at start: not news, and not taken down either.
        XCTAssertFalse(update.cancel)
        XCTAssertFalse(update.announce)
    }

    // MARK: The feature turning on

    func testTheFeatureTurningOnListsWhatWasHeldAndAnnouncesNothing() {
        var s = RequestNotifierState()
        read(&s, [], available: false)
        // The first session that tells the relay offers contacts: the list that was already held shows up. A new baseline, not news.
        XCTAssertFalse(read(&s, [request("held1"), request("held2")], available: true).announce)
        // A request that comes afterwards is news.
        XCTAssertTrue(read(&s, [request("held1"), request("held2"), request("new")]).announce)
    }

    // MARK: The report of a sync

    func testASyncThatBroughtRequestsPostsWhileTheAppIsNotVisible() {
        // The request is already held (and known): the report is what a process with no earlier reading acts on.
        var s = RequestNotifierState()
        let held = [request("held")]
        let update = read(&s, held)
        XCTAssertTrue(s.synced(SyncReport(newRequests: 1), after: update, requests: held, appVisible: false))
    }

    func testASyncReportIsNotPostedWhenNothingIsPendingAnyMore() {
        var s = RequestNotifierState()
        let held = [request("held", .accepted)]
        let update = read(&s, held)
        XCTAssertFalse(s.synced(SyncReport(newRequests: 1), after: update, requests: held, appVisible: false))
    }

    func testASyncThatBroughtNothingPostsNothing() {
        var s = RequestNotifierState()
        let update = read(&s, [])
        XCTAssertFalse(s.synced(.none, after: update, requests: [], appVisible: false))
        XCTAssertFalse(s.synced(SyncReport(newRequests: 0), after: update, requests: [request("a")], appVisible: false))
    }

    func testASyncReportIsSilentWhileTheAppIsOnScreen() {
        var s = RequestNotifierState()
        let held = [request("held")]
        let update = read(&s, held)
        XCTAssertFalse(s.synced(SyncReport(newRequests: 3), after: update, requests: held, appVisible: true))
    }

    func testASyncReportDoesNotRingTwiceForWhatTheReadingAlreadyAnnounced() {
        var s = RequestNotifierState()
        read(&s, [])
        let list = [request("a")]
        let update = read(&s, list)
        XCTAssertTrue(update.announce)
        XCTAssertFalse(s.synced(SyncReport(newRequests: 1), after: update, requests: list, appVisible: false))
    }

    func testTheStateStartsAgainAfterTheDeviceLeftItsSpace() {
        var s = RequestNotifierState()
        read(&s, [])
        s.reset()
        // The first reading of the next space is history again.
        XCTAssertFalse(read(&s, [request("a")]).announce)
    }

    // MARK: Generic by construction

    func testTheContentIsTwoFixedKeysAndNoButton() {
        XCTAssertEqual(RequestNotificationContent.titleKey, "notif_request_title")
        XCTAssertEqual(RequestNotificationContent.textKey, "notif_request_text")
        // The lock screen shows the same two lines.
        XCTAssertEqual(RequestNotificationContent.publicTitleKey, RequestNotificationContent.titleKey)
        XCTAssertEqual(RequestNotificationContent.publicTextKey, RequestNotificationContent.textKey)
        // No "Accept", and no "Refuse" either: a request is answered on the Requests screen, where the warnings are.
        XCTAssertEqual(RequestNotificationContent.actionButtons, 0)
        XCTAssertEqual(RequestNotificationContent.pushAlertBodyKey, "ios_push_request_body")
    }

    func testTheIdentifierIsFixedAndNotTheOneOfAnItemOrOfTheDevicesNotification() {
        XCTAssertEqual(RequestNotificationContent.identifier, "eu.shaffe.tomi.request")
        XCTAssertNotEqual(RequestNotificationContent.thread, IncomingNotificationContent.Group.links.rawValue)
        XCTAssertNotEqual(RequestNotificationContent.thread, IncomingNotificationContent.Group.files.rawValue)
        XCTAssertNotEqual(RequestNotificationContent.opensRequestsKey, "opensDevices")
    }
}
