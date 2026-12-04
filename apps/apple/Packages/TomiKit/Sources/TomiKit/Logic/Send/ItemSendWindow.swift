import Foundation

/// The undo window of "Send to a contact" from the menu of a card (Android `FeedViewModel.sendItemToContact` / `undoItemSend`).
///
/// A tap does not send: it starts a window of `window` (the same 3 s as a send from the compose screen), the banner offers "Undo",
/// and the send runs when the window is over. Only one send waits at a time: a second tap while one waits does nothing, so that a
/// double tap never offers the files twice. Undo and the end of the window are both on the main actor, one after the other: exactly
/// one of them wins. Nothing is staged and nothing is written while the window runs (the files are the item's own, in the core), so
/// a process that dies inside it simply never sends.
@MainActor
public final class ItemSendWindow {
    public static let window: Duration = .seconds(3)

    private final class Entry {
        var task: Task<Void, Never>?
        var left = false
    }

    private let sleep: @MainActor (Duration) async throws -> Void
    private var entry: Entry?

    public init(sleep: @escaping @MainActor (Duration) async throws -> Void = { try await Task.sleep(for: $0) }) {
        self.sleep = sleep
    }

    /// A send waits for the end of its window.
    public var isWaiting: Bool { entry != nil }

    /// Starts the window and runs `send` when it is over, unless `undo()` came first. False, and nothing started, when a send already waits.
    @discardableResult
    public func start(send: @escaping @MainActor () async -> Void) -> Bool {
        guard entry == nil else { return false }
        let mine = Entry()
        entry = mine
        mine.task = Task { [weak self] in
            do {
                try await self?.sleep(Self.window)
            } catch {
                self?.finish(mine)
                return
            }
            guard let self, !Task.isCancelled, self.entry === mine else { return }
            // From here on Undo is too late.
            mine.left = true
            await send()
            self.finish(mine)
        }
        return true
    }

    /// "Undo": true when the send was stopped, false when nothing waits or it already left.
    @discardableResult
    public func undo() -> Bool {
        guard let mine = entry, !mine.left else { return false }
        mine.task?.cancel()
        entry = nil
        return true
    }

    private func finish(_ mine: Entry) {
        if entry === mine { entry = nil }
    }
}
