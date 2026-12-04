import XCTest
@testable import TomiKit

// The undo window of "Send to a contact" from the menu of a card: the same rules as Android's FeedViewModel.sendItemToContact / undoItemSend.
@MainActor
final class ItemSendWindowTests: XCTestCase {
    /// A clock the test turns by hand: `sleep` waits until `release()`.
    private final class Clock {
        private var waiting: [CheckedContinuation<Void, Never>] = []
        func sleep(_: Duration) async {
            await withCheckedContinuation { waiting.append($0) }
        }

        func release() {
            let all = waiting
            waiting = []
            all.forEach { $0.resume() }
        }

        var sleeping: Int { waiting.count }
    }

    private final class Counter {
        var sent = 0
    }

    private func rig() -> (ItemSendWindow, Clock, Counter) {
        let clock = Clock()
        return (ItemSendWindow(sleep: { await clock.sleep($0) }), clock, Counter())
    }

    private func settle() async {
        for _ in 0 ..< 20 { await Task.yield() }
    }

    func testTheSendRunsOnlyWhenTheWindowIsOver() async {
        let (window, clock, counter) = rig()
        XCTAssertTrue(window.start { counter.sent += 1 })
        await settle()
        XCTAssertEqual(counter.sent, 0, "nothing leaves while the window runs")
        XCTAssertTrue(window.isWaiting)
        clock.release()
        await settle()
        XCTAssertEqual(counter.sent, 1)
        XCTAssertFalse(window.isWaiting)
    }

    func testUndoInsideTheWindowSendsNothing() async {
        let (window, clock, counter) = rig()
        window.start { counter.sent += 1 }
        await settle()
        XCTAssertTrue(window.undo())
        XCTAssertFalse(window.isWaiting)
        clock.release()
        await settle()
        XCTAssertEqual(counter.sent, 0)
    }

    func testUndoAfterTheSendLeftIsTooLate() async {
        let (window, clock, counter) = rig()
        window.start { counter.sent += 1 }
        await settle()
        clock.release()
        await settle()
        XCTAssertFalse(window.undo())
        XCTAssertEqual(counter.sent, 1)
    }

    func testASecondTapWhileOneWaitsDoesNothing() async {
        let (window, clock, counter) = rig()
        XCTAssertTrue(window.start { counter.sent += 1 })
        await settle()
        XCTAssertFalse(window.start { counter.sent += 10 })
        clock.release()
        await settle()
        XCTAssertEqual(counter.sent, 1, "one send, the first")
    }

    func testANewSendIsPossibleOnceTheFirstIsDoneOrUndone() async {
        let (window, clock, counter) = rig()
        window.start { counter.sent += 1 }
        await settle()
        window.undo()
        clock.release()
        await settle()
        XCTAssertTrue(window.start { counter.sent += 1 })
        await settle()
        clock.release()
        await settle()
        XCTAssertEqual(counter.sent, 1)
        XCTAssertTrue(window.start { counter.sent += 1 })
    }

    func testUndoWithNothingWaitingIsFalse() {
        let (window, _, _) = rig()
        XCTAssertFalse(window.undo())
    }
}
