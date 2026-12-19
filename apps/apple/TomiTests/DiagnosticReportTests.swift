import Foundation
import TomiKit
import XCTest
@testable import Tomi

/// The diagnostic report screen: what it shows for what the core answers.
@MainActor
final class DiagnosticReportTests: XCTestCase {
    func testTheReportOfTheCoreIsShownAsIs() async {
        let core = PreviewCore(items: [], localDevice: PreviewFixtures.phone)
        core.diagnosticText = "Tomi diagnostic report\nitems: 3\n"

        let state = await DiagnosticReportState.load(from: core)

        XCTAssertEqual(state, .ready("Tomi diagnostic report\nitems: 3\n"))
        XCTAssertEqual(core.calls, ["diagnosticReport"])
    }

    func testAReportTheCoreCannotBuildIsSaidNotThrown() async {
        let core = PreviewCore(items: [], localDevice: PreviewFixtures.phone)
        core.diagnosticText = nil

        let state = await DiagnosticReportState.load(from: core)

        XCTAssertEqual(state, .failed)
    }

    func testAnEmptyReportCountsAsAFailure() async {
        let core = PreviewCore(items: [], localDevice: PreviewFixtures.phone)
        core.diagnosticText = "  \n"

        let state = await DiagnosticReportState.load(from: core)

        XCTAssertEqual(state, .failed)
    }
}
