import Foundation
import TomiKit
import XCTest
@testable import Tomi

/// The metered connection: what counts as metered, and what the feed offers while a history transfer waits for another network.
@MainActor
final class MeteredNetworkTests: XCTestCase {
    private func makeModel() -> (FeedViewModel, PreviewCore) {
        let core = PreviewCore(items: [], localDevice: PreviewFixtures.phone)
        let suite = "MeteredNetworkTests.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults().removePersistentDomain(forName: suite) }
        let model = FeedViewModel(
            core: core,
            prefs: UserPrefs(defaults: UserDefaults(suiteName: suite)!),
            gate: BiometricGate { _ in .success },
            network: NetworkMonitor(),
            feedback: FeedbackCenter()
        )
        return (model, core)
    }

    private func eventually(_ condition: () -> Bool, file: StaticString = #filePath, line: UInt = #line) async {
        for _ in 0..<200 {
            if condition() { return }
            try? await Task.sleep(for: .milliseconds(5))
        }
        XCTFail("condition never held", file: file, line: line)
    }

    func testAnExpensiveOrConstrainedConnectionIsMetered() {
        XCTAssertFalse(NetworkMonitor.isMetered(expensive: false, constrained: false))
        XCTAssertTrue(NetworkMonitor.isMetered(expensive: true, constrained: false))
        XCTAssertTrue(NetworkMonitor.isMetered(expensive: false, constrained: true))
        XCTAssertTrue(NetworkMonitor.isMetered(expensive: true, constrained: true))
    }

    func testTheFeedOffersToContinueOnlyWhileATransferWaits() {
        let (model, core) = makeModel()
        XCTAssertFalse(model.showsMeteredTransfer)
        core.state.transfersWaitingForUnmetered = ["t1"]
        XCTAssertTrue(model.showsMeteredTransfer)
        core.state.transfersWaitingForUnmetered = []
        XCTAssertFalse(model.showsMeteredTransfer)
    }

    func testContinuingLetsEveryWaitingTransferGoOn() async {
        let (model, core) = makeModel()
        core.state.transfersWaitingForUnmetered = ["t1", "t2"]
        model.continueMeteredTransfers()
        await eventually { core.calls.contains("allowOnMetered:t2") }
        XCTAssertTrue(core.calls.contains("allowOnMetered:t1"))
    }

    func testTheSettingGoesThroughTheCore() async throws {
        let (_, core) = makeModel()
        let before = await core.deferTransfersOnMetered()
        XCTAssertFalse(before)
        try await core.setDeferTransfersOnMetered(true)
        let after = await core.deferTransfersOnMetered()
        XCTAssertTrue(after)
        XCTAssertEqual(core.calls, ["defer:true"])
    }
}
