import Foundation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/ui/contacts/RequestLogic.kt: the rules of the Requests screen, with no UI in them.
// Where Kotlin returns a string resource, Swift returns the key of `Localizable.xcstrings` (the same names).

/// What a request must tell the person before they can consent. Each one is on the card of an open request and cannot be dismissed or
/// skipped: the card with the buttons is the card with the warnings (spec/contacts-v1.md 7.2, docs/contacts-direct-sharing.md 13.6).
public enum RequestWarning: Sendable, Hashable {
    /// The core could not attribute the request to a contact (it was judged before its signature verified).
    case unknownSender
    /// Signed by a device of the contact that nobody confirmed yet.
    case newDevice
    /// At least one file is a program or a script (`ExecutableNames`).
    case executable
}

/// How an answered request reads in the "Answered" section.
public enum AnsweredLine: Sendable, Hashable, CaseIterable {
    case accepted, refused, expired
    /// Refused by this device without asking, for a reason that could not be verified: one line for all of them, the reason is not shown.
    case rejectedUnverified
    /// The offer carried a hidden item, which is never received.
    case rejectedHiddenContent
}

public enum RequestLogic {
    /// The limits the footer states: what the relay keeps for one contact, and how long an unanswered offer lives (spec/contacts-v1.md 6.1).
    public static let maxPendingPerContact = 5
    public static let offerLifetimeDays = 7

    /// The stable code the core gives a refusal because the offer carried a hidden item.
    public static let reasonHiddenContent = "offer_secret_refused"

    /// Newest first, whatever order the core gave (a request that came later sorts first; equal times keep the core's order).
    public static func newestFirst(_ requests: [ContactRequest]) -> [ContactRequest] {
        requests.enumerated()
            .sorted { a, b in a.element.receivedAt != b.element.receivedAt ? a.element.receivedAt > b.element.receivedAt : a.offset < b.offset }
            .map(\.element)
    }

    /// A request that still waits for an answer, or whose files this device is importing.
    public static func isOpen(_ request: ContactRequest) -> Bool {
        request.status == .pending || request.status == .accepting
    }

    /// The open requests, newest first.
    public static func open(_ requests: [ContactRequest]) -> [ContactRequest] { newestFirst(requests).filter(isOpen) }

    /// The answered ones (accepted, refused, refused without asking, expired), newest first.
    public static func answered(_ requests: [ContactRequest]) -> [ContactRequest] { newestFirst(requests).filter { !isOpen($0) } }

    /// What the counters (the title, the contacts row, the banner of the feed, the notification) count: requests that wait for an answer.
    public static func pendingCount(_ requests: [ContactRequest]) -> Int { requests.filter { $0.status == .pending }.count }

    /// How many requests the banner of the feed announces: none while the relay does not offer contacts (never in the demo).
    public static func bannerCount(available: Bool, requests: [ContactRequest]) -> Int {
        available ? pendingCount(requests) : 0
    }

    /// The card that is expanded: the one the person opened if it is still open, else the first pending request (the newest), else the
    /// first open one. The others are collapsed, and only an expanded card has the buttons.
    public static func expandedId(_ open: [ContactRequest], chosen: String?) -> String? {
        if let chosen, open.contains(where: { $0.offerId == chosen }) { return chosen }
        return open.first { $0.status == .pending }?.offerId ?? open.first?.offerId
    }

    /// The warnings of `request`, in the order they are shown. Computed from what the core says, never from what the person did.
    public static func warnings(_ request: ContactRequest) -> [RequestWarning] {
        var out: [RequestWarning] = []
        if request.from == nil { out.append(.unknownSender) }
        if request.from?.fromNewDevice == true { out.append(.newDevice) }
        if request.preview?.files.contains(where: { ExecutableNames.isExecutable($0.name) }) == true { out.append(.executable) }
        return out
    }

    /// Whether a file name is shown with the "program" mark.
    public static func isProgram(_ name: String) -> Bool { ExecutableNames.isExecutable(name) }

    /// Whether the accepted copies get the sender's suggested keep time. Only when the person ticked the box AND the sender suggested one:
    /// the box is not shown otherwise, and a stale tick must never turn into an expiry. The default is no expiry.
    public static func keepApplies(_ request: ContactRequest, ticked: Bool) -> Bool {
        ticked && request.preview?.keepSuggestion != nil
    }

    /// Accept is off while this device is importing (status `accepting`) or a call of this screen is running, while another device of the
    /// person is accepting it, while the link with the contact is suspended (nothing is accepted from a suspended contact), and for a
    /// request that could not be attributed to a contact (spec/contacts-v1.md 7.3: nothing unattributed is imported: a safety net, the core
    /// refuses such a request already).
    public static func canAccept(_ request: ContactRequest, contactSuspended: Bool, working: Bool) -> Bool {
        request.status == .pending && request.from != nil && !request.handledElsewhere && !contactSuspended && !working
    }

    /// Refuse stays possible while another device is accepting; it is not once this device holds the claim, or while a call runs.
    public static func canRefuse(_ request: ContactRequest, working: Bool) -> Bool {
        request.status == .pending && !working
    }

    /// Block needs a contact: a request that could not be attributed has none to block.
    public static func canBlock(_ request: ContactRequest, working: Bool) -> Bool {
        canRefuse(request, working: working) && request.from != nil
    }

    /// The line of an answered request. A request this device refused without asking has several stable reasons, all of which read "could
    /// not be verified" (the sender, the relay or this device's clock may be at fault: nothing to act on), except the hidden item. A local
    /// refusal with no reason is what a removed or blocked contact leaves behind: it reads as a refusal.
    public static func answeredLine(_ request: ContactRequest) -> AnsweredLine {
        switch request.status {
        case .accepted:
            return .accepted
        case .refused:
            return .refused
        case .expired:
            return .expired
        case .rejected:
            if request.reason == reasonHiddenContent { return .rejectedHiddenContent }
            return request.reason == nil ? .refused : .rejectedUnverified
        case .pending, .accepting:
            // Not an answer: an open request is never listed as answered. A harmless reading if it ever is.
            return .refused
        }
    }

    public static func answeredLabel(_ line: AnsweredLine) -> String {
        switch line {
        case .accepted: "requests_status_accepted"
        case .refused: "requests_status_refused"
        case .expired: "requests_status_expired"
        case .rejectedUnverified: "requests_rejected"
        case .rejectedHiddenContent: "requests_rejected_hidden"
        }
    }

    /// What the person is told when a call of the screen does not go through. It is the recipient's point of view, unlike
    /// `ContactMessages` (the sender's): an offer that ended reads "already over", and a request another device is accepting says so,
    /// instead of "can't be withdrawn". Nothing here names a contact or a file.
    public static func failureMessage(_ failure: ContactFailure) -> String {
        switch failure {
        case .claimed: "requests_error_claimed"
        case .offerExpired, .closed, .offerNotFound, .notAccepted: "contacts_error_offer_over"
        default: ContactMessages.key(of: failure)
        }
    }

    public static func failureMessage(_ error: Error) -> String {
        if let failure = error as? ContactFailure { return failureMessage(failure) }
        return ContactMessages.key(of: error)
    }
}
