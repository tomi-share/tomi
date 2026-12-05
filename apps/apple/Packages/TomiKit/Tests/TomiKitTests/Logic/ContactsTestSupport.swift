import Foundation
@testable import TomiKit

// What several tests of the contacts share: a core that forwards every call to `FakeContactsCore` and lets a test change a few of them
// (Android: `object : ContactsCore by core { override ... }`).

/// A core that forwards every call to `inner`, except the ones a test hooks: `remove` and `accept` (slow, or throwing anything),
/// `startInvite` and `join` (slow, or giving another session).
@MainActor
final class WrappedContacts: ContactsCore {
    let inner: FakeContactsCore
    var onRemove: (() async throws -> Void)?
    var onAccept: ((String, Bool) async throws -> Void)?
    var onStartInvite: ((VerificationLevel) async throws -> any ContactExchangeSession)?
    var onJoin: ((SensitiveText, VerificationLevel) async throws -> any ContactExchangeSession)?
    var state: ContactsState { inner.state }

    init(_ inner: FakeContactsCore) { self.inner = inner }

    func presentedName() async throws -> String? { try await inner.presentedName() }
    func setPresentedName(_ name: String) async throws { try await inner.setPresentedName(name) }
    func startInvite(mode: VerificationLevel) async throws -> any ContactExchangeSession {
        if let onStartInvite { return try await onStartInvite(mode) }
        return try await inner.startInvite(mode: mode)
    }
    func join(codeOrLink: SensitiveText, mode: VerificationLevel) async throws -> any ContactExchangeSession {
        if let onJoin { return try await onJoin(codeOrLink, mode) }
        return try await inner.join(codeOrLink: codeOrLink, mode: mode)
    }
    func contact(peer: String) async throws -> Contact { try await inner.contact(peer: peer) }
    func recent(limit: Int) async throws -> [Contact] { try await inner.recent(limit: limit) }
    func rename(peer: String, petname: String) async throws -> Contact { try await inner.rename(peer: peer, petname: petname) }
    func setFavourite(peer: String, favourite: Bool) async throws -> Contact {
        try await inner.setFavourite(peer: peer, favourite: favourite)
    }
    func confirmDevice(peer: String, key: Data) async throws -> Contact { try await inner.confirmDevice(peer: peer, key: key) }
    func refreshAll() async throws { try await inner.refreshAll() }
    func refreshDevices(peer: String) async throws -> Contact { try await inner.refreshDevices(peer: peer) }
    func remove(peer: String) async throws {
        if let onRemove { try await onRemove() }
        try await inner.remove(peer: peer)
    }
    func block(peer: String) async throws { try await inner.block(peer: peer) }
    func unblock(peer: String) async throws { try await inner.unblock(peer: peer) }
    func sendOffer(peer: String, files: [OfferFile], keep: Duration?) async throws -> String {
        try await inner.sendOffer(peer: peer, files: files, keep: keep)
    }
    func sendItem(peer: String, itemId: String) async throws -> String { try await inner.sendItem(peer: peer, itemId: itemId) }
    func withdraw(offerId: String) async throws { try await inner.withdraw(offerId: offerId) }
    func dismissOffer(offerId: String) async throws { try await inner.dismissOffer(offerId: offerId) }
    func syncInbox() async throws -> InboxReport { try await inner.syncInbox() }
    func accept(offerId: String, keep: Bool) async throws -> String {
        if let onAccept { try await onAccept(offerId, keep) }
        return try await inner.accept(offerId: offerId, keep: keep)
    }
    func refuse(offerId: String) async throws { try await inner.refuse(offerId: offerId) }
    func dismiss(offerId: String) async throws { try await inner.dismiss(offerId: offerId) }
}

/// A session that forwards to `real` and answers its own QR code (a session that, wrongly, hands out a link in a remote exchange).
final class LeakyQRSession: ContactExchangeSession, @unchecked Sendable {
    private let real: any ContactExchangeSession
    private let link: SensitiveText

    init(_ real: any ContactExchangeSession, link: SensitiveText) {
        self.real = real
        self.link = link
    }

    var mode: VerificationLevel { real.mode }
    var channelId: String { real.channelId }
    func code() -> SensitiveText? { real.code() }
    func qr() -> SensitiveText? { link }
    func expiresInMs() -> Int64 { real.expiresInMs() }
    func phase() -> ExchangePhase { real.phase() }
    func awaitPeer() async throws -> ContactExchangePrompt { try await real.awaitPeer() }
    func confirm(petname: String?, fullCodeCompared: Bool) async throws { try await real.confirm(petname: petname, fullCodeCompared: fullCodeCompared) }
    func awaitDone() async throws -> Contact { try await real.awaitDone() }
    func cancel() async { await real.cancel() }
}

/// Lets the main actor run until `condition` holds (the work of a flow is `Task`s on it); false when it never did. The Kotlin tests need
/// no such wait: their dispatcher runs everything at once.
@MainActor
func eventually(_ condition: @autoclosure () -> Bool, timeout: Duration = .seconds(5)) async -> Bool {
    let deadline = ContinuousClock.now.advanced(by: timeout)
    while !condition() {
        if ContinuousClock.now > deadline { return false }
        await Task.yield()
        try? await Task.sleep(for: .milliseconds(1))
    }
    return true
}
