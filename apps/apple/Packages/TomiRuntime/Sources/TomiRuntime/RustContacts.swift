import Foundation
import TomiCore
import TomiKit

/// What one read of the contacts gave, off the main thread. A nil list is a read that failed: the last list is kept (Android `KeptList`).
struct ContactsSnapshot: Sendable {
    var available: Bool
    var contacts: [Contact]?
    var requests: [ContactRequest]?
    var outgoingOffers: [OutgoingOffer]?

    /// Contacts are not offered (not in a space, the demo, a relay without the feature): nothing to show.
    static let empty = ContactsSnapshot(available: false, contacts: [], requests: [], outgoingOffers: [])
}

/// `ContactsCore` over the Rust core, through the UniFFI bindings (crates/core/src/ffi/contacts.rs), written like
/// `RustTomiCoreAdapter` (Android `RealContacts`). It only turns the blocking calls of the core into async ones (on the queues of the
/// adapter), its records into the app's model (`ContactsMapping.swift`) and its errors into `ContactFailure` (`ContactErrors`). It
/// contains no cryptography and no protocol.
///
/// Threading: the reads and the short writes go through `local`; what waits on the relay (an exchange, a send that uploads up to
/// 100 MiB, an acceptance that downloads, a removal) goes through `relay`, so that it never delays the feed. The call itself is not
/// interruptible, and a `CoreQueue` runs it to its end even when the caller goes away: what created something at the relay (an exchange,
/// an offer) therefore always reaches its cleanup. The waits of an exchange are the session's own (`RustContactExchange`).
///
/// The lists of `state` are read by the adapter with the rest of the feed, after every change the core announces
/// (`RustTomiCoreAdapter.refresh`); a write of this class asks for a new read afterwards, whatever its outcome (an offer that failed may
/// have left a row behind).
@MainActor
final class RustContacts: ContactsCore {
    let state = ContactsState()

    private let core: RustTomiCore
    private let local: CoreQueue
    private let relay = CoreQueue(label: "eu.shaffe.tomi.core.contacts.relay", qos: .utility)
    /// Asks the adapter to read again (set by the adapter, which owns the read).
    var onChange: (@MainActor () -> Void)?
    /// The thumbnail of a received image, from its MIME type and its decrypted bytes (blocking, in memory); nil for none.
    private let makeThumbnail: @Sendable (_ mime: String, _ data: Data) -> DraftThumbnail?

    init(
        core: RustTomiCore,
        local: CoreQueue,
        makeThumbnail: @escaping @Sendable (_ mime: String, _ data: Data) -> DraftThumbnail? = {
            DraftThumbnails.fromBytes(mime: $0, data: $1)
        }
    ) {
        self.core = core
        self.local = local
        self.makeThumbnail = makeThumbnail
    }

    // MARK: The read (the adapter's `refresh`)

    /// Reads the contacts, the requests and the sent offers; blocking: a core queue. A failed read leaves a nil list (the last one is
    /// kept). Only for a real core that is in a space: anything else offers no contacts.
    nonisolated static func read(_ core: RustTomiCore) -> ContactsSnapshot {
        guard core.contactsAvailable() else { return .empty }
        return ContactsSnapshot(
            available: true,
            contacts: (try? core.listContacts())?.map(CoreMapping.contact),
            requests: (try? core.listRequests())?.map(CoreMapping.request),
            outgoingOffers: (try? core.listOutgoingOffers(peer: nil))?.map(CoreMapping.outgoingOffer)
        )
    }

    /// What the adapter read, published: only a change is written (every screen that reads the lists is drawn again when it is).
    func apply(_ snapshot: ContactsSnapshot) {
        if state.available != snapshot.available { state.available = snapshot.available }
        if let contacts = snapshot.contacts, contacts != state.contacts { state.contacts = contacts }
        if let requests = snapshot.requests, requests != state.requests { state.requests = requests }
        if let offers = snapshot.outgoingOffers, offers != state.outgoingOffers { state.outgoingOffers = offers }
        state.loaded = true
    }

    // MARK: Calls

    /// Runs `body` on `queue`; whatever the core throws becomes a `ContactFailure`. `invalidInput` is what an `InvalidInput` means for the
    /// call (an unreadable code for `join`, an unexpected state anywhere else). `write`: the lists are read again afterwards.
    private func call<T: Sendable>(
        _ queue: CoreQueue,
        write: Bool = false,
        invalidInput: ContactFailure = .unexpected,
        _ body: @escaping @Sendable (RustTomiCore) throws -> T
    ) async throws -> T {
        let core = self.core
        defer { if write { onChange?() } }
        do {
            return try await queue.run { try body(core) }
        } catch let error as TomiError {
            throw ContactErrors.failure(of: CoreMapping.error(error), invalidInput: invalidInput)
        } catch let failure as ContactFailure {
            throw failure
        } catch {
            // A failure that the bindings do not name (a panic of the core): nothing more is known of it.
            throw ContactFailure.unexpected
        }
    }

    func presentedName() async throws -> String? {
        do {
            return try await call(local) { try $0.presentedName() }
        } catch ContactFailure.presentedNameRequired {
            return nil
        }
    }

    func setPresentedName(_ name: String) async throws {
        try await call(local, write: true) { try $0.setPresentedName(name: name) }
    }

    func startInvite(mode: VerificationLevel) async throws -> any ContactExchangeSession {
        let kind = CoreMapping.verificationLevelKind(mode)
        let raw = try await call(relay, write: true) { try $0.startContactInvite(mode: kind) }
        return try await adopt(raw)
    }

    /// A link never starts anything by itself: the caller calls this when the user pressed "Add".
    func join(codeOrLink: SensitiveText, mode: VerificationLevel) async throws -> any ContactExchangeSession {
        let kind = CoreMapping.verificationLevelKind(mode)
        let text = codeOrLink.reveal()
        // After the checks of the core, the InvalidInput of a join is an unreadable code or link (nothing consumed).
        let raw = try await call(relay, write: true, invalidInput: .invalidCode) { try $0.joinContact(codeOrLink: text, mode: kind) }
        return try await adopt(raw)
    }

    /// The exchange is open at the relay. One that the caller will never see (the call was cancelled meanwhile) is closed at once,
    /// because the channel is open there and the device would refuse another exchange (`exchangeBusy`) until it is.
    private func adopt(_ raw: FfiContactExchange) async throws -> any ContactExchangeSession {
        let session = RustContactExchange(raw)
        if Task.isCancelled {
            await session.cancel()
            throw ContactFailure.cancelled
        }
        return session
    }

    func contact(peer: String) async throws -> Contact {
        try await call(local) { CoreMapping.contact(try $0.contact(peer: peer)) }
    }

    func recent(limit: Int) async throws -> [Contact] {
        let count = UInt32(clamping: max(limit, 0))
        return try await call(local) { try $0.recentContacts(limit: count).map(CoreMapping.contact) }
    }

    func rename(peer: String, petname: String) async throws -> Contact {
        try await call(local, write: true) { CoreMapping.contact(try $0.renameContact(peer: peer, petname: petname)) }
    }

    func setFavourite(peer: String, favourite: Bool) async throws -> Contact {
        try await call(local, write: true) { CoreMapping.contact(try $0.setFavourite(peer: peer, favourite: favourite)) }
    }

    func refreshAll() async throws {
        try await call(relay, write: true) { try $0.refreshContacts() }
    }

    func refreshDevices(peer: String) async throws -> Contact {
        try await call(relay, write: true) { CoreMapping.contact(try $0.refreshContactDevices(peer: peer)) }
    }

    func remove(peer: String) async throws {
        try await call(relay, write: true) { try $0.removeContact(peer: peer) }
    }

    func block(peer: String) async throws {
        try await call(relay, write: true) { try $0.blockContact(peer: peer) }
    }

    func unblock(peer: String) async throws {
        try await call(local, write: true) { try $0.unblockContact(peer: peer) }
    }

    func sendOffer(peer: String, files: [OfferFile], keep: Duration?, message: OfferMessage, secret: Bool) async throws -> String {
        // An empty field is none; Markdown without a text is no Markdown.
        func field(_ value: String?) -> String? { value.flatMap { $0.isEmpty ? nil : $0 } }
        let text = field(message.text)
        let draft = FfiOfferDraft(
            files: files.map { FfiOfferFile(path: $0.path, name: $0.name) },
            secret: secret,
            keepSecs: keep.map { UInt64(max($0.components.seconds, 0)) },
            title: field(message.title),
            text: text,
            markdown: message.markdown && text != nil,
            url: field(message.url)
        )
        // Hidden content has its own call: the ordinary one refuses it.
        return try await call(relay, write: true) {
            try secret ? $0.sendHiddenOffer(peer: peer, draft: draft) : $0.sendOffer(peer: peer, draft: draft)
        }
    }

    func sendItem(peer: String, itemId: String, hidden: Bool) async throws -> String {
        try await call(relay, write: true) {
            try hidden ? $0.sendHiddenItemToContact(peer: peer, itemId: itemId) : $0.sendItemToContact(peer: peer, itemId: itemId)
        }
    }

    func withdraw(offerId: String) async throws {
        try await call(relay, write: true) { try $0.withdrawOffer(offerId: offerId) }
    }

    func dismissOffer(offerId: String) async throws {
        try await call(local, write: true) { try $0.dismissOutgoingOffer(offerId: offerId) }
    }

    func syncInbox() async throws -> InboxReport {
        try await call(relay, write: true) { CoreMapping.inboxReport(try $0.syncInbox()) }
    }

    func accept(offerId: String, keep: Bool) async throws -> String {
        let thumbnailer = OfferThumbnailer(make: makeThumbnail)
        return try await call(relay, write: true) {
            try $0.acceptOfferWithThumbnails(offerId: offerId, keep: keep, thumbnailer: thumbnailer)
        }
    }

    func refuse(offerId: String) async throws {
        try await call(relay, write: true) { try $0.refuseOffer(offerId: offerId) }
    }

    func dismiss(offerId: String) async throws {
        try await call(local, write: true) { try $0.dismissRequest(offerId: offerId) }
    }
}

/// The thumbnails of the images of an accepted offer (`ContactThumbnailer` of the core), made from the decrypted bytes the core hands
/// over, in memory: nothing is written to disk here. Called on the thread of the acceptance. Anything that cannot be drawn has none: an
/// acceptance never fails for a thumbnail (Android `RealContacts.thumbnailer`).
private final class OfferThumbnailer: ContactThumbnailer, @unchecked Sendable {
    private let make: @Sendable (_ mime: String, _ data: Data) -> DraftThumbnail?

    init(make: @escaping @Sendable (_ mime: String, _ data: Data) -> DraftThumbnail?) {
        self.make = make
    }

    func thumbnail(mime: String, data: Data) -> FfiThumbnail? {
        make(mime, data).map { FfiThumbnail(mime: $0.mime, data: $0.data) }
    }
}
