import Foundation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/send/{ContactOfferCoordinator,ContactOfferWorker}.kt.
//
// Deviation from Android: there is no WorkManager on Apple. The job that hands a staged offer to the core is `InAppContactOfferScheduler` (a
// task per draft that waits out the undo window on the monotonic clock and for the network, while the app runs), resumed at every launch
// (`resume` of the app container) and, with the app closed, by the `BGProcessingTask` the app already schedules for what waits to be sent
// (`BackgroundWork`, `AppContainer.runInBackground`). All of them call `ContactOfferCoordinator.dispatch`, which is idempotent.

/// Schedules and cancels the job that hands a staged offer to the core.
@MainActor
public protocol ContactOfferScheduling: AnyObject {
    /// Replaces any pending job for `draftId`. The job must not hand the offer over before `deadline` (it waits for the remaining time
    /// itself) and runs once the network is available. It is given nothing but the id and the deadline: the rest is in the staging.
    func schedule(draftId: String, deadline: UndoDeadline)
    func cancel(draftId: String)
}

/// What the screen keeps to offer "Undo" after a send to a contact.
public struct ContactSubmission: Sendable, Hashable, CustomStringConvertible {
    public let id: String
    public let fileCount: Int
    /// End of the undo window; the banner and the job share it.
    public let deadline: UndoDeadline

    public init(id: String, fileCount: Int, deadline: UndoDeadline) {
        self.id = id
        self.fileCount = fileCount
        self.deadline = deadline
    }

    public var description: String { "ContactSubmission(id=\(id), fileCount=\(fileCount))" }
}

/// What the job did with a staged offer.
public enum OfferDispatch: Sendable, Hashable {
    /// The core took it: the offer is in the list of the sent offers (or its failure is published).
    case handed
    /// The core refused it (`ContactSendOutcomes` says why), or could not be called.
    case failed
    /// There is nothing staged under this id: it was undone or purged. Nothing happens, and nothing is told.
    case gone
    /// The offer was already handed to the core (a job that runs again): never twice.
    case alreadyStarted
}

/// What "Undo" did to a send to a contact.
public enum ContactCancelOutcome: Sendable, Hashable {
    /// Nothing was handed to the core: the staging is deleted and the draft can be edited again.
    case cancelled
    /// The offer is the core's: the person takes it back with "Withdraw" on its card.
    case tooLate
}

/// Sending files, a message or both to a contact from the send screen: stage the files and the message, then let a job hand them to the core after the undo window. The core
/// does the work (consent, limits, encryption, upload, resume); this keeps the files until it has read them.
///
/// - The checks here (`precheck`) are HINTS to say "too large" before copying anything. The core enforces the same limits, those of the
///   message included.
/// - Hidden content goes along as such (`OfferManifest.secret`) up to the core, which sends it hidden or not at all. The screen asked
///   first: a confirmation with the name of the contact, then a fresh authentication. It waits sealed, like everything staged here.
/// - **All or nothing**: an offer is what the person chose; a file that cannot be copied stops it, none is dropped quietly.
/// - The staging is `offer-staging/<draftId>/` with a manifest (`OfferManifest`); nothing is kept anywhere else.
/// - Undo before the deadline stops the job and deletes the staging. After it the offer is the core's: the person withdraws it from its
///   card.
/// - The core marks the contact as used itself (`ContactsCore.sendOffer`): nothing here touches "recent".
///
/// Undo and the job both check and then act on the manifest (`started`). They run on the main actor with **no suspension point between
/// the check and the act**, so exactly one of them wins.
@MainActor
public final class ContactOfferCoordinator {
    /// Files an offer carries (spec/contacts-v1.md 6.1). The screens send at most 20: this is the core's own limit.
    public static let maxFiles = 32

    private let contacts: any ContactsCore
    private let scheduler: any ContactOfferScheduling
    private let staging: any OfferStaging
    private let outcomes: ContactSendOutcomes
    private let monotonicMs: () -> Int64
    private let newId: () -> String

    public init(
        contacts: any ContactsCore,
        scheduler: any ContactOfferScheduling,
        staging: any OfferStaging,
        outcomes: ContactSendOutcomes,
        monotonicMs: @escaping () -> Int64 = MonotonicClock.nowMs,
        newId: @escaping () -> String = { UUID().uuidString.lowercased() }
    ) {
        self.contacts = contacts
        self.scheduler = scheduler
        self.staging = staging
        self.outcomes = outcomes
        self.monotonicMs = monotonicMs
        self.newId = newId
    }

    /// A hint: `ContactFailure.tooLarge` when `files` are more than 32, one of them is declared above 25 MiB or together above 100 MiB.
    /// A size that is not known (negative) is not guessed; the staging and the core check the real bytes. The message has the limit of an
    /// item (1 MiB in all), which the core enforces, as for the person's own devices.
    public static func precheck(_ files: [SharedFile]) -> ContactFailure? {
        if files.count > maxFiles { return .tooLarge }
        var total: Int64 = 0
        for file in files where file.size >= 0 {
            if file.size > ShareLimits.maxOfferFileBytes { return .tooLarge }
            total += file.size
            if total > ShareLimits.maxItemBytes { return .tooLarge }
        }
        return nil
    }

    /// Stages `files` and `message` for `peer` and schedules the job. `keepSecs` is the suggested keep time (`ExpiryPolicy.keepSecs`).
    /// `secret`: whether the content is hidden, as the screen knows it: it is then sent hidden.
    /// A `ContactFailure` (`.tooLarge`, `.fileInvalid`: no file and no message) says why nothing was staged; anything else is an I/O
    /// failure. **Nothing stays behind when it throws.**
    public func submit(
        peer: String, files: [SharedFile], keepSecs: Int64?, undoWindowMs: Int64 = 3_000, message: OfferMessage = .empty, secret: Bool
    ) async throws -> ContactSubmission {
        if let failure = Self.precheck(files) { throw failure }
        let id = newId()
        do {
            let staged = await staging.stage(draftId: id, files: files)
            // A file that could not be copied is never dropped quietly: an offer is what the person chose, all of it or nothing. One that
            // cannot be read is not "too large": the message says so.
            if staged.skipped > 0 { throw staged.skipped > staged.unreadable ? ContactFailure.tooLarge : ContactFailure.fileInvalid }
            if staged.files.isEmpty && message.isEmpty { throw ContactFailure.fileInvalid }
            try Task.checkCancellation()
            try staging.write(
                draftId: id,
                manifest: OfferManifest(peer: peer, keepSecs: keepSecs, files: staged.files, message: message, secret: secret)
            )
            let deadline = UndoDeadline.startingAt(monotonicMs(), windowMs: undoWindowMs)
            scheduler.schedule(draftId: id, deadline: deadline)
            return ContactSubmission(id: id, fileCount: staged.files.count, deadline: deadline)
        } catch {
            staging.delete(draftId: id)
            throw error
        }
    }

    /// Undo. Before the deadline nothing was handed to the core: the job is stopped and the staging deleted. After it the offer belongs to
    /// the core (`.tooLate`), and the person takes it back with "Withdraw" on its card. The deadline is not the whole answer: a job that
    /// runs at the very edge may already have marked the offer as handed over (`OfferManifest.started`), and then it is too late whatever
    /// the clock says.
    public func cancel(_ submission: ContactSubmission) -> ContactCancelOutcome {
        if submission.deadline.isOver(monotonicMs()) { return .tooLate }
        // Check, then act, with nothing suspended in between: `dispatch` does the same on its side.
        // No manifest: the job already handed the offer over (and deleted its staging), or it was cancelled before. Either way there is
        // nothing left to take back here, and "cancelled" would be a lie.
        guard let manifest = staging.read(draftId: submission.id), !manifest.started else { return .tooLate }
        scheduler.cancel(draftId: submission.id)
        staging.delete(draftId: submission.id)
        return .cancelled
    }

    /// What the job does once the undo window is over: reads the manifest and hands the offer to the core. A failure is published
    /// (`ContactSendOutcomes`) and the staging is deleted, whatever the outcome.
    ///
    /// Once the offer is marked as handed over, all of it **runs to its end even when the caller is cancelled** (it is its own task): the
    /// core already runs a send that was handed to it, so stopping here would only leave the clear copies of the files behind. A job that
    /// runs again finds nothing (`.gone`), or the marker (`.alreadyStarted`) if the process died in between; the purge of the next start
    /// deletes such a draft whatever its age (`OfferStagingPurge`).
    public func dispatch(_ draftId: String) async -> OfferDispatch {
        guard let manifest = staging.read(draftId: draftId) else { return .gone }
        if manifest.started { return .alreadyStarted }
        // Before the call, so that a job run again never sends a second offer (and Undo, in `cancel`, sees that it is too late).
        var marked = manifest
        marked.started = true
        do {
            try staging.write(draftId: draftId, manifest: marked)
        } catch {
            // The marker cannot be written: nothing is sent (it could not be told apart from a second run), and the person is told.
            outcomes.publish(.unexpected)
            staging.delete(draftId: draftId)
            return .failed
        }
        // Its own task: not cancelled with the caller, and awaiting it is not interrupted by the caller's cancellation either.
        return await Task { await self.hand(manifest, draftId) }.value
    }

    private func hand(_ manifest: OfferManifest, _ draftId: String) async -> OfferDispatch {
        var outcome = OfferDispatch.handed
        do {
            // The files wait sealed: they are opened for the core only now, and go with the staging right after (the `delete` below).
            let clear = try staging.open(draftId: draftId, files: manifest.files)
            _ = try await contacts.sendOffer(
                peer: manifest.peer, files: clear, keep: manifest.keepSecs.map { .seconds($0) }, message: manifest.message,
                secret: manifest.secret
            )
        } catch let failure as ContactFailure {
            outcomes.publish(failure)
            outcome = .failed
        } catch {
            outcomes.publish(.unexpected)
            outcome = .failed
        }
        staging.delete(draftId: draftId)
        return outcome
    }

    /// The staging of `draftId` is deleted (the device left its space before the job ran). Idempotent.
    public func discard(_ draftId: String) {
        staging.delete(draftId: draftId)
    }

    /// The drafts that wait for the job: staged, with a readable manifest, not handed over yet.
    public func stagedDrafts() -> [String] {
        staging.draftIds().filter { staging.read(draftId: $0)?.started == false }
    }

    /// Something waits to be handed to the core (the app asks iOS for a background task for it).
    public var hasStaged: Bool { !stagedDrafts().isEmpty }
}
