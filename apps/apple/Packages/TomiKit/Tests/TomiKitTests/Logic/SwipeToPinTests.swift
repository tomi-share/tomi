import XCTest
@testable import TomiKit

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/ui/feed/SwipeToPinTest.kt (logic parts): the swipe to the RIGHT
// pins a card (unpins a pinned one), with the stages of the archive swipe mirrored.
//
// Not ported (Compose only): the cases that drive a real `AnchoredDraggableState`. Their decision part is the one of the
// archive swipe (`settleTarget` on the distance, whichever side) plus the side of the offset and the ends of the anchors,
// covered here.
final class SwipeToPinTests: XCTestCase {
    private let source = DeviceRef(id: "pc", name: "PC-Bureau")
    private let now = Date(timeIntervalSince1970: 1_793_872_800)

    private func item(pinned: Bool = false, archived: Bool = false) -> TomiItem {
        .readable(
            id: "1", sourceDevice: source, createdAt: now, text: RichText(plain: "a"),
            pinned: pinned, pinnedAt: pinned ? now : nil, archived: archived, archivedAt: archived ? now : nil
        )
    }

    // ---- Anchors ------------------------------------------------------------------------------------------------------

    func testBothSidesGiveFiveAnchorsMirroredAroundRest() {
        let anchors = SwipeArchiveLogic.anchors(width: 1000, openPx: 100, hasEnd: true, hasStart: true)
        XCTAssertEqual(anchors.count, 5)
        XCTAssertEqual(anchors.positionOf(.open), -100)
        XCTAssertEqual(anchors.positionOf(.out), -1000)
        XCTAssertEqual(anchors.positionOf(.openStart), 100)
        XCTAssertEqual(anchors.positionOf(.outStart), 1000)
    }

    func testASideWithoutActionHasNoAnchorSoTheCardDoesNotMoveThatWay() {
        let startOnly = SwipeArchiveLogic.anchors(width: 1000, openPx: 100, hasEnd: false, hasStart: true)
        XCTAssertEqual(startOnly.count, 3)
        XCTAssertEqual(startOnly.minPosition, 0)
        XCTAssertEqual(startOnly.maxPosition, 1000)
        XCTAssertTrue(startOnly.positionOf(.open).isNaN)
        let endOnly = SwipeArchiveLogic.anchors(width: 1000, openPx: 100) // what the archive swipe always had
        XCTAssertEqual(endOnly.count, 3)
        XCTAssertEqual(endOnly.maxPosition, 0)
    }

    func testTheStartOpenStageStaysUnderTheThresholdOnANarrowCardToo() {
        XCTAssertEqual(
            SwipeArchiveLogic.anchors(width: 100, openPx: 88, hasEnd: false, hasStart: true).positionOf(.openStart), 58, accuracy: 0.001
        )
    }

    // The decision part of `aDragToTheRightDoesNotMoveACardWithoutAPinAction` and `aDragToTheLeftDoesNotMoveACardThatOnlyPins`.
    func testADragStopsAtRestOnTheSideThatHasNoAction() {
        let archiveOnly = SwipeArchiveLogic.anchors(width: 1000, openPx: 100)
        XCTAssertEqual(archiveOnly.clamp(300), 0)
        XCTAssertEqual(archiveOnly.clamp(-300), -300)
        XCTAssertEqual(archiveOnly.clamp(-1500), -1000)
        let pinOnly = SwipeArchiveLogic.anchors(width: 1000, openPx: 100, hasEnd: false, hasStart: true)
        XCTAssertEqual(pinOnly.clamp(-300), 0)
        XCTAssertEqual(pinOnly.clamp(300), 300)
        XCTAssertEqual(pinOnly.clamp(1500), 1000)
        let both = SwipeArchiveLogic.anchors(width: 1000, openPx: 100, hasEnd: true, hasStart: true)
        XCTAssertEqual(both.clamp(-300), -300)
        XCTAssertEqual(both.clamp(300), 300)
    }

    // ---- Side of an offset ----------------------------------------------------------------------------------------------

    func testTheSideAndTheDistanceFollowTheSignOfTheOffset() {
        XCTAssertEqual(SwipeArchiveLogic.revealStart(250), 250)
        XCTAssertEqual(SwipeArchiveLogic.revealStart(-250), 0)
        XCTAssertEqual(SwipeArchiveLogic.revealStart(.nan), 0)
        XCTAssertEqual(SwipeArchiveLogic.magnitude(250), 250)
        XCTAssertEqual(SwipeArchiveLogic.magnitude(-250), 250)
        XCTAssertEqual(SwipeArchiveLogic.magnitude(.nan), 0)
        XCTAssertTrue(SwipeArchiveLogic.isStartSide(40))
        XCTAssertFalse(SwipeArchiveLogic.isStartSide(-40))
        XCTAssertFalse(SwipeArchiveLogic.isStartSide(0))
    }

    func testTheStagesOfTheLeftAreTheOnesOfTheRightOnTheStartSide() {
        XCTAssertEqual(SwipeArchiveLogic.onSide(.open, start: true), .openStart)
        XCTAssertEqual(SwipeArchiveLogic.onSide(.out, start: true), .outStart)
        XCTAssertEqual(SwipeArchiveLogic.onSide(.resting, start: true), .resting)
        XCTAssertEqual(SwipeArchiveLogic.onSide(.open, start: false), .open)
        XCTAssertEqual(SwipeArchiveLogic.onSide(.out, start: false), .out)
    }

    func testTheTapsOfAnOpenCardExistOnBothSides() {
        XCTAssertTrue(SwipeArchiveLogic.isOpenForTaps(settled: .openStart, exiting: false))
        XCTAssertFalse(SwipeArchiveLogic.isOpenForTaps(settled: .openStart, exiting: true))
        XCTAssertFalse(SwipeArchiveLogic.isOpenForTaps(settled: .outStart, exiting: false))
    }

    // The decision part of the Kotlin settle cases to the right: the distance decides, as on the left.
    func testReleasedToTheRightTheDistanceDecidesAsOnTheLeft() {
        func target(_ offset: Float) -> SwipeValue {
            let settled = SwipeArchiveLogic.settleTarget(
                was: .closed, reveal: SwipeArchiveLogic.magnitude(offset), width: 1000, openPx: 100, hysteresis: 30
            )
            return SwipeArchiveLogic.onSide(settled, start: SwipeArchiveLogic.isStartSide(offset))
        }
        XCTAssertEqual(target(60), .resting)
        XCTAssertEqual(target(250), .openStart)
        XCTAssertEqual(target(620), .outStart)
        XCTAssertEqual(target(-620), .out)
    }

    func testADecisionOnEachSideIsDeliveredOnceByItsOwnDelivery() {
        let archive = PendingDelivery<ArchiveAction>()
        let pin = PendingDelivery<PinAction>()
        archive.arm(.archive)
        pin.arm(.pin)
        var seen = [String]()
        XCTAssertTrue(archive.deliver { seen.append("\($0)") })
        XCTAssertTrue(pin.deliver { seen.append("\($0)") })
        XCTAssertFalse(archive.deliver { seen.append("\($0)") })
        XCTAssertFalse(pin.deliver { seen.append("\($0)") })
        XCTAssertEqual(seen, ["archive", "pin"])
    }

    // ---- The action of the right ----------------------------------------------------------------------------------------

    func testAnUnpinnedCardPinsAndAPinnedOneUnpins() {
        XCTAssertEqual(ArchiveSwipe.pinSwipeAction(item()), .pin)
        XCTAssertEqual(ArchiveSwipe.pinSwipeAction(item(pinned: true)), .unpin)
        XCTAssertEqual(PinAction.pin.inverse, .unpin)
        XCTAssertEqual(PinAction.unpin.inverse, .pin)
    }

    func testAnArchivedCardHasNoPinSwipeBecauseUndoCouldNotBringItBack() {
        XCTAssertNil(ArchiveSwipe.pinSwipeAction(item(archived: true)))
    }

    func testAPinnedCardSwipesToTheRightOnlyAndAnUnpinnedOneBothWays() {
        let local = "me"
        let pinned = item(pinned: true)
        XCTAssertNil(ArchiveSwipe.swipeAction(pinned, localDeviceId: local)) // no archive by swipe on a pinned card
        XCTAssertEqual(ArchiveSwipe.pinSwipeAction(pinned), .unpin)
        let plain = item()
        XCTAssertEqual(ArchiveSwipe.swipeAction(plain, localDeviceId: local), .archive)
        XCTAssertEqual(ArchiveSwipe.pinSwipeAction(plain), .pin)
    }
}
