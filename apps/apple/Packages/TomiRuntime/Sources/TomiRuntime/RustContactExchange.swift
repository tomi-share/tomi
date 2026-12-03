import Foundation
import TomiCore
import TomiKit

/// `ContactExchangeSession` on the core's `FfiContactExchange` (Android `RealContactExchange`), written like `RustInviteSession`: the
/// waiting calls block on a queue of their own; `cancel` goes through another, so that it ends a wait instead of queueing behind it. A
/// transient error (network, relay busy) leaves the exchange alive: the waiting calls try again after 1, 2 and 4 s.
///
/// The raw record of the core (`FfiContactPrompt`) carries the verification code (`sas`) and the safety code: it is read here and
/// nowhere else (a test reads the sources to keep it so), converted on the line that receives it, and goes out of scope there. The
/// handle is dropped (`release`) when the exchange is over, as the core asks: dropping it closes nothing at the relay, and the device
/// only starts another exchange once this one is cancelled, over or released.
final class RustContactExchange: ContactExchangeSession, @unchecked Sendable {
    private let waits = CoreQueue(label: "eu.shaffe.tomi.core.contacts.exchange", qos: .userInitiated)
    private let control = CoreQueue(label: "eu.shaffe.tomi.core.contacts.exchange.cancel", qos: .userInitiated)

    /// Guards the three fields below.
    private let lock = NSLock()
    /// Nil once released.
    private var exchange: FfiContactExchange?
    /// The channel is closed at the relay once, whoever asks first (a cancelled wait and the user's "Cancel" may come together).
    private var cancelSent = false
    /// The phase the exchange was in when it was released: a released handle answers nothing.
    private var lastPhase = ExchangePhase.awaitPeer

    let mode: VerificationLevel
    let channelId: String

    init(_ exchange: FfiContactExchange) {
        self.exchange = exchange
        mode = CoreMapping.verificationLevel(exchange.mode())
        channelId = exchange.channelId()
    }

    func code() -> SensitiveText? {
        readWhileAlive { $0.code() }.flatMap { $0 }.map(SensitiveText.init)
    }

    func qr() -> SensitiveText? {
        readWhileAlive { $0.qr() }.flatMap { $0 }.map(SensitiveText.init)
    }

    func expiresInMs() -> Int64 {
        max(readWhileAlive { $0.expiresInMs() } ?? 0, 0)
    }

    func phase() -> ExchangePhase {
        readWhileAlive { CoreMapping.exchangePhase($0.phase()) } ?? lock.withLock { lastPhase }
    }

    func awaitPeer() async throws -> ContactExchangePrompt {
        do {
            let prompt = try await blocking(retrying: true) { try $0.waitForPeer() }
            return Self.prompt(prompt)
        } catch let error as TomiCoreError {
            release()
            throw ContactErrors.failure(of: error)
        }
    }

    func confirm(petname: String?, fullCodeCompared: Bool) async throws {
        do {
            try await blocking(retrying: false) {
                try $0.confirm(confirm: FfiContactConfirm(petname: petname, fullCodeCompared: fullCodeCompared))
            }
        } catch let error as TomiCoreError {
            // "Not the moment" (InvalidInput), a remote re-verification whose full code was not compared and the transient errors
            // leave the exchange alive: the caller may try again.
            if !survives(error) { release() }
            throw ContactErrors.failure(of: error)
        }
    }

    func awaitDone() async throws -> Contact {
        let contact: FfiContact
        do {
            contact = try await blocking(retrying: true) { try $0.waitDone() }
        } catch let error as TomiCoreError {
            release()
            throw ContactErrors.failure(of: error)
        }
        let domain = CoreMapping.contact(contact)
        release()
        return domain
    }

    func cancel() async {
        _ = try? await control.run { [self] in abort() }
    }

    /// Closes the channel at the relay (a network call) and releases the handle. Idempotent. Blocks: a background queue.
    private func abort() {
        let handle: FfiContactExchange?
        let sendCancel: Bool
        lock.lock()
        handle = exchange
        sendCancel = handle != nil && !cancelSent
        if sendCancel { cancelSent = true }
        lock.unlock()
        guard let handle else { return }
        if sendCancel { handle.cancel() }
        release()
    }

    private func release() {
        lock.lock()
        let handle = exchange
        exchange = nil
        lock.unlock()
        guard let handle else { return }
        // Keeps the last phase that was seen.
        let last = CoreMapping.exchangePhase(handle.phase())
        lock.withLock { lastPhase = last }
    }

    private func survives(_ error: TomiCoreError) -> Bool {
        ContactErrors.isTransient(error) || error.kind == .invalidInput || error.kind == .crypto(code: "full_code_required")
    }

    /// The snapshots answer at once; an exchange that is over has nothing to show.
    private func readWhileAlive<T>(_ read: (FfiContactExchange) -> T) -> T? {
        let handle = lock.withLock { exchange }
        guard let handle else { return nil }
        return read(handle)
    }

    /// Runs a blocking call of the exchange on `waits`; transient errors are tried again after 1, 2 and 4 s. Any error of the core is a
    /// `TomiCoreError`, and so is a failure that the bindings do not name (a panic of the core).
    private func blocking<T: Sendable>(
        retrying: Bool, _ body: @escaping @Sendable (FfiContactExchange) throws -> T
    ) async throws -> T {
        guard let handle = lock.withLock({ exchange }) else {
            // Released: the exchange is over (cancelled by the screen, or finished).
            throw TomiCoreError(.crypto(code: "pairing_cancelled"))
        }
        return try await waits.run {
            var attempt = 0
            while true {
                do {
                    return try body(handle)
                } catch let error as TomiError {
                    let mapped = CoreMapping.error(error)
                    guard retrying, ContactErrors.isTransient(mapped), attempt < PairingErrors.retryDelaysMs.count else {
                        throw mapped
                    }
                    Thread.sleep(forTimeInterval: Double(PairingErrors.retryDelaysMs[attempt]) / 1000)
                    attempt += 1
                } catch {
                    throw TomiCoreError(.internal, reason: "the core failed unexpectedly")
                }
            }
        }
    }

    /// The prompt of the core as the app's model. The record carries the codes in its description: it ends here.
    private static func prompt(_ p: FfiContactPrompt) -> ContactExchangePrompt {
        ContactExchangePrompt(
            verificationCode: VerificationCode(p.sas),
            safetyCode: SafetyCode(p.safetyCode),
            displayName: p.displayName,
            level: CoreMapping.verificationLevel(p.level),
            reverify: p.reverify,
            fullCodeRequired: p.fullCodeRequired,
            peerSpaceId: p.peerSpaceId,
            peerDeviceCount: Int(clamping: p.peerDeviceCount)
        )
    }
}
