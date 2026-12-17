import Foundation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/core/Contacts.kt (and of the codes of Pairing.kt): contacts and direct
// sharing as the UI sees them (spec/contacts-v1.md, docs/contacts-direct-sharing.md). A contact is ANOTHER person's space, not a
// device of this person's: what is sent to one is a file offer that the recipient accepts or not.
//
// Every name here is content (AGENTS.md, golden rule 3): the name this person gave a contact, the name the contact presents, the names
// of the files. The description of every type that holds one is redacted (`description`, `debugDescription` and `customMirror`, so
// that `print`, string interpolation, `String(reflecting:)` and `dump` all stay clean), so that a log line, a crash report or a
// `"\(state)"` cannot leak it. The codes of an exchange are `VerificationCode`, `SafetyCode` and `SensitiveText`. Nothing here carries
// a key the core did not choose to show: a device key is only handed back to the core (`ContactDevice.key`).

private func redactedMirror(_ subject: Any) -> Mirror {
    Mirror(subject, children: [], displayStyle: .struct)
}

/// How a link was verified: face to face, or by a live call. A link takes the weaker of the two people's declarations.
public enum VerificationLevel: Sendable, Hashable {
    case inPerson, remote
}

/// State of a link with a contact. A removed link is never listed.
public enum ContactLinkState: Sendable, Hashable {
    /// Files can be sent to this contact (when `Contact.canSend`).
    case active
    /// Nothing is sent to or accepted from this contact until a new exchange (or a newer device set of theirs) cures it.
    case suspended
}

/// The 20 digits of the two pins in five groups of four, compared by the two people (and, in a remote re-verification, read aloud in
/// full). Shown, never logged: the description is redacted. `groups()` is the only way out.
public struct SafetyCode: Hashable, Sendable {
    private let raw: String

    public init(_ raw: String) {
        self.raw = raw
    }

    /// The groups of digits as the core wrote them (`"9257"`, `"6426"`...), whatever the separator.
    public func groups() -> [String] {
        raw.split(whereSeparator: { $0 == " " || $0 == "\u{00A0}" || $0 == "\u{202F}" || $0 == "-" }).map(String.init)
    }
}

/// The six digits of the verification code, compared by the two people during an exchange. Shown, never logged.
public struct VerificationCode: Hashable, Sendable {
    private let raw: String

    public init(_ raw: String) {
        self.raw = raw
    }

    /// The digits, without separator (`"305718"`), for the digit boxes.
    public var digits: String { raw.filter(\.isNumber) }

    /// The digits in two groups of three (`"305 718"`), for the screen reader.
    public var grouped: String {
        let all = Array(digits)
        return stride(from: 0, to: all.count, by: 3).map { String(all[$0 ..< min($0 + 3, all.count)]) }.joined(separator: " ")
    }
}

/// A secret string that is only meant to be shown: the code of an exchange (`4821-crayon-renard`) or its link (the QR code). Never
/// logged, copied to the clipboard, stored or sent. `reveal()` is for the view that draws it.
public struct SensitiveText: Hashable, Sendable {
    private let value: String

    public init(_ value: String) {
        self.value = value
    }

    public func reveal() -> String { value }

    public var isBlank: Bool { value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
}

/// A device of a contact, as the link trusts it. Not shown anywhere: a contact's devices are not this person's business, and the core
/// trusts every device of the contact's accepted device set (`confirmed` is always true now). `key` is never displayed.
public struct ContactDevice: Hashable, Sendable {
    public var key: Data
    /// Four groups of four hexadecimal digits: the short name of the device.
    public var fingerprint: String
    public var capable: Bool
    public var confirmed: Bool

    public init(key: Data, fingerprint: String, capable: Bool, confirmed: Bool) {
        self.key = key
        self.fingerprint = fingerprint
        self.capable = capable
        self.confirmed = confirmed
    }
}

/// A contact, for a list or a sheet. `peerSpaceId` is what every call about a contact names it by.
public struct Contact: Hashable, Sendable, Identifiable {
    public var peerSpaceId: String
    /// What this person calls the contact.
    public var petname: String
    /// What the contact presented itself as: not verified by anything.
    public var presentedName: String
    public var state: ContactLinkState
    /// How the link was verified last; nil for a link that carries no level.
    public var level: VerificationLevel?
    public var favourite: Bool
    /// Local only: a new exchange with this contact is refused.
    public var blocked: Bool
    /// Local only: when this device last sent to the contact; nil if never.
    public var lastUsed: Date?
    public var safetyCode: SafetyCode
    public var devices: [ContactDevice]
    /// The link shows "needs verification": show it and offer a new exchange.
    public var needsVerification: Bool
    /// Something can be sent right now: active, with a contact-capable device.
    public var canSend: Bool
    /// Hidden content can be sent right now: `canSend`, and one of their devices has a Tomi that reads hidden content (and keeps it hidden).
    public var canSendHidden: Bool

    public var id: String { peerSpaceId }

    public init(
        peerSpaceId: String, petname: String, presentedName: String, state: ContactLinkState, level: VerificationLevel?,
        favourite: Bool, blocked: Bool, lastUsed: Date?, safetyCode: SafetyCode, devices: [ContactDevice],
        needsVerification: Bool, canSend: Bool, canSendHidden: Bool = false
    ) {
        self.peerSpaceId = peerSpaceId
        self.petname = petname
        self.presentedName = presentedName
        self.state = state
        self.level = level
        self.favourite = favourite
        self.blocked = blocked
        self.lastUsed = lastUsed
        self.safetyCode = safetyCode
        self.devices = devices
        self.needsVerification = needsVerification
        self.canSend = canSend
        self.canSendHidden = canSendHidden
    }
}

/// Where an exchange is.
public enum ExchangePhase: Sendable, Hashable {
    case awaitPeer, verify, awaitConfirmation, completing, done, cancelled, failed
}

/// What the user compares and decides on, from the moment the other person said hello. `displayName` is what they CLAIM to be called,
/// not verified by anything: it is checked with the person. `fullCodeRequired`: a remote re-verification, where all 20 digits of
/// `safetyCode` are read aloud and compared, and `ContactExchangeSession.confirm` needs `fullCodeCompared`.
public struct ContactExchangePrompt: Hashable, Sendable {
    public var verificationCode: VerificationCode
    public var safetyCode: SafetyCode
    public var displayName: String
    /// The level the link will have if confirmed: the weaker of the two declared modes.
    public var level: VerificationLevel
    /// One side re-verifies an existing link (suspended, or a new anchor).
    public var reverify: Bool
    public var fullCodeRequired: Bool
    public var peerSpaceId: String
    /// Devices of theirs that their first statement lists.
    public var peerDeviceCount: Int

    public init(
        verificationCode: VerificationCode, safetyCode: SafetyCode, displayName: String, level: VerificationLevel, reverify: Bool,
        fullCodeRequired: Bool, peerSpaceId: String, peerDeviceCount: Int
    ) {
        self.verificationCode = verificationCode
        self.safetyCode = safetyCode
        self.displayName = displayName
        self.level = level
        self.reverify = reverify
        self.fullCodeRequired = fullCodeRequired
        self.peerSpaceId = peerSpaceId
        self.peerDeviceCount = peerDeviceCount
    }
}

/// One file of a received offer, as the user is shown it before consenting.
public struct RequestFile: Hashable, Sendable {
    public var name: String
    public var size: Int64

    public init(name: String, size: Int64) {
        self.name = name
        self.size = size
    }
}

/// The message an offer carries besides its files: a title, a text (plain or Markdown, never HTML) and an `http(s)` link, each optional.
/// Content (golden rule 3): `description` prints only the shape. The limit is the one of an item, enforced by the core: 1 MiB for
/// the whole message, none per part.
public struct OfferMessage: Hashable, Sendable {
    public var title: String?
    public var text: String?
    /// `text` is Markdown (rendered as such by the recipient); plain text otherwise.
    public var markdown: Bool
    public var url: String?

    public static let empty = OfferMessage()

    public init(title: String? = nil, text: String? = nil, markdown: Bool = false, url: String? = nil) {
        self.title = title
        self.text = text
        self.markdown = markdown
        self.url = url
    }

    /// No title, no text, no link: an offer of files only.
    public var isEmpty: Bool { (title ?? "").isEmpty && (text ?? "").isEmpty && (url ?? "").isEmpty }
}

/// What the user is shown before consenting: the message and the names and sizes of the files; nothing is downloaded yet. Of `hidden`
/// content, only that it is hidden, how many files there are and their total size.
public struct RequestPreview: Hashable, Sendable {
    /// None for a message alone, and for hidden content, whose names are not given before the acceptance (`fileCount` counts them).
    public var files: [RequestFile]
    public var totalBytes: Int64
    /// The sender's suggestion to keep the files; applied only if the user accepts with `keep`. Never an expiry the sender imposes.
    public var keepSuggestion: Duration?
    /// The title, the text and the link that came with the files (sanitised by the core).
    public var message: OfferMessage
    /// The content is hidden: `files` and `message` are empty, and the accepted item is hidden too.
    public var hidden: Bool
    /// How many files there are, hidden ones included.
    public var fileCount: Int
    /// One of the files is a program or a script: the core looked at the names, which hidden content does not give here.
    public var hasExecutable: Bool

    /// `fileCount`: nil for the number of `files`.
    public init(
        files: [RequestFile], totalBytes: Int64, keepSuggestion: Duration?, message: OfferMessage = .empty, hidden: Bool = false,
        fileCount: Int? = nil, hasExecutable: Bool = false
    ) {
        self.files = files
        self.totalBytes = totalBytes
        self.keepSuggestion = keepSuggestion
        self.message = message
        self.hidden = hidden
        self.fileCount = fileCount ?? files.count
        self.hasExecutable = hasExecutable
    }
}

/// The contact an attributed request comes from.
public struct RequestSender: Hashable, Sendable {
    public var peerSpaceId: String
    /// What this person calls the contact, now.
    public var petname: String
    public var level: VerificationLevel?

    public init(peerSpaceId: String, petname: String, level: VerificationLevel?) {
        self.peerSpaceId = peerSpaceId
        self.petname = petname
        self.level = level
    }
}

/// Where a received request stands.
public enum RequestStatus: Sendable, Hashable {
    case pending, accepting, accepted, refused, rejected, expired
}

/// A received offer, for a list or a sheet.
public struct ContactRequest: Hashable, Sendable, Identifiable {
    public var offerId: String
    /// The contact it comes from; nil when it was refused before its signature verified: shown as an unknown sender.
    public var from: RequestSender?
    public var status: RequestStatus
    public var receivedAt: Date
    public var expiresAt: Date
    /// Another device of the person is accepting it.
    public var handledElsewhere: Bool
    /// A stable code: why this device refused it without asking, or how the relay closed it.
    public var reason: String?
    /// The item the files became, once accepted.
    public var itemId: String?
    /// Present while the request is open.
    public var preview: RequestPreview?

    public var id: String { offerId }

    public init(
        offerId: String, from: RequestSender?, status: RequestStatus, receivedAt: Date, expiresAt: Date, handledElsewhere: Bool,
        reason: String?, itemId: String?, preview: RequestPreview?
    ) {
        self.offerId = offerId
        self.from = from
        self.status = status
        self.receivedAt = receivedAt
        self.expiresAt = expiresAt
        self.handledElsewhere = handledElsewhere
        self.reason = reason
        self.itemId = itemId
        self.preview = preview
    }
}

/// Status of an offer this person sent. `notAccepted` is one answer for a refusal and for an offer that ended: the sender never learns
/// which.
public enum OfferState: Sendable, Hashable, CaseIterable {
    case uploading, pending, accepted, notAccepted, withdrawn, failed
}

/// An offer this person sent, from any of their devices.
public struct OutgoingOffer: Hashable, Sendable, Identifiable {
    public var offerId: String
    public var peerSpaceId: String
    public var state: OfferState
    public var createdAt: Date
    /// Time of the last change of state.
    public var changedAt: Date
    /// When the relay drops the offer.
    public var expiresAt: Date
    public var fileCount: Int
    public var totalBytes: Int64
    /// The file names, in order. For an offer another device made, only the first is known (the others are empty).
    public var names: [String]
    /// `ContactsCore.withdraw` can still take it back.
    public var withdrawable: Bool
    /// `ContactsCore.dismissOffer` clears it now. False while it is uploading or waiting for an answer, and for a withdrawn offer whose
    /// withdrawal the core has not settled at the relay yet (shown as "being withdrawn"): clearing it would be refused with
    /// `ContactFailure.notFinished`.
    public var dismissable: Bool
    /// The title, the text and the link sent with it, when this device knows them (it sent the offer); `.empty` otherwise.
    public var message: OfferMessage
    /// The offer carries a message (title, text or link), even when this device does not know it (another device sent it).
    public var hasMessage: Bool
    /// The file sizes, in order, when this device knows them (it sent the offer); empty otherwise.
    public var sizes: [Int64]
    /// Hidden content was sent: `names` are blank, `sizes` and `message` are empty, on every device of the person.
    public var hidden: Bool

    public var id: String { offerId }

    public init(
        offerId: String, peerSpaceId: String, state: OfferState, createdAt: Date, changedAt: Date, expiresAt: Date, fileCount: Int,
        totalBytes: Int64, names: [String], withdrawable: Bool, dismissable: Bool, message: OfferMessage = .empty,
        hasMessage: Bool = false, sizes: [Int64] = [], hidden: Bool = false
    ) {
        self.offerId = offerId
        self.peerSpaceId = peerSpaceId
        self.state = state
        self.createdAt = createdAt
        self.changedAt = changedAt
        self.expiresAt = expiresAt
        self.fileCount = fileCount
        self.totalBytes = totalBytes
        self.names = names
        self.withdrawable = withdrawable
        self.dismissable = dismissable
        self.message = message
        self.hasMessage = hasMessage
        self.sizes = sizes
        self.hidden = hidden
    }
}

/// What one read of the inbox did.
public struct InboxReport: Hashable, Sendable {
    public var newRequests: Int
    public var rejected: Int
    public var replayed: Int
    public var closed: Int
    /// The relay could not be reached: nothing changed.
    public var offline: Bool
    public var failed: Int

    public init(newRequests: Int, rejected: Int, replayed: Int, closed: Int, offline: Bool, failed: Int) {
        self.newRequests = newRequests
        self.rejected = rejected
        self.replayed = replayed
        self.closed = closed
        self.offline = offline
        self.failed = failed
    }
}

/// Where an accepted item came from. `petname` is what this person called the contact when they ACCEPTED: it does not follow a rename.
public struct Provenance: Hashable, Sendable {
    public var peerSpaceId: String
    public var petname: String
    public var level: VerificationLevel
    public var acceptedAt: Date

    public init(peerSpaceId: String, petname: String, level: VerificationLevel, acceptedAt: Date) {
        self.peerSpaceId = peerSpaceId
        self.petname = petname
        self.level = level
        self.acceptedAt = acceptedAt
    }
}

/// A file to send: where the app staged it, and the name the recipient sees. Never a path into the core's own `files/` tree.
public struct OfferFile: Hashable, Sendable {
    public var path: String
    public var name: String

    public init(path: String, name: String) {
        self.path = path
        self.name = name
    }
}

/// What a contacts call reports after a sync (`TomiCore.syncReport`): a count, never a name or a size. It only decides whether to post
/// the generic "New request" notification. `none` is a sync that did nothing (not in a space), or a core that does not report.
public struct SyncReport: Hashable, Sendable {
    /// The contacts' offers that became requests waiting for the user during this sync (0 on a relay without contacts, in the demo and
    /// outside a space).
    public var newRequests: Int

    public init(newRequests: Int = 0) {
        self.newRequests = newRequests
    }

    public static let none = SyncReport()
}

/// Why a contacts call did not go through. Each value has its own message in the UI (never a name, a file or a code in it). Thrown by
/// every call of `ContactsCore`; any other error of that call is a bug.
public enum ContactFailure: Error, Sendable, Hashable, CaseIterable {
    /// The relay does not offer contacts (or this is the demo): hide them.
    case unavailable
    /// This person has not set the name they present yet.
    case presentedNameRequired
    /// Another exchange is already running on this device.
    case exchangeBusy
    /// The code ran out.
    case expired
    /// Another device already used this code.
    case taken
    /// The other person (or this one) cancelled.
    case cancelled
    /// The key exchange failed: indistinguishable from a wrong code.
    case wrongCode
    /// The other side needs a newer app, or the relay requires one: update Tomi.
    case updateRequired
    /// The code is one of this person's own spaces.
    case selfLink
    /// One of the two people has more devices than a link can carry.
    case tooManyDevices
    /// This person blocked that contact.
    case contactBlocked
    /// A remote re-verification: all 20 digits must be compared first. The exchange stays usable.
    case fullCodeRequired
    /// The recipient did not accept (removed, blocked or unknown contact, or the offer ended): one answer for all.
    case notAccepted
    /// The link is suspended: a new exchange cures it.
    case suspended
    /// The contact has no device that can receive yet (shown like `recipientNotCapable`: the contact is not ready).
    case noConfirmedRecipient
    /// No device of the contact can receive files yet (an older app).
    case recipientNotCapable
    /// More than 32 files, a file above 25 MiB, an offer above 100 MiB, or a title, a text or a link over its limit (`OfferMessage`).
    case tooLarge
    /// Too many offers already wait for this contact.
    case offerLimit
    /// The contact's inbox is full.
    case inboxFull
    /// Hidden content was about to be sent as if it were not, or is "After reading", which is never sent to a contact. Nothing was sent.
    case hiddenNotAllowed
    /// No device of this contact has a Tomi that reads hidden content yet. Nothing was sent, and never unhidden instead.
    case hiddenNotSupported
    /// This contact's Tomi (their devices or their relay) can only receive files for now (an older version): send the files without the
    /// message.
    case filesOnly
    /// The recipient is accepting this offer right now: it cannot be withdrawn.
    case claimed
    /// The offer already ended.
    case closed
    /// A sent offer is not finished: it is still uploading or waiting for an answer, or its withdrawal is not settled yet. Withdraw it
    /// first, or wait for the next sync.
    case notFinished
    /// The offer reached its 7 days.
    case offerExpired
    /// The offer is not known (any more).
    case offerNotFound
    /// A file of the offer cannot be imported.
    case fileInvalid
    /// The contact is not known (any more).
    case contactNotFound
    /// The upload could not go on (its staged files or its slot at the relay are gone): send again.
    case sendInterrupted
    /// The relay could not be reached, or answered with a temporary error. Try again.
    case network
    /// Two exchanges are already open at the relay.
    case channelLimit
    /// This device can no longer use the relay (removed from the space...).
    case deviceBlocked
    /// The code or the link cannot be read. Nothing was consumed: the user can fix the typo and retry.
    case invalidCode
    /// Storage failure, internal error or a refusal the app has no message for.
    case unexpected
}

// MARK: - Redaction

extension SafetyCode: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String { "SafetyCode(<redacted>)" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension VerificationCode: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String { "VerificationCode(<redacted>)" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension SensitiveText: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String { "SensitiveText(<redacted>)" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension ContactDevice: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String { "ContactDevice(capable=\(capable), confirmed=\(confirmed), <redacted>)" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension Contact: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    /// The names and the codes are content: only the shape is printed.
    public var description: String {
        "Contact(state=\(state), favourite=\(favourite), blocked=\(blocked), devices=\(devices.count), <redacted>)"
    }

    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension ContactExchangePrompt: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String {
        "ContactExchangePrompt(level=\(level), reverify=\(reverify), fullCodeRequired=\(fullCodeRequired), <redacted>)"
    }

    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension RequestFile: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String { "RequestFile(<redacted>)" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension OfferMessage: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String {
        "OfferMessage(title=\(title != nil), text=\(text != nil), markdown=\(markdown), url=\(url != nil), <redacted>)"
    }

    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension RequestPreview: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String { "RequestPreview(files=\(fileCount), totalBytes=\(totalBytes), hidden=\(hidden), <redacted>)" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension RequestSender: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String {
        "RequestSender(level=\(level.map(String.init(describing:)) ?? "none"), <redacted>)"
    }

    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension ContactRequest: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String { "ContactRequest(offerId=\(offerId), status=\(status), attributed=\(from != nil), <redacted>)" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension OutgoingOffer: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String {
        "OutgoingOffer(offerId=\(offerId), state=\(state), fileCount=\(fileCount), hidden=\(hidden), <redacted>)"
    }
    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension Provenance: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public var description: String { "Provenance(level=\(level), <redacted>)" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}

extension OfferFile: CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    /// The path and the name of a file are not printed.
    public var description: String { "OfferFile(<redacted>)" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { redactedMirror(self) }
}
