import XCTest
@testable import TomiKit

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/send/OfferStagingTest.kt: the manifest of a staged offer, where it lives, and what the
// start-up purge and the departure leave of it. On a real folder.
final class OfferStagingTests: XCTestCase {
    private var base: URL!
    private var root: URL { base.appendingPathComponent("offer-staging", isDirectory: true) }

    override func setUpWithError() throws {
        base = FileManager.default.temporaryDirectory.appendingPathComponent("tomi-offer-test-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: base, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: base)
    }

    private let pair = ShareSeal.makeKeyPair()

    private func staging(keys: ShareSeal.KeyPair? = nil) -> FileOfferStaging {
        let pair = keys ?? self.pair
        return FileOfferStaging(root: root, keys: { pair })
    }

    /// A file of the draft being sent, as the send screen has it (a copy inside the app).
    private func pickedFile(_ name: String, text: String = "bytes") throws -> SharedFile {
        let dir = base.appendingPathComponent("picked/\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let url = dir.appendingPathComponent(name)
        try Data(text.utf8).write(to: url)
        return SharedFile(url: url, name: name, mime: "application/pdf", size: Int64(text.utf8.count))
    }

    // MARK: The manifest

    func testAManifestComesBackAsItWasWrittenNamesWithQuotesAccentsAndLineBreaksIncluded() throws {
        let manifest = OfferManifest(
            peer: "11111111-2222-4333-8444-555555555555", keepSecs: 604_800,
            files: [OfferFile(path: "/cache/a b/\"x\".pdf", name: "devis \"final\" – Léa\n(2).pdf"), OfferFile(path: "/cache/2", name: "日本語.txt")],
            started: true
        )
        XCTAssertEqual(OfferManifest.decode(manifest.encode()), manifest)
        var noKeep = manifest
        noKeep.keepSecs = nil
        XCTAssertNil(OfferManifest.decode(noKeep.encode())?.keepSecs)
    }

    func testTheMessageOfAnOfferComesBackAsItWasWrittenAndAManifestWithoutOneHasNone() {
        let message = OfferMessage(title: "Devis \"final\"", text: "# Titre\nÀ signer\t\\ merci", markdown: true, url: "https://a.example/?q=1&r=2")
        let manifest = OfferManifest(peer: "p", keepSecs: nil, files: [], message: message)
        XCTAssertEqual(OfferManifest.decode(manifest.encode()), manifest)
        // Written before messages existed: files only.
        XCTAssertEqual(OfferManifest.decode(Data("{\"peer\":\"p\",\"started\":false,\"files\":[]}".utf8))?.message, .empty)
        XCTAssertNil(OfferManifest.decode(Data("{\"peer\":\"p\",\"title\":1,\"files\":[]}".utf8)), "a title that is not a text is no manifest")
        XCTAssertFalse(String(describing: manifest).contains("Devis"))
        XCTAssertFalse(String(describing: message).contains("Titre"))
    }

    func testAManifestKeepsThatTheContentWasHiddenAndOneOfBeforeTheFieldIsNot() {
        let manifest = OfferManifest(peer: "p", keepSecs: nil, files: [], secret: true)
        XCTAssertEqual(OfferManifest.decode(manifest.encode()), manifest)
        XCTAssertEqual(OfferManifest.decode(Data("{\"peer\":\"p\",\"started\":false,\"files\":[]}".utf8))?.secret, false)
        XCTAssertNil(
            OfferManifest.decode(Data("{\"peer\":\"p\",\"secret\":\"true\",\"files\":[]}".utf8)), "anything but a boolean is no manifest"
        )
    }

    func testATextThatIsNotAManifestIsNotAnOffer() {
        for bad in ["", "{", "[]", "{\"peer\":1}", "{\"peer\":\"p\",\"keepSecs\":\"x\",\"files\":[]}", "{\"peer\":\"p\",\"files\":[{}]}", "{}garbage"] {
            XCTAssertNil(OfferManifest.decode(Data(bad.utf8)), "accepted: \(bad)")
        }
        // The marker is optional (an older file): not handed over.
        XCTAssertEqual(OfferManifest.decode(Data("{\"peer\":\"p\",\"files\":[]}".utf8))?.started, false)
    }

    func testAManifestNeverPrintsAName() {
        let manifest = OfferManifest(peer: "p", keepSecs: nil, files: [OfferFile(path: "/cache/devis-confidentiel.pdf", name: "devis-confidentiel.pdf")])
        var dumped = ""
        dump(manifest, to: &dumped)
        for printed in [String(describing: manifest), String(reflecting: manifest), dumped, String(describing: manifest.files[0])] {
            XCTAssertFalse(printed.contains("devis"), printed)
        }
    }

    // MARK: The staging on disk

    func testTheFilesAndTheManifestLiveUnderTheStagingFolderAndNowhereElse() async throws {
        let staging = staging()
        let source = try pickedFile("a.pdf")
        let staged = await staging.stage(draftId: "draft-1", files: [source])
        XCTAssertEqual(staged.files.count, 1)
        XCTAssertEqual(staged.skipped, 0)
        try staging.write(draftId: "draft-1", manifest: OfferManifest(peer: "p", keepSecs: 3_600, files: staged.files))

        let dir = root.appendingPathComponent("draft-1")
        XCTAssertTrue(FileManager.default.fileExists(atPath: dir.appendingPathComponent("manifest.sealed").path))
        XCTAssertTrue(staged.files[0].path.hasPrefix(dir.path))
        XCTAssertEqual(staging.read(draftId: "draft-1")?.peer, "p")
        // A copy: the file of the draft is where it was, so that Undo can give the draft back.
        XCTAssertTrue(FileManager.default.fileExists(atPath: source.url.path))
        XCTAssertNotEqual(try Data(contentsOf: URL(fileURLWithPath: staged.files[0].path)), Data("bytes".utf8), "sealed, not a copy in clear")
        let clear = try staging.open(draftId: "draft-1", files: staged.files)
        XCTAssertEqual(try String(contentsOfFile: clear[0].path, encoding: .utf8), "bytes")
        XCTAssertEqual(clear[0].name, "a.pdf")
        XCTAssertFalse(FileManager.default.fileExists(atPath: base.appendingPathComponent("outgoing").path))
    }

    func testNothingOfAnOfferIsInClearOnTheDiskNamesIncluded() async throws {
        let staging = staging()
        let staged = await staging.stage(draftId: "draft-1", files: [try pickedFile("devis-confidentiel.pdf", text: "contenu secret")])
        try staging.write(draftId: "draft-1", manifest: OfferManifest(peer: "contact-space", keepSecs: nil, files: staged.files))
        let dir = root.appendingPathComponent("draft-1")
        let names = try FileManager.default.contentsOfDirectory(atPath: dir.path)
        XCTAssertFalse(names.isEmpty)
        for name in names where name != FileOfferStaging.startedName {
            XCTAssertFalse(name.contains("devis"), "a name on the disk: \(name)")
            let bytes = try Data(contentsOf: dir.appendingPathComponent(name))
            for clear in ["contenu secret", "contact-space", "devis"] {
                XCTAssertNil(bytes.range(of: Data(clear.utf8)), "\(clear) in clear in \(name)")
            }
        }
        // The copy made for the staging is gone: only the sealed one is left.
        XCTAssertFalse(names.contains { $0.contains("devis") })
    }

    func testAPartMovedToAnotherDraftAlteredOrWithoutTheKeyIsAsGoodAsNone() async throws {
        let staging = staging()
        let staged = await staging.stage(draftId: "a", files: [try pickedFile("a.pdf")])
        try staging.write(draftId: "a", manifest: OfferManifest(peer: "p", keepSecs: nil, files: staged.files))
        XCTAssertNotNil(staging.read(draftId: "a"))

        let moved = root.appendingPathComponent("b", isDirectory: true)
        try FileManager.default.createDirectory(at: moved, withIntermediateDirectories: true)
        try FileManager.default.copyItem(at: root.appendingPathComponent("a/manifest.sealed"), to: moved.appendingPathComponent("manifest.sealed"))
        XCTAssertNil(staging.read(draftId: "b"), "another draft")

        let other = self.staging(keys: ShareSeal.makeKeyPair())
        XCTAssertNil(other.read(draftId: "a"), "another key")
        XCTAssertThrowsError(try other.open(draftId: "a", files: staged.files))

        let sealedFile = URL(fileURLWithPath: staged.files[0].path)
        var bytes = try Data(contentsOf: sealedFile)
        bytes[bytes.count - 1] ^= 1
        try bytes.write(to: sealedFile)
        XCTAssertThrowsError(try staging.open(draftId: "a", files: staged.files), "a changed byte")
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.appendingPathComponent("a/open/0").path), "no clear file stays after a refusal")
    }

    func testWithoutAKeyNothingIsStagedAndNothingStaysInClear() async throws {
        struct NoKey: Error {}
        let staging = FileOfferStaging(root: root, keys: { throw NoKey() })
        let staged = await staging.stage(draftId: "draft-1", files: [try pickedFile("a.pdf")])
        XCTAssertTrue(staged.files.isEmpty)
        XCTAssertEqual(staged.skipped, 1)
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.appendingPathComponent("draft-1").path))
    }

    func testAnUnreadableFileIsSkippedAndCountedAsSuch() async throws {
        let staging = staging()
        let gone = SharedFile(url: base.appendingPathComponent("no-such-file.pdf"), name: "gone.pdf", mime: "application/pdf", size: 10)
        let staged = await staging.stage(draftId: "draft-1", files: [try pickedFile("a.pdf"), gone])
        XCTAssertEqual(staged.files.count, 1)
        XCTAssertEqual(staged.skipped, 1)
        XCTAssertEqual(staged.unreadable, 1, "it could not be read: not told as too large")
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.appendingPathComponent("draft-1/1-gone.pdf").path))
    }

    func testAFileOverTheLimitIsSkippedAndNotCountedAsUnreadable() async throws {
        let staging = staging()
        var big = try pickedFile("big.iso")
        big.size = ShareLimits.maxOfferFileBytes + 1
        let staged = await staging.stage(draftId: "draft-1", files: [big])
        XCTAssertEqual(staged.skipped, 1)
        XCTAssertEqual(staged.unreadable, 0)
        XCTAssertTrue(staged.files.isEmpty)
    }

    func testTheNameOfAStagedFileCannotLeaveItsFolder() async throws {
        let staging = staging()
        var sneaky = try pickedFile("a.pdf")
        sneaky.name = "../../escape.pdf"
        let staged = await staging.stage(draftId: "draft-1", files: [sneaky])
        XCTAssertEqual(staged.files.count, 1)
        XCTAssertTrue(staged.files[0].path.hasPrefix(root.appendingPathComponent("draft-1").path + "/"))
        XCTAssertEqual(staged.files[0].name, "escape.pdf")
        XCTAssertFalse(FileManager.default.fileExists(atPath: base.appendingPathComponent("escape.pdf").path))
    }

    func testRewritingTheManifestReplacesItWhole() throws {
        let staging = staging()
        try staging.write(draftId: "d", manifest: OfferManifest(peer: "p", keepSecs: nil, files: [OfferFile(path: "/a", name: "a")]))
        try staging.write(draftId: "d", manifest: OfferManifest(peer: "p", keepSecs: nil, files: [OfferFile(path: "/a", name: "a")], started: true))
        XCTAssertEqual(staging.read(draftId: "d")?.started, true)
        XCTAssertEqual(
            Set(try FileManager.default.contentsOfDirectory(atPath: root.appendingPathComponent("d").path)), ["manifest.sealed", "started"]
        )
    }

    func testDeleteRemovesTheFilesAndTheManifestTwiceIsFine() async throws {
        let staging = staging()
        let staged = await staging.stage(draftId: "draft-1", files: [try pickedFile("a.pdf")])
        try staging.write(draftId: "draft-1", manifest: OfferManifest(peer: "p", keepSecs: nil, files: staged.files))
        staging.delete(draftId: "draft-1")
        staging.delete(draftId: "draft-1")
        XCTAssertNil(staging.read(draftId: "draft-1"))
        XCTAssertFalse(FileManager.default.fileExists(atPath: root.appendingPathComponent("draft-1").path))
    }

    func testAnIdThatIsNotAPlainNameReachesNothing() throws {
        let staging = staging()
        let outside = base.appendingPathComponent("keep.txt")
        try Data("x".utf8).write(to: outside)
        staging.delete(draftId: "../keep.txt")
        staging.delete(draftId: "..")
        XCTAssertNil(staging.read(draftId: "../x"))
        XCTAssertTrue(FileManager.default.fileExists(atPath: outside.path))
        XCTAssertThrowsError(try staging.write(draftId: "../escape", manifest: OfferManifest(peer: "p", keepSecs: nil, files: []))) {
            XCTAssertEqual($0 as? OfferStagingError, .badId)
        }
    }

    func testTheDraftsOnDiskAreListed() throws {
        let staging = staging()
        try staging.write(draftId: "b", manifest: OfferManifest(peer: "p", keepSecs: nil, files: []))
        try staging.write(draftId: "a", manifest: OfferManifest(peer: "p", keepSecs: nil, files: []))
        XCTAssertEqual(staging.draftIds(), ["a", "b"])
    }

    // MARK: The purge of the start-up

    private func draft(_ name: String, age: TimeInterval, now: Date, started: Bool = false) throws -> URL {
        let dir = root.appendingPathComponent(name, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try Data("sealed copy".utf8).write(to: dir.appendingPathComponent("0.sealed"))
        // The purge does not open the manifest: it looks for it, and for the mark of a job that handed the offer over.
        try Data("sealed manifest".utf8).write(to: dir.appendingPathComponent("manifest.sealed"))
        if started { FileManager.default.createFile(atPath: dir.appendingPathComponent("started").path, contents: nil) }
        try FileManager.default.setAttributes([.modificationDate: now.addingTimeInterval(-age)], ofItemAtPath: dir.path)
        return dir
    }

    private func exists(_ url: URL) -> Bool { FileManager.default.fileExists(atPath: url.path) }

    func testThePurgeOfTheStartUpKeepsADraftYoungerThan24HoursAndDeletesAnOlderOne() throws {
        let now = Date()
        let young = try draft("young", age: 23 * 3600, now: now)
        let old = try draft("old", age: 25 * 3600, now: now)

        let lost = OfferStagingPurge.purgeAll(root: root, now: now)

        XCTAssertTrue(exists(young), "the job that sends it is resumed at the start")
        XCTAssertFalse(exists(old))
        XCTAssertEqual(lost, 1, "one offer that was never handed over was lost")
    }

    func testADraftHandedToTheCoreGoesAtTheNextStartWhateverItsAge() throws {
        let now = Date()
        let started = try draft("started", age: 1, now: now, started: true)
        let startedOld = try draft("started-old", age: 30 * 3600, now: now, started: true)
        let waiting = try draft("waiting", age: 1, now: now)

        let lost = OfferStagingPurge.purgeAll(root: root, now: now)

        XCTAssertFalse(exists(started), "the core has its own copy: no clear copy stays after a job that stopped in the call")
        XCTAssertFalse(exists(startedOld))
        XCTAssertTrue(exists(waiting))
        XCTAssertEqual(lost, 0, "a handed-over draft is not a lost offer")
    }

    func testADraftWithNoManifestWasNeverScheduledAndGoes() throws {
        let now = Date()
        let bare = root.appendingPathComponent("bare", isDirectory: true)
        try FileManager.default.createDirectory(at: bare, withIntermediateDirectories: true)
        try Data("x".utf8).write(to: bare.appendingPathComponent("a.bin"))

        XCTAssertEqual(OfferStagingPurge.purgeAll(root: root, now: now), 0, "nothing that was scheduled is lost")

        XCTAssertFalse(exists(bare))
    }

    func testOnlyOffersThatWereWaitingAreCountedAndThePersonIsToldOnce() throws {
        let now = Date()
        _ = try draft("old-1", age: 40 * 3600, now: now)
        _ = try draft("old-2", age: 50 * 3600, now: now)
        _ = try draft("old-started", age: 50 * 3600, now: now, started: true)
        let lost = OfferStagingPurge.purgeAll(root: root, now: now)
        XCTAssertEqual(lost, 2)
    }

    func testThePurgeDoesNotFailWithoutAnyStaging() {
        XCTAssertEqual(OfferStagingPurge.purgeAll(root: root), 0)
    }

    func testLeavingTheSpaceWipesEveryStagedOfferWhateverItsAge() throws {
        let now = Date()
        _ = try draft("young", age: 1, now: now)
        _ = try draft("older", age: 10 * 3600, now: now)
        OfferStagingPurge.wipe(root: root)
        XCTAssertFalse(exists(root))
    }
}
