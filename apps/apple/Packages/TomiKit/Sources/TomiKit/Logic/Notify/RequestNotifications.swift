import Foundation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/notify/{RequestNotificationContent,RequestNotifier}.kt: when the generic
// "New request" notification is posted and taken down, and what it is made of. Posting it is the app's (`IncomingNotifications`).

/// Everything a "New request" notification is made of, with no UIKit type in it so that a test can pin it down.
///
/// It is generic on purpose (spec/contacts-v1.md 7.2, docs/contacts-direct-sharing.md 13.6): the title and the text are fixed keys of the
/// catalog, and the notification is built from nothing else. It never names the contact, a file, a size or a count, on the lock screen or
/// off it, and it never carries an Accept action (nor any other: `actionButtons` is zero, and a request is answered on the Requests
/// screen, where the warnings are, never from the lock screen). The person opens Tomi to see who asks for what.
public enum RequestNotificationContent {
    public static let titleKey = "notif_request_title"
    public static let textKey = "notif_request_text"
    /// What the lock screen shows: the same two lines, never more than the unlocked notification.
    public static let publicTitleKey = titleKey
    public static let publicTextKey = textKey
    /// The buttons of the notification. None: no "Accept", and no "Refuse" either (that answer is the Requests screen's).
    public static let actionButtons = 0
    /// One notification for all the requests: the next one replaces it instead of stacking (it never says how many).
    public static let identifier = "eu.shaffe.tomi.request"
    /// The system groups it apart from the items.
    public static let thread = "requests"
    /// The `userInfo` key of the notification: a tap opens the Requests screen, an internal route, never a link.
    public static let opensRequestsKey = "opensRequests"
    /// The text key of the alert that the relay asks APNs for when a contact's offer arrives (`ios_push_request_body`): a tap on that
    /// alert, which carries nothing, is recognised by its fixed text.
    public static let pushAlertBodyKey = "ios_push_request_body"
}

/// Turns "a contact's offer became a request that waits for an answer" into the generic "New request" notification, unless the app is on
/// screen. Like `IncomingNotifierState`, it follows what the core already holds (the same state is updated by the sync that a push wake-up
/// starts), and hands the notification nothing of a request: it only says whether to post it or take it down.
///
/// It posts at most once per reading, and takes the notification down when no request is pending any more (the app coming on screen takes
/// it down too: the person is looking, the Requests screen and the banner of the feed say it better).
public struct RequestNotifierState: Sendable {
    private var known: Set<String>?
    private var wasAvailable: Bool?

    public init() {}

    public struct Update: Equatable, Sendable {
        /// Post the notification.
        public var announce = false
        /// Take it down.
        public var cancel = false

        public init(announce: Bool = false, cancel: Bool = false) {
            self.announce = announce
            self.cancel = cancel
        }
    }

    /// A reading of the requests. The first one is the existing history: it must not notify. `enabled` is false in the demo (no relay, so
    /// no request): nothing is posted there.
    public mutating func update(requests: [ContactRequest], available: Bool, appVisible: Bool, enabled: Bool = true) -> Update {
        var update = Update()
        let previous = known
        known = Set(requests.map(\.offerId))
        // The feature turning on (a relay that offers contacts, or the first session that told so) lists what was already held: a new
        // baseline, not news.
        let turnedOn = wasAvailable == false && available
        wasAvailable = available
        let pending = requests.filter { $0.status == .pending }
        // Nothing waits for an answer any more (answered here or on another device, expired, the contact removed): take it down.
        if pending.isEmpty { update.cancel = true }
        guard let previous else { return update }
        // A request that was not there at the last reading and waits for an answer. One that was already known is not news, whatever its
        // state became (a re-read of the same list posts nothing).
        let fresh = pending.contains { !previous.contains($0.offerId) }
        if fresh, !turnedOn, !appVisible, enabled { update.announce = true }
        return update
    }

    /// What a sync reported, right after `update` read the requests the sync brought (`update` is that reading). The state already carries
    /// the same news while it is followed; this covers a sync that a push wake-up started in a process that had no earlier reading (and
    /// costs nothing otherwise: the notification is one fixed identifier, replaced, never stacked). The count is only a hint: the requests
    /// are read again, and nothing is posted unless one is pending (it may have been answered on another device since), nor when this
    /// very reading already announced.
    public func synced(_ report: SyncReport, after update: Update, requests: [ContactRequest], appVisible: Bool, enabled: Bool = true) -> Bool {
        guard report.newRequests > 0, !update.announce, !appVisible, enabled else { return false }
        return requests.contains { $0.status == .pending }
    }

    /// The device left its space: nothing is tracked any more.
    public mutating func reset() {
        known = nil
        wasAvailable = nil
    }
}
