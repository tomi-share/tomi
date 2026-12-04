import Foundation

// In the package, not in a test target, like `FakeContactsCore`: the tests of `TomiKit` and the ones of the app both need them.

/// The staging of an offer in memory: the files "copied" are records, the manifest is the real bytes of `manifest.json`. Port of Android's
/// `MemoryOfferStaging`.
public final class MemoryOfferStaging: OfferStaging, @unchecked Sendable {
    private let lock = NSLock()
    private var storage: [String: [String: Data]] = [:]

    /// The first files that are not copied (unreadable, or over the limits), as the real staging skips them.
    public var skip = 0
    /// How many of the skipped files could not be read at all (the others were over the limits).
    public var unreadable = 0
    public var failWrites = false
    public private(set) var stageCalls = 0

    public init() {}

    /// What is staged, per draft: the files and the manifest.
    public var dirs: [String: [String: Data]] { lock.withLock { storage } }

    public func stage(draftId: String, files: [SharedFile]) async -> StagedOffer {
        lock.withLock {
            stageCalls += 1
            var dir = storage[draftId] ?? [:]
            let staged = files.dropFirst(skip).enumerated().map { index, file -> OfferFile in
                let path = "/offer-staging/\(draftId)/\(index)-\(file.name)"
                dir[path] = Data("bytes".utf8)
                return OfferFile(path: path, name: file.name)
            }
            storage[draftId] = dir
            return StagedOffer(files: staged, skipped: min(skip, files.count), unreadable: min(unreadable, skip))
        }
    }

    public func write(draftId: String, manifest: OfferManifest) throws {
        try lock.withLock {
            if failWrites { throw CocoaError(.fileWriteOutOfSpace) }
            var dir = storage[draftId] ?? [:]
            dir["manifest.json"] = manifest.encode()
            storage[draftId] = dir
        }
    }

    public func read(draftId: String) -> OfferManifest? {
        lock.withLock { storage[draftId]?["manifest.json"].flatMap(OfferManifest.decode) }
    }

    /// The files as they are: the fake keeps nothing to open.
    public func open(draftId: String, files: [OfferFile]) throws -> [OfferFile] { files }

    public func delete(draftId: String) {
        lock.withLock { _ = storage.removeValue(forKey: draftId) }
    }

    public func draftIds() -> [String] {
        lock.withLock { storage.keys.sorted() }
    }
}

/// What the job of an offer was asked to do.
@MainActor
public final class RecordingOfferScheduler: ContactOfferScheduling {
    public private(set) var scheduled: [(String, UndoDeadline)] = []
    public private(set) var cancelled: [String] = []

    public init() {}

    public func schedule(draftId: String, deadline: UndoDeadline) { scheduled.append((draftId, deadline)) }
    public func cancel(draftId: String) { cancelled.append(draftId) }
}
