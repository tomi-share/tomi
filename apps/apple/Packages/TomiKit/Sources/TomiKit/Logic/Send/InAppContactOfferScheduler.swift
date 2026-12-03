import Foundation

/// The job of an offer while the app runs (Android `WorkManagerOfferScheduler` and `ContactOfferWorker`): a task per draft waits out the
/// undo window on the monotonic clock (the same deadline as the banner), waits for the network, then hands the offer to the core
/// (`ContactOfferCoordinator.dispatch`). It does not retry: the core runs the upload to its end and, when the network fails, resumes it at
/// the next sync; a failure that leaves nothing behind is told to the person by the feed (`ContactSendOutcomes`) and the person sends
/// again.
///
/// It is given nothing but a draft id and a deadline. With no network the task ends and keeps the draft (`waitingForNetwork`): `retryNow`
/// (the network came back) starts it again, the next launch resumes it (`resume`), and so does the background task iOS runs for it
/// (`ContactOfferCoordinator.stagedDrafts`).
@MainActor
public final class InAppContactOfferScheduler: ContactOfferScheduling {
    /// Set once the coordinator exists (they refer to each other).
    public var dispatch: (@MainActor (String) async -> OfferDispatch)?
    /// The network is there (`NetworkMonitor`).
    public var isOnline: @MainActor () -> Bool = { true }

    private let monotonicMs: () -> Int64
    private let sleep: (Duration) async throws -> Void
    /// Asks the system to keep the app running for a while; the returned closure ends it.
    private let keepAlive: @MainActor () -> (@MainActor () -> Void)
    private var tasks: [String: (token: UUID, task: Task<Void, Never>)] = [:]
    private var waitingForNetwork: Set<String> = []

    public init(
        monotonicMs: @escaping () -> Int64 = MonotonicClock.nowMs,
        sleep: @escaping (Duration) async throws -> Void = { try await Task.sleep(for: $0) },
        keepAlive: @escaping @MainActor () -> (@MainActor () -> Void) = { {} }
    ) {
        self.monotonicMs = monotonicMs
        self.sleep = sleep
        self.keepAlive = keepAlive
    }

    public func schedule(draftId: String, deadline: UndoDeadline) {
        start(draftId, waitMs: deadline.waitBeforeDispatchMs(monotonicMs()))
    }

    /// Resume after a launch: the window is long over, the job starts at once (never twice for a draft already scheduled).
    public func ensureScheduled(draftId: String) {
        guard tasks[draftId] == nil else { return }
        start(draftId, waitMs: 0)
    }

    public func cancel(draftId: String) {
        tasks.removeValue(forKey: draftId)?.task.cancel()
        waitingForNetwork.remove(draftId)
    }

    /// The device left its space: no offer can be sent any more.
    public func cancelAll() {
        for entry in tasks.values { entry.task.cancel() }
        tasks = [:]
        waitingForNetwork = []
    }

    public func isScheduled(_ draftId: String) -> Bool { tasks[draftId] != nil }

    /// Returns once no job is running (what a background task of iOS waits for before it says it is done).
    public func waitUntilIdle() async {
        while !tasks.isEmpty, !Task.isCancelled {
            try? await Task.sleep(for: .milliseconds(100))
        }
    }

    /// The network (or the app) came back: what waited for it leaves now.
    public func retryNow() {
        for draftId in waitingForNetwork { start(draftId, waitMs: 0) }
    }

    private func start(_ draftId: String, waitMs: Int64) {
        tasks[draftId]?.task.cancel()
        waitingForNetwork.remove(draftId)
        let sleep = self.sleep
        let token = UUID()
        let release = keepAlive()
        let task = Task { [weak self] in
            defer {
                release()
                self?.finished(draftId, token: token)
            }
            do {
                if waitMs > 0 { try await sleep(.milliseconds(waitMs)) }
                try Task.checkCancellation()
                guard let self else { return }
                guard isOnline() else {
                    // No network: the draft stays staged and goes when it is back.
                    waitingForNetwork.insert(draftId)
                    return
                }
                _ = await dispatch?(draftId)
            } catch {
                // Cancelled ("Undo", or replaced by a new schedule): the draft is the coordinator's to delete.
            }
        }
        tasks[draftId] = (token, task)
    }

    private func finished(_ draftId: String, token: UUID) {
        if tasks[draftId]?.token == token { tasks.removeValue(forKey: draftId) }
    }
}
