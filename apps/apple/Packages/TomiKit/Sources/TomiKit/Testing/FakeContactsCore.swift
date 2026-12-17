import Foundation

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/core/FakeContactsCore.kt. It lives in the package (not in a test target) so that
// the tests of TomiKit, of the app and the SwiftUI previews can all hand it to a screen as `TomiCore.contacts`.

/// `ContactsCore` in memory: the lists are plain states a test sets or reads, every call is recorded in `calls` (names only, never a
/// name of a contact or of a file), and `nextFailure` makes the next call fail once with the reason a test wants, the way the real core
/// refuses (`ContactFailure`).
///
/// It is not a model of the core: it applies the few rules a screen can see (an unknown contact is `.contactNotFound`, a withdrawn offer
/// is no longer withdrawable...), nothing about the relay or the codes.
@MainActor
public final class FakeContactsCore: ContactsCore {
    // `nonisolated`: a constant, read by test classes that are not on the main actor.
    public nonisolated static let peerA = "11111111-2222-4333-8444-555555555555"

    public static let defaultPrompt = ContactExchangePrompt(
        verificationCode: VerificationCode("482 913"),
        safetyCode: SafetyCode("9257 6426 4818 1552 7200"),
        displayName: "Léa",
        level: .inPerson,
        reverify: false,
        fullCodeRequired: false,
        peerSpaceId: FakeContactsCore.peerA,
        peerDeviceCount: 1
    )

    /// A contact with a confirmed device that can receive files, unless the arguments say otherwise.
    public static func fakeContact(
        peer: String = FakeContactsCore.peerA, petname: String = "Léa", state: ContactLinkState = .active,
        devices: [ContactDevice]? = nil, lastUsed: Date? = nil
    ) -> Contact {
        let devices = devices ?? [ContactDevice(key: Data(repeating: 7, count: 32), fingerprint: "AAAA BBBB CCCC DDDD", capable: true, confirmed: true)]
        return Contact(
            peerSpaceId: peer, petname: petname, presentedName: petname, state: state, level: .inPerson, favourite: false,
            blocked: false, lastUsed: lastUsed, safetyCode: SafetyCode("9257 6426 4818 1552 7200"), devices: devices,
            needsVerification: false, canSend: state == .active && devices.contains { $0.confirmed && $0.capable },
            canSendHidden: state == .active && devices.contains { $0.confirmed && $0.capable }
        )
    }

    public let state = ContactsState()

    /// What each call did, in order, as `name` or `name:argument` (an id, never a name or a path).
    public private(set) var calls: [String] = []
    /// The exchanges that were started or joined, in order.
    public private(set) var exchanges: [FakeContactExchange] = []
    /// The files each `sendOffer` was given, in order, to check what a screen hands over.
    public private(set) var sentFiles: [[OfferFile]] = []
    /// The keep time each `sendOffer` was given, in order (nil: none suggested).
    public private(set) var sentKeeps: [Duration?] = []
    /// The peer each `sendOffer` was for, in order (an identifier, never a name).
    public private(set) var sentPeers: [String] = []
    /// The message (title, text, link) each `sendOffer` was given, in order.
    public private(set) var sentMessages: [OfferMessage] = []
    /// Whether each `sendOffer` was said to be hidden, in order.
    public private(set) var sentSecrets: [Bool] = []

    /// The next call (any) fails once with this reason.
    public var nextFailure: ContactFailure?
    /// While set and not opened, `awaitPeer` of an exchange waits for it: the other person has not said hello yet (a test opens it to let
    /// the comparison start). Port of Android's `peerGate`.
    public var peerGate: FakeGate?
    /// While set and not opened, `awaitDone` waits for it: the other person has not confirmed yet. Port of Android's `doneGate`.
    public var doneGate: FakeGate?
    /// While set and not opened, `sendOffer` waits for it after it has taken the files (the core is reading them).
    public var sendGate: FakeGate?
    public var presented: String?
    /// What the next exchange shows when the other person said hello.
    public var nextPrompt = FakeContactsCore.defaultPrompt
    /// What the next exchange ends with: the contact that is then in the list.
    public var nextContact = FakeContactsCore.fakeContact()

    private let now: @MainActor () -> Date
    private var offerCounter = 0

    public init(available: Bool = true, now: @escaping @MainActor () -> Date = { Date() }) {
        self.now = now
        state.available = available
        state.loaded = true
    }

    public func setAvailable(_ value: Bool) {
        state.available = value
    }

    // MARK: Plumbing

    func enter(_ call: String) throws {
        calls.append(call)
        try failIfAsked()
    }

    func record(_ call: String) {
        calls.append(call)
    }

    private func failIfAsked() throws {
        if let failure = nextFailure {
            nextFailure = nil
            throw failure
        }
    }

    private func known(_ peer: String) throws -> Contact {
        guard let contact = state.contacts.first(where: { $0.peerSpaceId == peer }) else { throw ContactFailure.contactNotFound }
        return contact
    }

    @discardableResult
    private func replace(_ updated: Contact) -> Contact {
        state.contacts = state.contacts.map { $0.peerSpaceId == updated.peerSpaceId ? updated : $0 }
        return updated
    }

    // MARK: ContactsCore

    public func presentedName() async throws -> String? {
        try enter("presentedName")
        return presented
    }

    public func setPresentedName(_ name: String) async throws {
        try enter("setPresentedName")
        presented = name
    }

    public func startInvite(mode: VerificationLevel) async throws -> any ContactExchangeSession {
        try enter("startInvite:\(mode)")
        if presented == nil { throw ContactFailure.presentedNameRequired }
        let exchange = FakeContactExchange(core: self, mode: mode, inviter: true)
        exchanges.append(exchange)
        return exchange
    }

    public func join(codeOrLink: SensitiveText, mode: VerificationLevel) async throws -> any ContactExchangeSession {
        try enter("join:\(mode)")
        if presented == nil { throw ContactFailure.presentedNameRequired }
        if codeOrLink.isBlank { throw ContactFailure.invalidCode }
        let exchange = FakeContactExchange(core: self, mode: mode, inviter: false)
        exchanges.append(exchange)
        return exchange
    }

    public func contact(peer: String) async throws -> Contact {
        try enter("contact:\(peer)")
        return try known(peer)
    }

    public func recent(limit: Int) async throws -> [Contact] {
        try enter("recent:\(limit)")
        return Array(
            state.contacts.filter { $0.lastUsed != nil }.sorted { ($0.lastUsed ?? .distantPast) > ($1.lastUsed ?? .distantPast) }
                .prefix(max(limit, 0))
        )
    }

    public func rename(peer: String, petname: String) async throws -> Contact {
        try enter("rename:\(peer)")
        var contact = try known(peer)
        contact.petname = petname
        return replace(contact)
    }

    public func setFavourite(peer: String, favourite: Bool) async throws -> Contact {
        try enter("setFavourite:\(peer):\(favourite)")
        var contact = try known(peer)
        contact.favourite = favourite
        return replace(contact)
    }

    public func refreshAll() async throws {
        try enter("refresh")
    }

    public func refreshDevices(peer: String) async throws -> Contact {
        try enter("refresh:\(peer)")
        return try known(peer)
    }

    public func remove(peer: String) async throws {
        try enter("remove:\(peer)")
        _ = try known(peer)
        state.contacts.removeAll { $0.peerSpaceId == peer }
        state.outgoingOffers = state.outgoingOffers.map { offer in
            guard offer.peerSpaceId == peer, offer.withdrawable else { return offer }
            var withdrawn = offer
            withdrawn.state = .withdrawn
            withdrawn.withdrawable = false
            withdrawn.dismissable = true
            return withdrawn
        }
    }

    /// Like the core: the flag is set first, so it holds when the relay cannot be reached. A failed block (see `nextFailure`)
    /// therefore leaves the contact listed with `blocked = true`; only a block that went through removes it.
    public func block(peer: String) async throws {
        record("block:\(peer)")
        var contact = try known(peer)
        contact.blocked = true
        replace(contact)
        try failIfAsked()
        state.contacts.removeAll { $0.peerSpaceId == peer }
    }

    public func unblock(peer: String) async throws {
        try enter("unblock:\(peer)")
    }

    public func sendOffer(peer: String, files: [OfferFile], keep: Duration?, message: OfferMessage, secret: Bool) async throws -> String {
        try enter("sendOffer:\(peer)")
        sentSecrets.append(secret)
        // As the core: before anything is read.
        if try secret && !known(peer).canSendHidden { throw ContactFailure.hiddenNotSupported }
        sentFiles.append(files)
        sentKeeps.append(keep)
        sentPeers.append(peer)
        sentMessages.append(message)
        // The core is reading the files: a test holds it here to stop the caller meanwhile.
        await sendGate?.wait()
        return try post(known(peer), names: files.map(\.name), message: message, hidden: secret)
    }

    public func sendItem(peer: String, itemId: String, hidden: Bool) async throws -> String {
        try enter("sendItem:\(peer):\(itemId)" + (hidden ? ":hidden" : ""))
        return try post(known(peer), names: ["item"], hidden: hidden)
    }

    private func post(_ contact: Contact, names: [String], message: OfferMessage = .empty, hidden: Bool = false) throws -> String {
        if !contact.canSend { throw contact.state == .active ? ContactFailure.noConfirmedRecipient : ContactFailure.suspended }
        if hidden && !contact.canSendHidden { throw ContactFailure.hiddenNotSupported }
        let at = now()
        offerCounter += 1
        let id = "offer-\(offerCounter)"
        var offer = OutgoingOffer(
            offerId: id, peerSpaceId: contact.peerSpaceId, state: .pending, createdAt: at, changedAt: at,
            expiresAt: at.addingTimeInterval(7 * 86_400), fileCount: names.count, totalBytes: 0, names: names,
            withdrawable: true, dismissable: false, message: message, hasMessage: !message.isEmpty, sizes: names.map { _ in 0 }
        )
        if hidden {
            // As the core: of hidden content only the number of files and their size.
            offer.hidden = true
            offer.names = names.map { _ in "" }
            offer.message = .empty
            offer.hasMessage = false
            offer.sizes = []
        }
        state.outgoingOffers = [offer] + state.outgoingOffers
        var used = contact
        used.lastUsed = at
        replace(used)
        return id
    }

    public func withdraw(offerId: String) async throws {
        try enter("withdraw:\(offerId)")
        guard let offer = state.outgoingOffers.first(where: { $0.offerId == offerId }) else { throw ContactFailure.offerNotFound }
        if !offer.withdrawable { throw ContactFailure.closed }
        state.outgoingOffers = state.outgoingOffers.map {
            guard $0.offerId == offerId else { return $0 }
            var withdrawn = $0
            withdrawn.state = .withdrawn
            withdrawn.withdrawable = false
            withdrawn.dismissable = true
            return withdrawn
        }
    }

    /// Mirrors the core: a `dismissable` offer goes from the list, any other is `.notFinished`, an unknown one `.offerNotFound`.
    public func dismissOffer(offerId: String) async throws {
        try enter("dismissOffer:\(offerId)")
        guard let offer = state.outgoingOffers.first(where: { $0.offerId == offerId }) else { throw ContactFailure.offerNotFound }
        if !offer.dismissable { throw ContactFailure.notFinished }
        state.outgoingOffers.removeAll { $0.offerId == offerId }
    }

    public func syncInbox() async throws -> InboxReport {
        try enter("syncInbox")
        return InboxReport(newRequests: 0, rejected: 0, replayed: 0, closed: 0, offline: false, failed: 0)
    }

    private func pending(_ offerId: String) throws -> ContactRequest {
        guard let request = state.requests.first(where: { $0.offerId == offerId }) else { throw ContactFailure.offerNotFound }
        if request.status != .pending { throw ContactFailure.closed }
        return request
    }

    private func answer(_ offerId: String, to status: RequestStatus, itemId: String? = nil) {
        state.requests = state.requests.map {
            guard $0.offerId == offerId else { return $0 }
            var answered = $0
            answered.status = status
            answered.itemId = itemId ?? $0.itemId
            answered.preview = nil
            return answered
        }
    }

    public func accept(offerId: String, keep: Bool) async throws -> String {
        try enter("accept:\(offerId):\(keep)")
        _ = try pending(offerId)
        let item = "item-of-\(offerId)"
        answer(offerId, to: .accepted, itemId: item)
        return item
    }

    public func refuse(offerId: String) async throws {
        try enter("refuse:\(offerId)")
        _ = try pending(offerId)
        answer(offerId, to: .refused)
    }

    public func dismiss(offerId: String) async throws {
        try enter("dismiss:\(offerId)")
        state.requests.removeAll { $0.offerId == offerId }
    }
}

/// A door a test holds shut and opens later (Android's `CompletableDeferred<Unit>`): whoever waits on it stays suspended until `open()`.
public final class FakeGate: @unchecked Sendable {
    private let lock = NSLock()
    private var isOpen = false
    private var waiters: [CheckedContinuation<Void, Never>] = []

    public init() {}

    public func wait() async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            let passes = lock.withLock { () -> Bool in
                if isOpen { return true }
                waiters.append(continuation)
                return false
            }
            if passes { continuation.resume() }
        }
    }

    public func open() {
        let released = lock.withLock { () -> [CheckedContinuation<Void, Never>] in
            isOpen = true
            let all = waiters
            waiters = []
            return all
        }
        for waiter in released { waiter.resume() }
    }
}

/// One exchange that the test drives: `awaitPeer` gives `FakeContactsCore.nextPrompt`, `awaitDone` adds `FakeContactsCore.nextContact`
/// to the list.
public final class FakeContactExchange: ContactExchangeSession, @unchecked Sendable {
    public let mode: VerificationLevel
    public let channelId = "fake-channel"

    private let core: FakeContactsCore
    private let inviter: Bool
    private let lock = NSLock()
    private var currentPhase = ExchangePhase.awaitPeer
    private var isCancelled = false
    private var confirmationLog: [(petnameGiven: Bool, fullCodeCompared: Bool)] = []
    private var petnameLog: [String?] = []

    init(core: FakeContactsCore, mode: VerificationLevel, inviter: Bool) {
        self.core = core
        self.mode = mode
        self.inviter = inviter
    }

    /// What `confirm` was given, in order: (petname given, full code compared). Names only count, never printed.
    public var confirmations: [(petnameGiven: Bool, fullCodeCompared: Bool)] { lock.withLock { confirmationLog } }
    /// The names `confirm` was given, in order (nil: the name they present). For a test to compare; never printed.
    public var petnames: [String?] { lock.withLock { petnameLog } }
    public var cancelled: Bool { lock.withLock { isCancelled } }

    public func code() -> SensitiveText? {
        inviter && !cancelled ? SensitiveText("4821-crayon-renard") : nil
    }

    public func qr() -> SensitiveText? {
        inviter && mode == .inPerson && !cancelled ? SensitiveText("https://relay.example.org/l/contact#4821-crayon-renard") : nil
    }

    public func expiresInMs() -> Int64 { cancelled ? 0 : 120_000 }

    public func phase() -> ExchangePhase { lock.withLock { currentPhase } }

    public func awaitPeer() async throws -> ContactExchangePrompt {
        let peerGate = await MainActor.run { [core] in core.peerGate }
        await peerGate?.wait()
        let prompt = try await MainActor.run { [core] () throws -> ContactExchangePrompt in
            try core.enter("awaitPeer")
            return core.nextPrompt
        }
        lock.withLock { currentPhase = .verify }
        return prompt
    }

    public func confirm(petname: String?, fullCodeCompared: Bool) async throws {
        let needsFullCode = try await MainActor.run { [core] () throws -> Bool in
            try core.enter("confirm")
            return core.nextPrompt.fullCodeRequired
        }
        if needsFullCode, !fullCodeCompared { throw ContactFailure.fullCodeRequired }
        lock.withLock {
            confirmationLog.append((petname != nil, fullCodeCompared))
            petnameLog.append(petname)
            currentPhase = .awaitConfirmation
        }
    }

    public func awaitDone() async throws -> Contact {
        let doneGate = await MainActor.run { [core] in core.doneGate }
        await doneGate?.wait()
        let contact = try await MainActor.run { [core] () throws -> Contact in
            try core.enter("awaitDone")
            let contact = core.nextContact
            core.state.contacts = core.state.contacts.filter { $0.peerSpaceId != contact.peerSpaceId } + [contact]
            return contact
        }
        lock.withLock { currentPhase = .done }
        return contact
    }

    public func cancel() async {
        await MainActor.run { [core] in core.record("cancel") }
        lock.withLock {
            if currentPhase != .done { currentPhase = .cancelled }
            isCancelled = true
        }
    }
}
