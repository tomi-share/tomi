import XCTest
@testable import TomiKit

private extension ContactOfferCoordinator {
    /// An offer that is not hidden: what every test sends but the one about hidden content.
    func submit(peer: String, files: [SharedFile], keepSecs: Int64?, message: OfferMessage = .empty) async throws -> ContactSubmission {
        try await submit(peer: peer, files: files, keepSecs: keepSecs, message: message, secret: false)
    }
}

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/send/ContactOfferCoordinatorTest.kt: the files offered to a contact: staged with a
// manifest, handed to the core by a job once the undo window is over. Undo before the deadline stops the job and wipes the staging; a
// failure is told without any name; nothing but the draft id and the deadline reaches the job.
@MainActor
final class ContactOfferCoordinatorTests: XCTestCase {
    private let peerA = FakeContactsCore.peerA

    @MainActor
    private final class Setup {
        let contacts = FakeContactsCore()
        let staging = MemoryOfferStaging()
        let scheduler = RecordingOfferScheduler()
        let outcomes = ContactSendOutcomes()
        var elapsed: Int64 = 10_000
        var counter = 0
        var coordinator: ContactOfferCoordinator!

        init(peer: String) {
            contacts.state.contacts = [FakeContactsCore.fakeContact(peer: peer, petname: "Léa")]
            coordinator = ContactOfferCoordinator(
                contacts: contacts, scheduler: scheduler, staging: staging, outcomes: outcomes,
                monotonicMs: { [unowned self] in elapsed },
                newId: { [unowned self] in
                    counter += 1
                    return "draft-\(counter)"
                }
            )
        }
    }

    private func setup() -> Setup { Setup(peer: peerA) }

    private func file(_ name: String, size: Int64 = 10) -> SharedFile {
        SharedFile(url: URL(fileURLWithPath: "/picked/\(name)"), name: name, mime: "application/pdf", size: size)
    }

    private func failureOf(_ block: () async throws -> Void) async -> ContactFailure? {
        do {
            try await block()
            return nil
        } catch {
            return error as? ContactFailure
        }
    }

    // MARK: submit

    func testSubmitStagesTheFilesWritesTheManifestAndSchedulesTheJobOnTheSharedDeadline() async throws {
        let s = setup()
        let sent = try await s.coordinator.submit(peer: peerA, files: [file("devis.pdf"), file("plan.png")], keepSecs: 3_600)

        XCTAssertEqual(sent.id, "draft-1")
        XCTAssertEqual(sent.fileCount, 2)
        XCTAssertEqual(sent.deadline.atElapsedMs, 10_000 + 3_000)
        XCTAssertEqual(s.scheduler.scheduled.count, 1)
        XCTAssertEqual(s.scheduler.scheduled[0].0, "draft-1")
        XCTAssertEqual(s.scheduler.scheduled[0].1.atElapsedMs, sent.deadline.atElapsedMs)

        let manifest = try XCTUnwrap(s.staging.read(draftId: "draft-1"))
        XCTAssertEqual(manifest.peer, peerA)
        XCTAssertEqual(manifest.keepSecs, 3_600)
        XCTAssertEqual(manifest.files.map(\.name), ["devis.pdf", "plan.png"])
        XCTAssertFalse(manifest.started)
        // Nothing went to the core yet: the undo window is not over.
        XCTAssertTrue(s.contacts.calls.allSatisfy { !$0.hasPrefix("sendOffer") })
    }

    func testALimitExceededIsToldBeforeAnythingIsCopied() async {
        let s = setup()
        let tooMany = (1 ... 33).map { file("f\($0)") }
        let first = await failureOf { _ = try await s.coordinator.submit(peer: peerA, files: tooMany, keepSecs: nil) }
        XCTAssertEqual(first, .tooLarge)
        let big = [file("big.iso", size: 25 * 1024 * 1024 + 1)]
        let second = await failureOf { _ = try await s.coordinator.submit(peer: peerA, files: big, keepSecs: nil) }
        XCTAssertEqual(second, .tooLarge)
        let together = (1 ... 5).map { file("p\($0)", size: 24 * 1024 * 1024) }
        let third = await failureOf { _ = try await s.coordinator.submit(peer: peerA, files: together, keepSecs: nil) }
        XCTAssertEqual(third, .tooLarge)
        XCTAssertTrue(s.staging.dirs.isEmpty, "nothing was staged")
        XCTAssertTrue(s.scheduler.scheduled.isEmpty)
    }

    func testAMessageAloneIsStagedAndHandedToTheCoreWithItsTitleTextAndLink() async throws {
        let s = setup()
        let message = OfferMessage(title: "Courses", text: "- pain\n- lait", markdown: true, url: "https://a.example")
        _ = try await s.coordinator.submit(peer: peerA, files: [], keepSecs: nil, message: message)
        XCTAssertEqual(s.staging.read(draftId: "draft-1")?.message, message)
        let dispatched = await s.coordinator.dispatch("draft-1")
        XCTAssertEqual(dispatched, .handed)
        XCTAssertEqual(s.contacts.sentMessages, [message])
        XCTAssertEqual(s.contacts.sentFiles.first?.isEmpty, true)
    }

    func testAHiddenDraftIsHandedToTheCoreAsHidden() async throws {
        let s = setup()
        _ = try await s.coordinator.submit(
            peer: peerA, files: [file("code.pdf")], keepSecs: nil, message: OfferMessage(text: "0000"), secret: true
        )
        let hidden = await s.coordinator.dispatch("draft-1")
        XCTAssertEqual(hidden, .handed)
        XCTAssertEqual(s.contacts.state.outgoingOffers.map(\.hidden), [true])
        XCTAssertTrue(s.staging.dirs.isEmpty)

        _ = try await s.coordinator.submit(peer: peerA, files: [file("devis.pdf")], keepSecs: nil)
        let ordinary = await s.coordinator.dispatch("draft-2")
        XCTAssertEqual(ordinary, .handed)
        XCTAssertEqual(s.contacts.sentSecrets, [true, false])
        XCTAssertEqual(s.contacts.state.outgoingOffers.map(\.hidden), [false, true])
    }

    func testAHiddenDraftForAContactWhoCannotReadItIsNotSentAtAllAndNothingOfItStays() async throws {
        let s = setup()
        s.contacts.state.contacts = s.contacts.state.contacts.map {
            var older = $0
            older.canSendHidden = false
            return older
        }
        _ = try await s.coordinator.submit(
            peer: peerA, files: [file("code.pdf")], keepSecs: nil, message: OfferMessage(text: "0000"), secret: true
        )
        let refused = await s.coordinator.dispatch("draft-1")
        XCTAssertEqual(refused, .failed)
        XCTAssertEqual(s.contacts.sentSecrets, [true], "told to the core as hidden, and never tried unhidden instead")
        XCTAssertTrue(s.contacts.state.outgoingOffers.isEmpty)
        XCTAssertEqual(s.outcomes.pending, .hiddenNotSupported)
        XCTAssertTrue(s.staging.dirs.isEmpty)
    }

    func testNothingAtAllIsNotAnOffer() async {
        let s = setup()
        let failure = await failureOf { _ = try await s.coordinator.submit(peer: peerA, files: [], keepSecs: nil) }
        XCTAssertEqual(failure, .fileInvalid)
        XCTAssertTrue(s.staging.dirs.isEmpty)
    }

    func testALongMessageGoesToAContactAsItGoesToMyDevices() async throws {
        let s = setup()
        // Far over the old limits of a contact (title 512, text 10 240, link 2 048 bytes): only the 1 MiB of an item, which the core checks.
        let long = OfferMessage(
            title: String(repeating: "é", count: 1_000),
            text: String(repeating: "a", count: 100_000),
            url: "https://a.example/" + String(repeating: "c", count: 4_000)
        )
        _ = try await s.coordinator.submit(peer: peerA, files: [], keepSecs: nil, message: long)
        let dispatched = await s.coordinator.dispatch("draft-1")
        XCTAssertEqual(dispatched, .handed)
        XCTAssertEqual(s.contacts.sentMessages, [long])
    }

    func testTheChecksAreHintsAnUnknownSizeIsNotGuessed() {
        XCTAssertNil(ContactOfferCoordinator.precheck([file("a.pdf", size: -1)]))
        XCTAssertNil(ContactOfferCoordinator.precheck((1 ... 32).map { file("f\($0)") }))
        XCTAssertNil(ContactOfferCoordinator.precheck([file("a.pdf", size: 25 * 1024 * 1024)]))
    }

    func testAFileThatCouldNotBeCopiedStopsTheOfferItIsNeverSentWithoutIt() async {
        let s = setup()
        s.staging.skip = 1
        let failure = await failureOf { _ = try await s.coordinator.submit(peer: peerA, files: [file("a.pdf"), file("b.pdf")], keepSecs: nil) }
        XCTAssertEqual(failure, .tooLarge)
        XCTAssertTrue(s.staging.dirs.isEmpty, "what was copied is deleted")
        XCTAssertTrue(s.scheduler.scheduled.isEmpty)
    }

    func testAFileThatCannotBeReadIsNotToldAsTooLarge() async {
        let s = setup()
        s.staging.skip = 1
        s.staging.unreadable = 1
        let failure = await failureOf { _ = try await s.coordinator.submit(peer: peerA, files: [file("a.pdf"), file("b.pdf")], keepSecs: nil) }
        XCTAssertEqual(failure, .fileInvalid)
        XCTAssertTrue(s.staging.dirs.isEmpty)
    }

    func testAManifestThatCannotBeWrittenLeavesNothingBehind() async {
        let s = setup()
        s.staging.failWrites = true
        var failed = false
        do {
            _ = try await s.coordinator.submit(peer: peerA, files: [file("a.pdf")], keepSecs: nil)
        } catch {
            failed = true
        }
        XCTAssertTrue(failed)
        XCTAssertTrue(s.staging.dirs.isEmpty)
        XCTAssertTrue(s.scheduler.scheduled.isEmpty)
    }

    func testASubmitThatIsCancelledWhileTheFilesAreCopiedLeavesNothingBehind() async {
        let s = setup()
        let task = Task { try await s.coordinator.submit(peer: peerA, files: [file("a.pdf")], keepSecs: nil) }
        task.cancel()
        let result = await task.result
        // Either it lost the race (and the staging is its own to undo) or it was stopped: never a staging with no job.
        switch result {
        case .success: XCTAssertEqual(s.scheduler.scheduled.count, 1)
        case .failure:
            XCTAssertTrue(s.staging.dirs.isEmpty)
            XCTAssertTrue(s.scheduler.scheduled.isEmpty)
        }
    }

    // MARK: undo

    func testUndoBeforeTheDeadlineStopsTheJobAndWipesTheStaging() async throws {
        let s = setup()
        let sent = try await s.coordinator.submit(peer: peerA, files: [file("devis.pdf")], keepSecs: nil)
        XCTAssertNotNil(s.staging.read(draftId: "draft-1"))
        s.elapsed += 1_000

        XCTAssertEqual(s.coordinator.cancel(sent), .cancelled)

        XCTAssertEqual(s.scheduler.cancelled, ["draft-1"])
        XCTAssertNil(s.staging.read(draftId: "draft-1"))
        XCTAssertTrue(s.staging.dirs.isEmpty, "not a file of it stays")
        // And a job that runs anyway finds nothing, and tells nothing.
        let dispatched = await s.coordinator.dispatch("draft-1")
        XCTAssertEqual(dispatched, .gone)
        XCTAssertTrue(s.contacts.calls.allSatisfy { !$0.hasPrefix("sendOffer") })
    }

    func testUndoAfterTheDeadlineIsTooLateAndTouchesNothing() async throws {
        let s = setup()
        let sent = try await s.coordinator.submit(peer: peerA, files: [file("devis.pdf")], keepSecs: nil)
        s.elapsed += 3_000 + 1

        XCTAssertEqual(s.coordinator.cancel(sent), .tooLate)

        XCTAssertTrue(s.scheduler.cancelled.isEmpty)
        XCTAssertNotNil(s.staging.read(draftId: "draft-1"), "the job still has its files")
    }

    func testUndoIsTooLateOnceTheJobMarkedTheOfferAsHandedOverWhateverTheClockSays() async throws {
        let s = setup()
        let sent = try await s.coordinator.submit(peer: peerA, files: [file("devis.pdf")], keepSecs: nil)
        // The job at the very edge of the deadline: the marker is set, and the clock still says the window is open.
        var marked = try XCTUnwrap(s.staging.read(draftId: "draft-1"))
        marked.started = true
        try s.staging.write(draftId: "draft-1", manifest: marked)
        s.elapsed += 1_000

        XCTAssertEqual(s.coordinator.cancel(sent), .tooLate)

        XCTAssertTrue(s.scheduler.cancelled.isEmpty, "the job is not stopped")
        XCTAssertNotNil(s.staging.read(draftId: "draft-1"), "and its files stay")
    }

    func testUndoThatWinsTheEdgeMakesTheJobFindNothing() async throws {
        let s = setup()
        let sent = try await s.coordinator.submit(peer: peerA, files: [file("devis.pdf")], keepSecs: nil)
        s.elapsed += 2_999

        XCTAssertEqual(s.coordinator.cancel(sent), .cancelled)
        let dispatched = await s.coordinator.dispatch("draft-1")
        XCTAssertEqual(dispatched, .gone)
        XCTAssertTrue(s.contacts.calls.allSatisfy { !$0.hasPrefix("sendOffer") })
    }

    func testUndoAndTheJobRacingExactlyOneWins() async throws {
        // Both run on the main actor with no suspension between their check and their act: whichever starts first wins, the other sees it.
        for undoFirst in [true, false] {
            let s = setup()
            let sent = try await s.coordinator.submit(peer: peerA, files: [file("devis.pdf")], keepSecs: nil)
            s.elapsed += 1_000
            var outcome: ContactCancelOutcome?
            var dispatched: OfferDispatch?
            if undoFirst {
                outcome = s.coordinator.cancel(sent)
                dispatched = await s.coordinator.dispatch("draft-1")
            } else {
                dispatched = await s.coordinator.dispatch("draft-1")
                outcome = s.coordinator.cancel(sent)
            }
            let offers = s.contacts.calls.filter { $0.hasPrefix("sendOffer") }.count
            if undoFirst {
                XCTAssertEqual(outcome, .cancelled)
                XCTAssertEqual(dispatched, .gone)
                XCTAssertEqual(offers, 0)
            } else {
                XCTAssertEqual(dispatched, .handed)
                XCTAssertEqual(outcome, .tooLate)
                XCTAssertEqual(offers, 1)
            }
        }
    }

    // MARK: the job

    func testTheJobHandsTheOfferToTheCoreAndDeletesTheStaging() async throws {
        let s = setup()
        _ = try await s.coordinator.submit(peer: peerA, files: [file("devis.pdf")], keepSecs: 86_400)

        let dispatched = await s.coordinator.dispatch("draft-1")
        XCTAssertEqual(dispatched, .handed)

        XCTAssertEqual(s.contacts.sentPeers, [peerA])
        XCTAssertEqual(s.contacts.sentKeeps, [Duration.seconds(86_400)] as [Duration?])
        XCTAssertEqual(s.contacts.sentFiles[0].map(\.name), ["devis.pdf"])
        XCTAssertEqual(s.contacts.sentMessages, [OfferMessage.empty], "files alone carry no message")
        XCTAssertTrue(s.staging.dirs.isEmpty)
        XCTAssertNil(s.outcomes.pending, "a success is not published")
        // The core marks the contact as used itself: the job never does.
        XCTAssertTrue(s.contacts.calls.allSatisfy { !$0.hasPrefix("touch") && !$0.hasPrefix("recent") })
    }

    func testNoKeepTimeIsANilSuggestion() async throws {
        let s = setup()
        _ = try await s.coordinator.submit(peer: peerA, files: [file("devis.pdf")], keepSecs: nil)
        _ = await s.coordinator.dispatch("draft-1")
        XCTAssertEqual(s.contacts.sentKeeps, [nil] as [Duration?])
    }

    func testAFailureIsPublishedWithoutAnyNameAndTheStagingIsDeleted() async throws {
        let s = setup()
        _ = try await s.coordinator.submit(peer: peerA, files: [file("devis-confidentiel.pdf")], keepSecs: nil)
        s.contacts.nextFailure = .tooLarge

        let dispatched = await s.coordinator.dispatch("draft-1")
        XCTAssertEqual(dispatched, .failed)

        XCTAssertEqual(s.outcomes.pending, .tooLarge)
        // Only the reason travels: it is an enum, there is no name, no path and no contact in it.
        XCTAssertFalse("\(String(describing: s.outcomes.pending))".contains("devis"))
        XCTAssertTrue(s.staging.dirs.isEmpty)
    }

    func testEveryRefusalOfTheCoreReachesTheFeedAsItsReason() async throws {
        let reasons: [ContactFailure] = [
            .hiddenNotAllowed, .hiddenNotSupported, .filesOnly, .tooLarge, .offerLimit, .inboxFull, .noConfirmedRecipient, .recipientNotCapable, .notAccepted,
        ]
        for (index, reason) in reasons.enumerated() {
            let s = setup()
            _ = try await s.coordinator.submit(peer: peerA, files: [file("a\(index).pdf")], keepSecs: nil)
            s.contacts.nextFailure = reason
            let dispatched = await s.coordinator.dispatch("draft-1")
            XCTAssertEqual(dispatched, .failed)
            XCTAssertEqual(s.outcomes.pending, reason)
        }
    }

    func testAContactThatIsGoneIsToldByItsReason() async throws {
        let s = setup()
        // A manifest whose contact is unknown to the fake: the core answers "contact not found", and that reason is what the feed gets.
        try s.staging.write(draftId: "draft-9", manifest: OfferManifest(peer: "no-such-peer", keepSecs: nil, files: [OfferFile(path: "/x", name: "a.pdf")]))
        let dispatched = await s.coordinator.dispatch("draft-9")
        XCTAssertEqual(dispatched, .failed)
        XCTAssertEqual(s.outcomes.pending, .contactNotFound)
    }

    func testAFailureStaysForTheFeedUntilItHasBeenShown() {
        let outcomes = ContactSendOutcomes()
        outcomes.publish(.inboxFull)
        XCTAssertEqual(outcomes.pending, .inboxFull)
        outcomes.shown()
        XCTAssertNil(outcomes.pending)
        outcomes.publishInterrupted(drafts: 0)
        XCTAssertNil(outcomes.pending, "nothing lost, nothing said")
        outcomes.publishInterrupted(drafts: 2)
        XCTAssertEqual(outcomes.pending, .sendInterrupted)
    }

    func testAJobThatIsStoppedWhileTheCoreHasTheOfferRunsToItsEndAndLeavesNoClearCopy() async throws {
        let s = setup()
        _ = try await s.coordinator.submit(peer: peerA, files: [file("devis.pdf")], keepSecs: nil)
        let gate = FakeGate()
        s.contacts.sendGate = gate

        let running = Task { await s.coordinator.dispatch("draft-1") }
        _ = await eventually(s.contacts.calls.contains { $0.hasPrefix("sendOffer") })
        // The job is stopped (the app goes, a constraint...): the call to the core and the deletion that follows are not interrupted.
        running.cancel()
        await Task.yield()
        XCTAssertEqual(s.staging.read(draftId: "draft-1")?.started, true, "the core is still reading the files")
        gate.open()
        let result = await running.value

        XCTAssertEqual(result, .handed)
        XCTAssertTrue(s.staging.dirs.isEmpty, "the staging is deleted all the same")
        XCTAssertEqual(s.contacts.calls.filter { $0.hasPrefix("sendOffer") }.count, 1)
        // And the job that runs again finds nothing: no second offer.
        let again = await s.coordinator.dispatch("draft-1")
        XCTAssertEqual(again, .gone)
        XCTAssertEqual(s.contacts.calls.filter { $0.hasPrefix("sendOffer") }.count, 1, "one call to the core, not two")
    }

    func testADraftWhoseMarkerIsSetAndWhoseFilesAreStillThereIsNeverHandedOverAgain() async throws {
        let s = setup()
        _ = try await s.coordinator.submit(peer: peerA, files: [file("devis.pdf")], keepSecs: nil)
        // A process that died in the call leaves this: the manifest says started.
        var marked = try XCTUnwrap(s.staging.read(draftId: "draft-1"))
        marked.started = true
        try s.staging.write(draftId: "draft-1", manifest: marked)

        let dispatched = await s.coordinator.dispatch("draft-1")
        XCTAssertEqual(dispatched, .alreadyStarted)
        XCTAssertTrue(s.contacts.calls.allSatisfy { !$0.hasPrefix("sendOffer") })
    }

    func testNothingIsSentWhenTheMarkerCannotBeWritten() async throws {
        let s = setup()
        _ = try await s.coordinator.submit(peer: peerA, files: [file("devis.pdf")], keepSecs: nil)
        s.staging.failWrites = true
        let dispatched = await s.coordinator.dispatch("draft-1")
        XCTAssertEqual(dispatched, .failed)
        XCTAssertEqual(s.outcomes.pending, .unexpected)
        XCTAssertTrue(s.contacts.calls.allSatisfy { !$0.hasPrefix("sendOffer") })
        XCTAssertTrue(s.staging.dirs.isEmpty)
    }

    func testADeviceThatLeftItsSpaceSendsNothingAndKeepsNothing() async throws {
        let s = setup()
        _ = try await s.coordinator.submit(peer: peerA, files: [file("devis.pdf")], keepSecs: nil)
        s.coordinator.discard("draft-1")
        XCTAssertTrue(s.staging.dirs.isEmpty)
        let dispatched = await s.coordinator.dispatch("draft-1")
        XCTAssertEqual(dispatched, .gone)
    }

    func testTheStagedDraftsAreThoseThatWaitForTheJob() async throws {
        let s = setup()
        _ = try await s.coordinator.submit(peer: peerA, files: [file("a.pdf")], keepSecs: nil)
        _ = try await s.coordinator.submit(peer: peerA, files: [file("b.pdf")], keepSecs: nil)
        XCTAssertEqual(s.coordinator.stagedDrafts(), ["draft-1", "draft-2"])
        XCTAssertTrue(s.coordinator.hasStaged)
        // One that was handed over is not waiting any more (a process died in the call).
        var marked = try XCTUnwrap(s.staging.read(draftId: "draft-2"))
        marked.started = true
        try s.staging.write(draftId: "draft-2", manifest: marked)
        XCTAssertEqual(s.coordinator.stagedDrafts(), ["draft-1"])
        _ = await s.coordinator.dispatch("draft-1")
        XCTAssertEqual(s.coordinator.stagedDrafts(), [])
        XCTAssertFalse(s.coordinator.hasStaged)
    }
}
