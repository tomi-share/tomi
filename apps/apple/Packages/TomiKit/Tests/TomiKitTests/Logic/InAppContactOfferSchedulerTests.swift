import XCTest
@testable import TomiKit

// The job of an offer while the app runs (Android: `ContactOfferWorker` and `WorkManagerOfferScheduler`): it waits out the undo window, waits
// for the network, hands the draft over once, and a draft that waited for the network goes when `retryNow` says it is back.
@MainActor
final class InAppContactOfferSchedulerTests: XCTestCase {
    private var now: Int64 = 1_000
    private var sleeps: [Duration] = []
    private var dispatched: [String] = []
    private var online = true

    private func makeScheduler() -> InAppContactOfferScheduler {
        let scheduler = InAppContactOfferScheduler(monotonicMs: { [unowned self] in now }, sleep: { [unowned self] in sleeps.append($0) })
        scheduler.isOnline = { [unowned self] in online }
        scheduler.dispatch = { [unowned self] id in
            dispatched.append(id)
            return .handed
        }
        return scheduler
    }

    func testTheJobWaitsOutTheUndoWindowThenHandsTheDraftOver() async {
        let scheduler = makeScheduler()
        scheduler.schedule(draftId: "d1", deadline: UndoDeadline.startingAt(now, windowMs: 3_000))
        _ = await eventually(dispatched == ["d1"])
        XCTAssertEqual(sleeps, [.milliseconds(3_000)])
        _ = await eventually(!scheduler.isScheduled("d1"))
        XCTAssertFalse(scheduler.isScheduled("d1"))
    }

    func testUndoStopsTheJobBeforeItHandsAnythingOver() async {
        let gate = FakeGate()
        let scheduler = InAppContactOfferScheduler(monotonicMs: { [unowned self] in now }, sleep: { _ in await gate.wait() })
        scheduler.dispatch = { [unowned self] id in
            dispatched.append(id)
            return .handed
        }
        scheduler.schedule(draftId: "d1", deadline: UndoDeadline.startingAt(now, windowMs: 3_000))
        XCTAssertTrue(scheduler.isScheduled("d1"))
        scheduler.cancel(draftId: "d1")
        gate.open()
        for _ in 0 ..< 50 { await Task.yield() }
        XCTAssertTrue(dispatched.isEmpty)
        XCTAssertFalse(scheduler.isScheduled("d1"))
    }

    func testWithNoNetworkTheDraftStaysAndGoesWhenItIsBack() async {
        online = false
        let scheduler = makeScheduler()
        scheduler.schedule(draftId: "d1", deadline: UndoDeadline.startingAt(now, windowMs: 3_000))
        _ = await eventually(!scheduler.isScheduled("d1"))
        XCTAssertTrue(dispatched.isEmpty, "nothing is handed over without a network")

        online = true
        scheduler.retryNow()
        _ = await eventually(dispatched == ["d1"])
        XCTAssertEqual(dispatched, ["d1"])
    }

    func testResumeAfterALaunchStartsAtOnceAndNeverTwice() async {
        let scheduler = makeScheduler()
        scheduler.ensureScheduled(draftId: "d1")
        scheduler.ensureScheduled(draftId: "d1")
        _ = await eventually(dispatched == ["d1"])
        for _ in 0 ..< 20 { await Task.yield() }
        XCTAssertEqual(dispatched, ["d1"])
        XCTAssertTrue(sleeps.isEmpty, "the window is long over after a launch")
    }

    func testTheDeviceLeavingItsSpaceStopsEveryJob() async {
        let gate = FakeGate()
        let scheduler = InAppContactOfferScheduler(monotonicMs: { [unowned self] in now }, sleep: { _ in await gate.wait() })
        scheduler.dispatch = { [unowned self] id in
            dispatched.append(id)
            return .handed
        }
        scheduler.schedule(draftId: "a", deadline: UndoDeadline.startingAt(now, windowMs: 3_000))
        scheduler.schedule(draftId: "b", deadline: UndoDeadline.startingAt(now, windowMs: 3_000))
        scheduler.cancelAll()
        gate.open()
        for _ in 0 ..< 50 { await Task.yield() }
        XCTAssertTrue(dispatched.isEmpty)
        XCTAssertFalse(scheduler.isScheduled("a") || scheduler.isScheduled("b"))
    }
}
