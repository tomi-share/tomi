import Foundation
import Observation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/send/ContactSendOutcomes.kt.

/// What a send to a contact that could not be handed to the core tells the person, once, when the feed is on screen: the reason, never a
/// name, a file or a path. The last failure only (a burst of failures says one thing), kept until it has been shown.
@MainActor
@Observable
public final class ContactSendOutcomes {
    public private(set) var pending: ContactFailure?

    public init() {}

    public func publish(_ failure: ContactFailure) {
        pending = failure
    }

    /// Files that were queued for a contact and never handed to the core are gone (the start-up purge deleted `drafts` drafts after 24 h):
    /// says so once, as an interrupted upload. Nothing when there were none.
    public func publishInterrupted(drafts: Int) {
        if drafts > 0 { publish(.sendInterrupted) }
    }

    /// The failure that was just collected has been shown: it is not shown again.
    public func shown() {
        pending = nil
    }
}
