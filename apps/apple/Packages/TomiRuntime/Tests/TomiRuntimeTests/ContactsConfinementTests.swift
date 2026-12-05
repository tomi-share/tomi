import Foundation
import XCTest

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/core/UniffiConfinementTest.kt, for the contacts: the records of the Rust core stay
// inside the adapter. A generated record is a struct whose description prints every field, the verification code and the safety code of
// an exchange included (crates/core/src/ffi/contacts.rs): the rule that keeps them out of a state, a log or a message is structural. These
// tests read the sources of the repository (they run on the Mac, the simulator sees its disk).
final class ContactsConfinementTests: XCTestCase {
    /// `apps/apple`, found from this file: `Packages/TomiRuntime/Tests/TomiRuntimeTests/<this file>`.
    private let appleRoot = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent()

    private func sources(under paths: [String]) throws -> [(path: String, text: String)] {
        var found: [(String, String)] = []
        for path in paths {
            let root = appleRoot.appendingPathComponent(path)
            guard let walker = FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil) else { continue }
            for case let url as URL in walker where url.pathExtension == "swift" {
                found.append((relative(url), try String(contentsOf: url, encoding: .utf8)))
            }
        }
        return found
    }

    private func relative(_ url: URL) -> String {
        String(url.path.dropFirst(appleRoot.path.count + 1))
    }

    /// Every Swift file of the apps and of their packages, but the bindings themselves and the tests.
    private func appSources() throws -> [(path: String, text: String)] {
        try sources(under: [
            "Packages/TomiKit/Sources", "Packages/TomiRuntime/Sources", "Packages/TomiDesign/Sources",
            "Tomi", "TomiMac", "TomiShare",
        ])
    }

    private let runtime = "Packages/TomiRuntime/Sources/TomiRuntime/"

    func testTheSourcesAreFound() throws {
        let all = try appSources()
        XCTAssertGreaterThan(all.count, 50, "the test must find the sources (run from the repository)")
        XCTAssertTrue(all.contains { $0.path == runtime + "RustContactExchange.swift" })
    }

    func testOnlyTheRuntimeImportsTheGeneratedBindings() throws {
        let importers = try appSources()
            .filter { $0.text.split(separator: "\n").contains { $0.trimmingCharacters(in: .whitespaces) == "import TomiCore" } }
            .map(\.path)
            .filter { !$0.hasPrefix(runtime) }
        XCTAssertEqual(importers, [], "these files use the generated records")
    }

    func testThePromptOfAnExchangeIsNamedByItsAdapterOnly() throws {
        // `FfiContactPrompt` carries the verification code and the safety code: converted in RustContactExchange.swift, nowhere else.
        let readers = try appSources().filter { $0.text.contains("FfiContactPrompt") }.map(\.path)
        XCTAssertEqual(readers, [runtime + "RustContactExchange.swift"])
    }

    func testTheVerificationCodeOfTheCoreIsReadByTheSessionAdaptersOnly() throws {
        // The `sas` field of a prompt: read where the record is converted, nowhere else.
        let allowed: Set<String> = [
            runtime + "RustInviteSession.swift", runtime + "RustTomiCoreAdapter.swift", runtime + "RustContactExchange.swift",
        ]
        let readers = try appSources().filter { $0.text.range(of: #"\.sas\b"#, options: .regularExpression) != nil }.map(\.path)
        XCTAssertFalse(readers.isEmpty)
        XCTAssertTrue(allowed.isSuperset(of: readers), "these files read the sas field: \(readers)")
        // The exchange of contacts is not the pairing: its adapter reads the prompt of contacts and nothing of the pairing.
        let exchange = try XCTUnwrap(try appSources().first { $0.path == runtime + "RustContactExchange.swift" }).text
        XCTAssertFalse(exchange.contains("FfiInvitePrompt") || exchange.contains("FfiJoinPrompt"))
    }

    func testTheSafetyCodeIsReadWhereThePromptIsConvertedAndInTheContactMapping() throws {
        let readers = try appSources().filter { $0.text.range(of: #"\.safetyCode\b"#, options: .regularExpression) != nil }.map(\.path)
        // The contact record (ContactsMapping.swift) and the prompt (RustContactExchange.swift) carry it; the UI reads `SafetyCode.groups()`:
        // the contact page (behind "Show") is the one screen that draws it.
        let allowed: Set<String> = [
            runtime + "ContactsMapping.swift", runtime + "RustContactExchange.swift",
            "Packages/TomiKit/Sources/TomiKit/Model/Contacts.swift", "Packages/TomiKit/Sources/TomiKit/Testing/FakeContactsCore.swift",
            "Tomi/Features/Contacts/ContactSheetScreen.swift",
            // "Add a contact": the flow carries the prompt, the comparison screen draws the 20 digits of a remote re-verification.
            "Packages/TomiKit/Sources/TomiKit/Logic/Contacts/ContactExchangeFlow.swift", "Tomi/Features/Contacts/AddContactScreen.swift",
        ]
        XCTAssertTrue(allowed.isSuperset(of: readers), "these files read a safety code: \(readers)")
    }

    func testNothingThatTouchesAContactOrACodeLogsAnything() throws {
        // The names of the people and of the files, and the codes of an exchange. The files of the contacts, in the model, the logic, the
        // adapter and the fake.
        let named: Set<String> = [
            "Packages/TomiKit/Sources/TomiKit/Model/Contacts.swift",
            "Packages/TomiKit/Sources/TomiKit/Model/ContactsCore.swift",
            "Packages/TomiKit/Sources/TomiKit/Logic/Contacts/ContactErrors.swift",
            "Packages/TomiKit/Sources/TomiKit/Logic/Contacts/ContactListLogic.swift",
            "Packages/TomiKit/Sources/TomiKit/Logic/Contacts/ContactSheetLogic.swift",
            "Packages/TomiKit/Sources/TomiKit/Logic/Contacts/ContactMessages.swift",
            "Packages/TomiKit/Sources/TomiKit/Logic/Contacts/ContactsViewModel.swift",
            "Packages/TomiKit/Sources/TomiKit/Logic/Contacts/ContactViewStateRedaction.swift",
            "Tomi/Features/Contacts/ContactComponents.swift", "Tomi/Features/Contacts/ContactsScreen.swift",
            "Tomi/Features/Contacts/ContactSheetScreen.swift", "Tomi/Features/Contacts/SentOfferCard.swift",
            "Tomi/Features/Contacts/AddContactScreen.swift",
            "Packages/TomiKit/Sources/TomiKit/Logic/Contacts/ContactExchangeFlow.swift",
            "Packages/TomiKit/Sources/TomiKit/Logic/Contacts/ExecutableNames.swift",
            "Packages/TomiKit/Sources/TomiKit/Logic/Contacts/RequestLogic.swift",
            "Packages/TomiKit/Sources/TomiKit/Logic/Contacts/RequestsViewModel.swift",
            "Tomi/Features/Contacts/RequestsScreen.swift",
            // Sending to a contact: the names of the files and of the contact travel through these.
            "Packages/TomiKit/Sources/TomiKit/Logic/Send/ContactOfferCoordinator.swift",
            "Packages/TomiKit/Sources/TomiKit/Logic/Send/InAppContactOfferScheduler.swift",
            "Packages/TomiKit/Sources/TomiKit/Logic/Send/OfferManifest.swift",
            "Packages/TomiKit/Sources/TomiKit/Logic/Send/OfferStaging.swift",
            "Packages/TomiKit/Sources/TomiKit/Logic/Send/RecipientLogic.swift",
            "Packages/TomiKit/Sources/TomiKit/Logic/Send/ContactSendOutcomes.swift",
            "Packages/TomiKit/Sources/TomiKit/Logic/Feed/SentOffersLogic.swift",
            "Tomi/Features/Send/RecipientViews.swift",
            "Packages/TomiKit/Sources/TomiKit/Testing/FakeContactsCore.swift",
            runtime + "ContactsMapping.swift", runtime + "RustContacts.swift", runtime + "RustContactExchange.swift",
        ]
        let all = try appSources()
        let guarded = all.filter { named.contains($0.path) }
        XCTAssertEqual(Set(guarded.map(\.path)), named, "every named file exists")
        let logging = try NSRegularExpression(pattern: #"\b(print|debugPrint|dump|NSLog|os_log|fatalError)\(|\bLogger\(|\bos\.Logger\b|\bOSLog\b|\bprintStackTrace"#)
        let offenders = guarded.filter { file in
            logging.firstMatch(in: file.text, range: NSRange(file.text.startIndex..., in: file.text)) != nil
        }.map(\.path)
        XCTAssertEqual(offenders, [], "these files log")
    }

    func testTheContactScreensNeverCopyOrShareACode() throws {
        // The safety code is compared by eye or read aloud: never put on the clipboard, shared, selectable or kept in a state that is saved.
        let screens = try appSources().filter { $0.path.hasPrefix("Tomi/Features/Contacts/") }
        XCTAssertFalse(screens.isEmpty)
        let leaks = try NSRegularExpression(
            pattern: #"UIPasteboard|NSPasteboard|SensitiveClipboard|\.textSelection\(\.enabled|ShareLink|UIActivityViewController|NSSharingService|SystemShare|@AppStorage|@SceneStorage|UserDefaults|UNUserNotificationCenter|UNMutableNotificationContent|tomi-share://|NSUserActivity|onOpenURL|URL\(string"#
        )
        let offenders = screens.filter { file in
            leaks.firstMatch(in: file.text, range: NSRange(file.text.startIndex..., in: file.text)) != nil
        }.map(\.path)
        XCTAssertEqual(offenders, [], "these screens can copy, share or keep what they show")
    }

    func testTheAddContactScreenIsASecureScreenAndScansOnlyThroughTheSharedScanner() throws {
        // A secure screen from the first step to the last, the codes themselves out of captures, no text of a code selectable.
        let screen = try XCTUnwrap(try appSources().first { $0.path == "Tomi/Features/Contacts/AddContactScreen.swift" }).text
        XCTAssertTrue(screen.contains(".sensitiveScreen()"))
        XCTAssertTrue(screen.contains(".captureProtected()"))
        XCTAssertTrue(screen.contains(".textSelection(.disabled)"))
        // The camera is read through the scanner view the pairing screen already uses (`ScannerPreview`, on the iPhone, the iPad and the
        // Mac): no camera or vision API of its own, and the scanner is only asked its two shared answers.
        let own = try NSRegularExpression(
            pattern: #"AVFoundation|AVCapture|VisionKit|import Vision|DataScannerViewController|NSViewRepresentable|UIViewControllerRepresentable|QRDecoder"#
        )
        XCTAssertNil(own.firstMatch(in: screen, range: NSRange(screen.startIndex..., in: screen)), "the screen reads the camera itself")
        let uses = try NSRegularExpression(pattern: #"QRScanner[^\n]*"#)
        for match in uses.matches(in: screen, range: NSRange(screen.startIndex..., in: screen)) {
            let use = String(screen[Range(match.range, in: screen)!])
            XCTAssertTrue(use.hasPrefix("QRScanner.requestAccess()") || use.hasPrefix("QRScanner.isAvailable"), "unexpected use of the scanner: \(use)")
        }
        // A scan is only offered in person, and only after the person tapped for it.
        XCTAssertTrue(screen.contains("mode == .inPerson && scanning && !joining"))
        XCTAssertTrue(screen.contains("mode == .inPerson && !scanning"))
    }

    // MARK: Requests (port of RequestsSourceTest.kt and RequestNotificationContentTest.kt)

    private let requestFiles = [
        "Tomi/Features/Contacts/RequestsScreen.swift",
        "Packages/TomiKit/Sources/TomiKit/Logic/Contacts/RequestsViewModel.swift",
        "Packages/TomiKit/Sources/TomiKit/Logic/Contacts/RequestLogic.swift",
    ]

    private func text(of path: String) throws -> String {
        // Normalised: a checkout with CRLF line endings must read the same text.
        try XCTUnwrap(try appSources().first { $0.path == path }, path).text.replacingOccurrences(of: "\r\n", with: "\n")
    }

    func testTheRequestsScreenShowsNoPreviewNoThumbnailAndDecodesNothing() throws {
        // Nothing was downloaded, and an untrusted file is not decoded for somebody who has not agreed (docs/contacts-direct-sharing.md 5).
        let forbidden = [
            "UIImage", "NSImage", "platformImage", "AsyncImage", "CGImageSource", "QuickLook", "QLPreview", "WKWebView", "WebKit",
            "MarkdownBlocks", "HtmlSanitizer", "ImageViewer", "thumbnail", "attachmentPath", "FileManager",
        ]
        for path in requestFiles {
            let source = try text(of: path)
            for word in forbidden { XCTAssertFalse(source.contains(word), "\(path) mentions \(word)") }
        }
    }

    func testThereIsNoAcceptAllAndNoAutoAccept() throws {
        // Acceptance is per transfer, by rule: one call per request, none that takes the list, and the only call that imports something is
        // the one of a button, from a function that takes one id.
        let model = try text(of: "Packages/TomiKit/Sources/TomiKit/Logic/Contacts/RequestsViewModel.swift")
        XCTAssertNil(model.range(of: #"func accept\w*\(\s*_?\s*\w*\s*:\s*[\[\(]"#, options: .regularExpression))
        XCTAssertFalse(model.contains("acceptAll") || model.contains("AcceptAll"))
        XCTAssertEqual(model.components(separatedBy: "core.accept(").count - 1, 1, "one call that imports")
        XCTAssertTrue(model.contains("public func accept(_ offerId: String) async"))
        XCTAssertNil(model.range(of: #"\bfor\s+\w+\s+in\s"#, options: .regularExpression), "no loop in the view model, so none around the import")
        XCTAssertNil(model.range(of: #"\binit\([^)]*\)[^{]*\{[^}]*(accept|refuse)"#, options: .regularExpression), "nothing answered when it opens")
        let screen = try text(of: "Tomi/Features/Contacts/RequestsScreen.swift")
        XCTAssertFalse(screen.contains("accept_all") || screen.contains("acceptAll"))
        // The keep box is a choice that is never on by itself: no default of true anywhere.
        XCTAssertNil(model.range(of: #"kept\s*(:[^=\n]*)?=\s*\[[^\]\s]"#, options: .regularExpression), "nothing is ticked by default")
    }

    func testTheWarningsOfARequestHaveNoDismissAndNoSkip() throws {
        let screen = try text(of: "Tomi/Features/Contacts/RequestsScreen.swift")
        let start = try XCTUnwrap(screen.range(of: "private struct WarningCard"))
        let end = try XCTUnwrap(screen.range(of: "private struct AnsweredRequest"))
        let warning = String(screen[start.lowerBound ..< end.lowerBound])
        XCTAssertFalse(warning.isEmpty)
        for word in ["Button(", "onTapGesture", "onDismiss", "swipeActions", "contextMenu"] {
            XCTAssertFalse(warning.contains(word), "a warning offers \(word)")
        }
    }

    func testTheRequestsScreenNeverCopiesSharesOrKeepsAName() throws {
        let leaving = ["UIPasteboard", "NSPasteboard", "SensitiveClipboard", "ShareLink", "UIActivityViewController", "NSSharingService", "SystemShare"]
        let keeping = try NSRegularExpression(pattern: #"@SceneStorage|@AppStorage|UserDefaults|\b(print|debugPrint|dump|NSLog|os_log)\("#)
        for path in requestFiles {
            let source = try text(of: path)
            for word in leaving { XCTAssertFalse(source.contains(word), "\(path) mentions \(word)") }
            XCTAssertNil(keeping.firstMatch(in: source, range: NSRange(source.startIndex..., in: source)), "\(path) keeps or prints")
        }
    }

    func testTheRequestNotificationIsFixedWithNoParameterAndNoButton() throws {
        let source = try text(of: "Tomi/Notify/IncomingNotifications.swift")
        // No parameter: there is nothing to leak into the notification.
        XCTAssertTrue(source.contains("func showRequest() {"))
        let start = try XCTUnwrap(source.range(of: "func showRequest() {"))
        let end = try XCTUnwrap(source.range(of: "func cancelRequest() {"))
        let body = String(source[start.lowerBound ..< end.lowerBound])
        // Every text goes through the fixed keys: no other key, no argument, nothing of a request.
        let texts = try NSRegularExpression(pattern: #"L10n\.text\(([^)]*)\)"#)
        let found = texts.matches(in: body, range: NSRange(body.startIndex..., in: body)).map { String(body[Range($0.range(at: 1), in: body)!]) }
        XCTAssertEqual(Set(found), ["RequestNotificationContent.titleKey", "RequestNotificationContent.textKey"])
        for word in ["ContactRequest", "RequestPreview", "attachments", "badge", "UNNotificationAction", "subtitle", "summaryArgument"] {
            XCTAssertFalse(body.contains(word), "the request notification mentions \(word)")
        }
        // The only thing it carries is the internal route, as a flag.
        XCTAssertTrue(body.contains("[Self.opensRequestsKey: true]"))
        // Registered with no action at all: not "Accept", not "Refuse".
        XCTAssertTrue(source.contains("UNNotificationCategory(identifier: Self.categoryRequest, actions: []"))
        // Posted from the container only, which hands it nothing.
        let callers = try appSources().filter { $0.text.contains("showRequest(") && !$0.path.hasSuffix("IncomingNotifications.swift") }.map(\.path)
        XCTAssertEqual(callers, ["Tomi/App/AppContainer.swift"])
    }

    func testTheTapOnARequestNotificationOnlyOpensTheRequestsScreenThroughAnInternalRoute() throws {
        let container = try text(of: "Tomi/App/AppContainer.swift")
        let start = try XCTUnwrap(container.range(of: "if response.opensRequests {"))
        let tail = String(container[start.lowerBound...])
        let branch = String(tail[..<(try XCTUnwrap(tail.range(of: "return\n")).upperBound)])
        XCTAssertTrue(branch.contains("pendingRoute = .requests"))
        for word in ["open(", "URL(", "accept", "refuse", "block"] { XCTAssertFalse(branch.contains(word), "the tap does \(word)") }
        // The link parser has no word for it: nothing outside the app can open the screen.
        let links = try text(of: "Packages/TomiKit/Sources/TomiKit/Logic/DeepLink/DeepLink.swift")
        XCTAssertFalse(links.lowercased().contains("requests"))
    }

    // MARK: Sending to a contact (port of ContactOfferCoordinatorTest.kt's source checks)

    func testTheJobOfAnOfferKnowsNothingButADraftIdAndADeadline() throws {
        // The job gets a draft id and the end of the undo window, and reads the staging for everything else: who the offer is for, how long
        // to keep it and the names of the files are in the manifest of the staging, never in what the job is given.
        let scheduler = try text(of: "Packages/TomiKit/Sources/TomiKit/Logic/Send/InAppContactOfferScheduler.swift")
        for word in ["peer", "petname", "manifest", "OfferManifest", "OfferFile", "SharedFile", "keepSecs", "UserDefaults", "ContactsCore"] {
            XCTAssertFalse(scheduler.contains(word), "the job knows \(word)")
        }
        let coordinator = try text(of: "Packages/TomiKit/Sources/TomiKit/Logic/Send/ContactOfferCoordinator.swift")
        XCTAssertTrue(coordinator.contains("func schedule(draftId: String, deadline: UndoDeadline)"))
        XCTAssertTrue(coordinator.contains("scheduler.schedule(draftId: id, deadline: deadline)"))
    }

    func testTheOffersAreStagedInAFolderOfTheirOwnOutsideTheCoresFiles() throws {
        // `OfferFile` is never a path into the core's own `files/` tree (the contacts contract).
        let paths = try text(of: "Packages/TomiRuntime/Sources/TomiRuntime/CoreStorage.swift")
        XCTAssertTrue(paths.contains(#"public var offerStaging: URL { root.appendingPathComponent("offer-staging", isDirectory: true) }"#))
        XCTAssertFalse(paths.contains(#"files.appendingPathComponent("offer-staging""#))
        // Nothing else puts a file there, and nothing reads it but the staging: the container only gives the path.
        let users = try appSources().filter { $0.text.contains("offerStaging") }.map(\.path).sorted()
        XCTAssertEqual(users, ["Packages/TomiRuntime/Sources/TomiRuntime/CoreStorage.swift", "Tomi/App/AppContainer.swift"])
    }

    func testAnOfferIsOnlyEverHandedToTheCoreByTheCoordinator() throws {
        // One place calls `sendOffer`: the coordinator, after its marker. The screens and the view models never do.
        // (The adapter's own call on the generated bindings is the implementation of the contract, not a caller of it.)
        let callers = try appSources().filter { $0.text.contains(".sendOffer(") && !$0.path.hasSuffix("RustContacts.swift") }.map(\.path)
        XCTAssertEqual(callers, ["Packages/TomiKit/Sources/TomiKit/Logic/Send/ContactOfferCoordinator.swift"])
        let coordinator = try text(of: "Packages/TomiKit/Sources/TomiKit/Logic/Send/ContactOfferCoordinator.swift")
        let marker = try XCTUnwrap(coordinator.range(of: "marked.started = true"))
        let call = try XCTUnwrap(coordinator.range(of: "contacts.sendOffer("))
        XCTAssertLessThan(marker.lowerBound, call.lowerBound, "the marker is written before the call")
    }

    func testTheModelOfTheContactsImportsNothingButFoundationAndObservation() throws {
        // Pure logic, testable on the Mac: no UI, no core.
        let model = try appSources().filter { $0.path.hasPrefix("Packages/TomiKit/Sources/TomiKit/") && $0.path.contains("Contacts") }
        XCTAssertFalse(model.isEmpty)
        for file in model {
            let imports = file.text.split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }.filter { $0.hasPrefix("import ") }
            for line in imports {
                XCTAssertTrue(["import Foundation", "import Observation"].contains(line), "\(file.path): \(line)")
            }
        }
    }
}
