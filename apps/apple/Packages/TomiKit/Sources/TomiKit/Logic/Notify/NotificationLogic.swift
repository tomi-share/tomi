import Foundation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/notify/NotificationLogic.kt.

/// What a tap on a notification does,.
public enum NotificationTapAction: Sendable, Hashable, CaseIterable {
    /// Link: open in the browser.
    case openLink
    /// Short plain text: copy it.
    case copyText
    /// Long or rich text: open the card.
    case openCard
    /// Image: open the preview (card with the large thumbnail).
    case previewImage
    /// Other file: open with the default app.
    case openFile
    /// Secret: biometric prompt, then copy.
    case authenticateAndCopy

    public static let shortTextMaxChars = 140

    public static func forItem(_ item: TomiItem) -> NotificationTapAction {
        // An "after first read" item that is not hidden: a copy, an open or a share would consume it (delete it everywhere)
        // without the person having seen it. The card is where it is read, and reading it there is what consumes it.
        if item.kind != .secret && IncomingNotificationContent.isConcealed(item) { return .openCard }
        switch item.kind {
        // A hidden item that holds only files has nothing to copy: the prompt would be answered for nothing. Its card is
        // where its files are shown.
        case .secret: return item.text != nil || item.url != nil ? .authenticateAndCopy : .openCard
        case .image: return .previewImage
        // A code file is read in Tomi's own code screen, not handed to another app: open the card.
        case .file: return item.attachments.contains(where: CodeFiles.isCodeFile) ? .openCard : .openFile
        // Only http(s), like the tap on the card: another scheme (shortcuts:, facetime:...) from a paired device is not launched.
        case .link: return item.url.map(LinkExtractor.isValidHTTPURL) == true ? .openLink : .openCard
        case .richText, .unreadable: return .openCard
        case .text:
            let plain = item.text?.plain ?? ""
            // Scalars, not Characters: "\r\n" is a single Character that is not "\n".
            // UTF-16 length, like Kotlin (an emoji or a combining mark is not "short" for free).
            return plain.utf16.count <= shortTextMaxChars && !plain.unicodeScalars.contains("\n") ? .copyText : .openCard
        }
    }
}

/// Groups notifications arriving less than `windowMs` apart. Feed it every new item; it tells whether the
/// notification should be a single one or a summary, and which item ids the summary replaces.
public final class NotificationBatcher: @unchecked Sendable {
    public static let defaultWindowMs: Int64 = 10_000

    public enum Decision: Hashable, Sendable {
        case single
        case summary(itemIds: [String])
    }

    private let windowMs: Int64
    private let lock = NSLock()
    private var lastArrivalMs: Int64?
    private var batch = [String]()

    public init(windowMs: Int64 = NotificationBatcher.defaultWindowMs) {
        self.windowMs = windowMs
    }

    public func onArrival(itemId: String, nowMs: Int64) -> Decision {
        lock.withLock {
            if let last = lastArrivalMs {
                if nowMs - last >= windowMs { batch.removeAll() }
            } else {
                batch.removeAll()
            }
            batch.append(itemId)
            lastArrivalMs = nowMs
            return batch.count == 1 ? .single : .summary(itemIds: batch)
        }
    }
}

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/notify/{IncomingNotifier,IncomingNotifications}.kt (what to
// notify and what a notification says; posting it is the app's).

/// Turns "a new unread item arrived from another device" into notifications to show, unless the app is on screen, and
/// tells which notifications to take down: items read (here or elsewhere), deleted, expired (the core drops them from
/// the list) or archived (put away: nothing to announce any more; Windows `notify::remove`, Android keeps it). The
/// first reading is the existing history: it notifies nothing.
public struct IncomingNotifierState: Sendable {
    private var known: Set<String>?
    private var notified: Set<String> = []

    public init() {}

    public struct Update: Equatable, Sendable {
        /// Oldest first.
        public var show: [TomiItem] = []
        public var cancel: [String] = []
    }

    /// `importing`: the history imported right after the pairing is arriving (`PairingGrace`); it is not news.
    public mutating func update(items: [TomiItem], localDeviceId: String?, appVisible: Bool, importing: Bool = false) -> Update {
        var update = Update()
        let previous = known
        known = Set(items.map(\.id))
        // What a notification may still announce: there, not read, not put away.
        let unread = Set(items.filter { !$0.read && !$0.archived }.map(\.id))
        for id in notified.subtracting(unread).sorted() {
            update.cancel.append(id)
            notified.remove(id)
        }
        guard let previous, !importing else { return update }
        let outgoing = { (item: TomiItem) in localDeviceId.map(item.isOutgoing(localDeviceId:)) ?? false }
        let fresh = items.filter { !previous.contains($0.id) && !outgoing($0) && !$0.read && !$0.archived }
        guard !fresh.isEmpty, !appVisible else { return update }
        for item in fresh.reversed() {
            notified.insert(item.id)
            update.show.append(item)
        }
        return update
    }

    /// The device left its space: nothing is tracked any more.
    public mutating func reset() {
        known = nil
        notified = []
    }
}

/// Tells when another device joined the space while the app is not on screen ("Nouvel appareil"): a device that was
/// not in the list at the previous reading. A device that joins is always one the user added on purpose, so this is the
/// alert for the day it is not. Like `IncomingNotifierState`, the first reading is the reference and notifies nothing.
public struct NewDeviceNotifierState: Sendable {
    private var known: Set<String>?

    public init() {}

    /// The devices to announce, in the order of `devices`. `importing`: this device has just joined (`PairingGrace`), the
    /// whole list is new to it, not news. A list without this device is not read yet (the core has not listed the
    /// devices): not taken as a reference.
    public mutating func update(devices: [Device], appVisible: Bool, importing: Bool = false) -> [Device] {
        guard devices.contains(where: \.isThisDevice) else { return [] }
        // Only a device whose certificate the space accepted counts: the relay alone can list one that nobody added, and an
        // alert about it would be a false alarm. It is announced if it becomes verified later.
        let verified = devices.filter(\.isVerified)
        let previous = known
        // A device already known that is listed unverified for a moment (the relay can send a certificate that proves
        // nothing) stays known: it does not come back as a newcomer when it is verified again.
        known = Set(verified.map(\.id)).union(devices.map(\.id).filter { previous?.contains($0) == true })
        guard let previous, !importing, !appVisible else { return [] }
        return verified.filter { !$0.isThisDevice && !previous.contains($0.id) }
    }

    /// The device left its space: nothing is tracked any more.
    public mutating func reset() {
        known = nil
    }
}

/// The history a device imports right after it joined a space (the user said yes at pairing) arrives as a burst of
/// items that are not news (Android `PairingGrace`). Tells, for each change of the feed, whether the device is still
/// within `grace` of the moment it became paired while the app was running; those items are not notified. A device
/// that was already paired when the app started never has a grace period.
public struct PairingGrace: Sendable {
    /// Long enough for an import over a slow network, short enough that a real item sent minutes later still notifies.
    public static let defaultGrace: TimeInterval = 2 * 60

    private let grace: TimeInterval
    private var wasPaired: Bool?
    private var until = Date.distantPast
    private var active = false

    public init(grace: TimeInterval = PairingGrace.defaultGrace) {
        self.grace = grace
    }

    public mutating func isImporting(paired: Bool, now: Date = Date()) -> Bool {
        let before = wasPaired
        wasPaired = paired
        if before == false && paired {
            active = true
            until = now.addingTimeInterval(grace)
        }
        if !paired { active = false }
        if active && now >= until { active = false }
        return active
    }
}

/// What the notification of a received item says. Hard rule: nothing of a concealed item's content (`isConcealed`), and
/// since iOS cannot keep one notification off the lock screen (Android `VISIBILITY_SECRET`), a concealed item gets the
/// generic public title, without even the device name, and no button.
public struct IncomingNotificationContent: Equatable, Sendable {
    /// The group of the notification (Android channels): links, text, files, secrets.
    public enum Group: String, Sendable { case links, text, files, secrets }

    /// The second button of the notification.
    public enum Secondary: String, Sendable { case copy, view }

    public enum Body: Equatable, Sendable {
        case key(String)
        case text(String)
    }

    public let group: Group
    /// Text key, with the source device name as its argument (nil: no argument).
    public let titleKey: String
    public let titleArgument: String?
    public let body: Body
    public let secondary: Secondary?

    public static let maxBody = 120

    /// Whether the notification of `item` must say nothing of its content and offer no button (Android
    /// `NotificationContent.isConcealed`): a hidden item, an item this version cannot read (it may well be a secret), and
    /// an "after first read" item, which the first copy, open or share DELETES everywhere. The send screens only offer
    /// that policy for a hidden item, but the core does not require it: another client may send one that is not hidden,
    /// and a tap on a preview must not consume it.
    public static func isConcealed(_ item: TomiItem) -> Bool {
        item.kind == .secret || item.kind == .unreadable || item.readPolicy == .afterFirstRead
    }

    public static func forItem(_ item: TomiItem) -> IncomingNotificationContent {
        let from = item.sourceDevice.name
        if isConcealed(item) {
            let body = switch item.kind {
            // "Tap to copy" only when the tap copies (a hidden item with files only opens its card).
            case .secret: NotificationTapAction.forItem(item) == .authenticateAndCopy ? "notif_body_secret" : "notif_body_generic"
            // An unreadable item may well be a secret: treated like one.
            case .unreadable: "notif_body_unreadable"
            // Consumed by its first read without being hidden: nothing is said of the type either.
            default: "notif_body_generic"
            }
            return .init(group: .secrets, titleKey: "notif_public_title", titleArgument: nil, body: .key(body), secondary: nil)
        }
        switch item.kind {
        case .secret, .unreadable:
            // Concealed: answered above.
            return .init(group: .secrets, titleKey: "notif_public_title", titleArgument: nil, body: .key("notif_body_generic"), secondary: nil)
        case .link:
            let body = item.title ?? item.url.flatMap { URL(string: $0)?.host }
            return .init(group: .links, titleKey: "notif_title_link", titleArgument: from,
                         body: body.map { .text(String($0.prefix(maxBody))) } ?? .key("notif_body_generic"),
                         secondary: secondary(item))
        case .image, .file:
            let names = item.attachments.map(\.name).joined(separator: ", ")
            return .init(group: .files, titleKey: item.kind == .image ? "notif_title_image" : "notif_title_file", titleArgument: from,
                         body: names.isEmpty ? .key("notif_body_generic") : .text(String(names.prefix(maxBody))),
                         secondary: secondary(item))
        case .text, .richText:
            let plain = item.text?.plain
            return .init(group: .text, titleKey: "notif_title_text", titleArgument: from,
                         body: plain.map { .text(String($0.prefix(maxBody))) } ?? .key("notif_body_generic"),
                         secondary: secondary(item))
        }
    }

    private static func secondary(_ item: TomiItem) -> Secondary? {
        guard item.isReadable else { return nil }
        switch NotificationTapAction.forItem(item) {
        case .openLink, .openCard: return .copy
        case .copyText, .previewImage, .openFile: return .view
        case .authenticateAndCopy: return nil
        }
    }
}
