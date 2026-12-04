import Foundation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/send/{OfferStaging,FileAttachmentStaging (OFFER_ROOT, purgeAll, wipeOffers)}.kt.

/// The files of an offer, copied to private storage: `skipped` are the files that could not be copied, `unreadable` of them because they
/// could not be read at all (the others were over the limits).
public struct StagedOffer: Sendable {
    public var files: [OfferFile]
    public var skipped: Int
    public var unreadable: Int

    public init(files: [OfferFile], skipped: Int, unreadable: Int = 0) {
        self.files = files
        self.skipped = skipped
        self.unreadable = unreadable
    }
}

public enum OfferStagingError: Error, Equatable {
    /// A draft id that is not a plain name: it reaches nothing.
    case badId
}

/// Where an offer waits for the end of its undo window and for the job that hands it to the core: the files and a manifest
/// (`OfferManifest`), under `offer-staging/<draftId>/`, **in a folder of the app that is not the core's own `files/` tree and holds
/// nothing else**. Nothing of it is kept anywhere but there.
public protocol OfferStaging: Sendable {
    func stage(draftId: String, files: [SharedFile]) async -> StagedOffer
    func write(draftId: String, manifest: OfferManifest) throws
    /// The manifest, or nil when there is none (the draft was undone, purged, or never staged) or it cannot be read.
    func read(draftId: String) -> OfferManifest?
    /// The files and the manifest are deleted. Idempotent.
    func delete(draftId: String)
    /// The drafts that are on disk, whatever their state.
    func draftIds() -> [String]
}

/// `OfferStaging` on a directory. The files chosen on the send screen are already copies inside the app (`PickedFiles`): they are copied
/// again here, so that undoing or restoring the draft never touches an offer that is waiting. Same limits as an attachment: 25 MB a file,
/// 100 MB in all, 20 files.
public struct FileOfferStaging: OfferStaging {
    public static let manifestName = "manifest.json"
    private static let maxName = 120

    public let root: URL

    public init(root: URL) {
        self.root = root
    }

    public func stage(draftId: String, files: [SharedFile]) async -> StagedOffer {
        let root = self.root
        return await Task.detached(priority: .userInitiated) {
            Self.stageNow(root: root, draftId: draftId, files: files)
        }.value
    }

    static func stageNow(root: URL, draftId: String, files: [SharedFile]) -> StagedOffer {
        guard Self.isSafe(draftId), !files.isEmpty else { return StagedOffer(files: [], skipped: files.count, unreadable: 0) }
        let dir = root.appendingPathComponent(draftId, isDirectory: true)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        var staged: [OfferFile] = []
        var skipped = max(files.count - ShareLimits.maxFiles, 0)
        var unreadable = 0
        var total: Int64 = 0
        for (index, file) in files.prefix(ShareLimits.maxFiles).enumerated() {
            if file.size > ShareLimits.maxFileBytes || total + max(file.size, 0) > ShareLimits.maxItemBytes {
                skipped += 1
                continue
            }
            let name = safeName(file.name, index: index)
            let target = dir.appendingPathComponent("\(index)-\(name)")
            do {
                try FileManager.default.copyItem(at: file.url, to: target)
            } catch {
                try? FileManager.default.removeItem(at: target)
                skipped += 1
                unreadable += 1
                continue
            }
            // The real size: a declared one is only a hint.
            let copied = (try? target.resourceValues(forKeys: [.fileSizeKey]).fileSize).map { Int64($0) } ?? file.size
            if copied > ShareLimits.maxFileBytes || total + copied > ShareLimits.maxItemBytes {
                try? FileManager.default.removeItem(at: target)
                skipped += 1
                continue
            }
            total += copied
            staged.append(OfferFile(path: target.path, name: name))
        }
        return StagedOffer(files: staged, skipped: skipped, unreadable: unreadable)
    }

    public func write(draftId: String, manifest: OfferManifest) throws {
        guard Self.isSafe(draftId) else { throw OfferStagingError.badId }
        let dir = root.appendingPathComponent(draftId, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        // Written whole, then moved (`.atomic`): a job that reads it while it is rewritten ("started") never sees half a file.
        try manifest.encode().write(to: dir.appendingPathComponent(Self.manifestName), options: .atomic)
    }

    public func read(draftId: String) -> OfferManifest? {
        guard Self.isSafe(draftId) else { return nil }
        let file = root.appendingPathComponent(draftId, isDirectory: true).appendingPathComponent(Self.manifestName)
        return (try? Data(contentsOf: file)).flatMap(OfferManifest.decode)
    }

    public func delete(draftId: String) {
        guard Self.isSafe(draftId) else { return }
        try? FileManager.default.removeItem(at: root.appendingPathComponent(draftId, isDirectory: true))
    }

    public func draftIds() -> [String] {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: root.path)) ?? []
        return names.filter(Self.isSafe).sorted()
    }

    /// The draft ids are ours (UUIDs): an id that is not a plain name is refused.
    static func isSafe(_ id: String) -> Bool {
        guard (1 ... 64).contains(id.utf8.count) else { return false }
        return id.unicodeScalars.allSatisfy(isSafeScalar)
    }

    private static func isSafeScalar(_ scalar: Unicode.Scalar) -> Bool {
        switch scalar {
        case "a" ... "z", "A" ... "Z", "0" ... "9", "-": return true
        default: return false
        }
    }

    /// The last path component, without control characters or path separators, 120 characters at most.
    static func safeName(_ raw: String, index: Int) -> String {
        let base = raw.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init) ?? ""
        let cleaned = String(base.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) && $0 != ":" })
            .trimmingCharacters(in: .whitespaces)
            .trimmingCharacters(in: CharacterSet(charactersIn: "."))
        return cleaned.isEmpty ? "file-\(index)" : String(cleaned.prefix(maxName))
    }
}

/// The purge of the start-up: what a process that died left in the staging of the offers.
public enum OfferStagingPurge {
    /// How long an offer may wait (the job runs when the network is back): a draft younger than this survives the purge of the start-up,
    /// so that a draft queued before the process died is still sent.
    public static let maxAge: TimeInterval = 24 * 60 * 60

    /// Deletes the clear copies a process that died left in `root` (they are copies of what the user chose, a secret's file never among
    /// them: a hidden item is never sent to a contact):
    /// - a draft whose job already handed it to the core (`started`) goes **whatever its age**: the core has its own copy, and a job that
    ///   stopped there must not leave a clear copy behind (this runs before the container exists, so nothing is still reading it);
    /// - a draft with no readable manifest was never scheduled: it goes;
    /// - a draft that was not handed over yet is kept while it is younger than `maxAge`, because the next start sends it, and goes after.
    /// Returns how many drafts that were NOT handed over were deleted: files the person chose that will not be sent (told once, see
    /// `ContactSendOutcomes.publishInterrupted`).
    @discardableResult
    public static func purgeAll(root: URL, now: Date = Date()) -> Int {
        let staging = FileOfferStaging(root: root)
        var lost = 0
        for name in (try? FileManager.default.contentsOfDirectory(atPath: root.path)) ?? [] {
            let dir = root.appendingPathComponent(name, isDirectory: true)
            let manifest = FileOfferStaging.isSafe(name) ? staging.read(draftId: name) : nil
            let attributes = try? FileManager.default.attributesOfItem(atPath: dir.path)
            let modified = attributes?[.modificationDate] as? Date
            if manifest == nil || manifest?.started == true {
                try? FileManager.default.removeItem(at: dir)
            } else if now.timeIntervalSince(modified ?? now) >= maxAge {
                try? FileManager.default.removeItem(at: dir)
                lost += 1
            }
        }
        return lost
    }

    /// Deletes every staged offer, whatever its age (the device left its space).
    public static func wipe(root: URL) {
        try? FileManager.default.removeItem(at: root)
    }
}
