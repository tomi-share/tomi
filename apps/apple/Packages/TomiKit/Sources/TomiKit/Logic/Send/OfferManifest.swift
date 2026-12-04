import Foundation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/send/OfferManifest.kt.

/// What a staged offer needs to be sent later: who it goes to, the suggested keep time, and the staged files. It sits in `manifest.json`
/// next to the files (`offer-staging/<draftId>/`) and nowhere else. The file names are content (AGENTS.md, golden rule 3), so the
/// description prints only the shape.
///
/// `started`: the offer was handed to the core. It is never handed over twice (the core runs a send to its end even when the caller is
/// stopped, so a second call would make a second offer).
public struct OfferManifest: Equatable, Sendable {
    /// The space id of the contact: an identifier, not a name.
    public var peer: String
    /// The sender's suggestion to keep the files, in seconds (1 to 2 592 000); nil for none.
    public var keepSecs: Int64?
    public var files: [OfferFile]
    public var started: Bool

    public init(peer: String, keepSecs: Int64?, files: [OfferFile], started: Bool = false) {
        self.peer = peer
        self.keepSecs = keepSecs
        self.files = files
        self.started = started
    }

    private struct Stored: Codable {
        struct StoredFile: Codable {
            var path: String
            var name: String
        }

        var peer: String
        var keepSecs: Int64?
        var started: Bool?
        var files: [StoredFile]
    }

    /// The manifest as the bytes that `FileOfferStaging` seals into `manifest.sealed`.
    public func encode() -> Data {
        let stored = Stored(peer: peer, keepSecs: keepSecs, started: started, files: files.map { .init(path: $0.path, name: $0.name) })
        // A value of this shape always encodes.
        return (try? JSONEncoder().encode(stored)) ?? Data()
    }

    /// The manifest written by `encode`, or nil for anything else (a damaged file is not an offer).
    public static func decode(_ data: Data) -> OfferManifest? {
        guard let stored = try? JSONDecoder().decode(Stored.self, from: data) else { return nil }
        return OfferManifest(
            peer: stored.peer, keepSecs: stored.keepSecs, files: stored.files.map { OfferFile(path: $0.path, name: $0.name) },
            started: stored.started == true
        )
    }
}

extension OfferManifest: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String { "OfferManifest(files=\(files.count), started=\(started), <redacted>)" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { Mirror(self, children: [], displayStyle: .struct) }
}
