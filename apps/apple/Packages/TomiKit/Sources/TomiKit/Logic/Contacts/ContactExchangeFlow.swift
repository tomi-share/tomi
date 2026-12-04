import Foundation
import Observation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/ui/contacts/{ContactExchangeFlow,AddContactViewModel}.kt (`AddContactState`,
// `AddContactMessages`, `PresentedNameInput`): the course of "Add a contact" and of "Verify again", with no UI in it.
//
// Deviation from Kotlin: Android runs the flow on the view model's coroutine scope and closes sessions on the application's scope.
// Here the flow is an `@Observable` object the screen holds in a `@State`; its work is `Task`s of its own, and a session is closed
// by a `Task` of its own too (`closed()` waits for those, for the tests), so that closing never depends on the screen being alive.

/// What the "Add a contact" screen shows (docs/contacts-direct-sharing.md 9, spec/contacts-v1.md 4.6). The steps, in order:
///
///     chooseMode -> [presentedName] -> [liveCall, remote only] -> chooseRole -> starting -> showCode ---+
///                                                                   |                                  |
///                                                                   +-> enterCode -> connecting -------+-> verify -> confirming -> done
///
/// Every code, the safety code and every name is wrapped or redacted: no state prints one, so a log line or a `"\(state)"` cannot leak
/// it. In a remote exchange no state carries a QR code or a link, and nothing on the screen copies or shares a code: it is read aloud,
/// nothing more.
public enum AddContactState: Equatable, Sendable {
    /// The number of steps ("Step 2 of 3").
    public static let totalSteps = 3

    /// Step 1: in person or on a live call. `checking`: the name this person presents is being looked up.
    case chooseMode(selected: VerificationLevel, checking: Bool)
    /// The name this person presents is not set yet: an exchange does not start without it. It is not the name of a device.
    /// `invalid`: what was typed cannot be used (nothing left once trimmed). `failure`: the core refused the name or could not store it.
    case presentedName(mode: VerificationLevel, invalid: Bool, saving: Bool, failure: ContactFailure?)
    /// Remote only: nothing is shown or typed before the person says they are on a live call with the other one.
    case liveCall(mode: VerificationLevel)
    /// Step 2: show a code, or enter the code of the other person.
    case chooseRole(mode: VerificationLevel)
    /// Step 2, joiner: the code is typed or scanned. A scan is offered in person only (`canScan`).
    case enterCode(mode: VerificationLevel, invalid: Bool, joining: Bool)
    /// Step 2, inviter: the channel is being opened at the relay.
    case starting(mode: VerificationLevel)
    /// Step 2, inviter: the code (and, in person, its QR code) is on screen until `deadline` (monotonic clock). `qr` is nil in a remote
    /// exchange, whatever the session says.
    case showCode(mode: VerificationLevel, code: SensitiveText, qr: SensitiveText?, deadline: ContinuousClock.Instant)
    /// Step 2, joiner: the code was accepted, the other person has not said hello yet.
    case connecting(mode: VerificationLevel)
    /// Step 3: the two people compare.
    case verify(AddContactVerify)
    /// Step 3: this side confirmed; the link exists once the other side did too.
    case confirming(mode: VerificationLevel)
    /// The link is stored. `reverified`: an existing link was verified again.
    case done(contact: Contact, reverified: Bool)
    /// The exchange is over without a link. `otherPerson`: the code was the one of somebody else than the contact being verified again.
    case failed(reason: ContactFailure, otherPerson: Bool)

    /// The number of the step among `totalSteps`, or nil for the screens that are not one of them.
    public var step: Int? {
        switch self {
        case .chooseMode: 1
        case .liveCall, .chooseRole, .enterCode, .starting, .showCode, .connecting: 2
        case .verify, .confirming: 3
        case .presentedName, .done, .failed: nil
        }
    }

    /// Scanning is offered in person only.
    public var canScan: Bool {
        if case let .enterCode(mode, _, _) = self { return mode == .inPerson }
        return false
    }
}

/// Step 3: what the two people compare. `displayName` is what the other person CLAIMS to be called. `petname` is what the name of the
/// contact starts as (the name of an existing contact, else the one they present, sanitised like any contact name). `fullCodeRequired`:
/// all 20 digits of `safetyCode` are read aloud and compared, and nothing can be confirmed before. `notice` is a refusal the exchange
/// survived (it is still open).
public struct AddContactVerify: Equatable, Sendable {
    public var mode: VerificationLevel
    /// The level the link will have if confirmed: the weaker of the two declared modes.
    public var level: VerificationLevel
    public var verificationCode: VerificationCode
    public var safetyCode: SafetyCode
    public var displayName: String
    public var petname: String
    public var reverify: Bool
    public var fullCodeRequired: Bool
    /// The relay both sides use, `host[:port]`, when this device knows it.
    public var relayAuthority: String?
    public var notice: ContactFailure?

    public init(
        mode: VerificationLevel, level: VerificationLevel, verificationCode: VerificationCode, safetyCode: SafetyCode,
        displayName: String, petname: String, reverify: Bool, fullCodeRequired: Bool, relayAuthority: String?,
        notice: ContactFailure? = nil
    ) {
        self.mode = mode
        self.level = level
        self.verificationCode = verificationCode
        self.safetyCode = safetyCode
        self.displayName = displayName
        self.petname = petname
        self.reverify = reverify
        self.fullCodeRequired = fullCodeRequired
        self.relayAuthority = relayAuthority
        self.notice = notice
    }
}

/// The words of a failed exchange: one per `ContactFailure` (`ContactMessages`), and one for a code that belongs to somebody else.
public enum AddContactMessages {
    public static func key(reason: ContactFailure, otherPerson: Bool) -> String {
        otherPerson ? "contact_add_error_other_person" : ContactMessages.key(of: reason)
    }
}

/// What a person may type as the name they present: 1 to 64 characters and 256 bytes (UTF-8), no control character (the core refuses
/// anything else).
public enum PresentedNameInput {
    public static let maxCharacters = 64
    public static let maxBytes = 256

    /// `raw` as it can be kept while typing: control characters removed, then cut so that it fits, never inside a character.
    public static func clamp(_ raw: String) -> String {
        var out = String.UnicodeScalarView()
        var bytes = 0
        var characters = 0
        for scalar in raw.unicodeScalars {
            if scalar.properties.generalCategory == .control { continue }
            let size = UTF8.width(scalar)
            if characters + 1 > maxCharacters || bytes + size > maxBytes { break }
            characters += 1
            bytes += size
            out.append(scalar)
        }
        return String(out)
    }

    /// The name to hand to the core, or nil when there is nothing left once trimmed.
    public static func submitted(_ raw: String) -> String? {
        let name = clamp(raw).trimmingCharacters(in: .whitespacesAndNewlines)
        return name.isEmpty ? nil : name
    }
}

/// The course of "Add a contact" (and of "Verify again" when `reverifyPeer` is given), free of any UI so that it can be tested; the
/// screen runs it and shows `state`.
///
/// Failures follow what the adapter does with the exchange (`RustContactExchange`):
/// - `ContactFailure.fullCodeRequired` at the confirmation leaves the exchange open: the comparison stays on screen;
/// - a network failure at the confirmation does NOT undo it: the core already stored this side's confirmation and sends it later, so the
///   flow stays on "waiting for the other person" and waits for the link (`awaitDone` retries transient errors itself);
/// - any failure of the wait for the other person, and any other failure of the confirmation, ends it. The session is then closed again
///   here (`discard`, idempotent: closing an exchange that is over does nothing), so that no path leaves a channel open at the relay.
///
/// Leaving (`abort`) or going back closes the session. Starting an exchange is never cancelled half way: the core runs it to its end, so
/// the session that comes back after the user left is closed at once instead of being lost.
///
/// `now`: the monotonic clock (the countdown of the code does not follow the clock of the device). `relayAuthority`: the relay of this
/// device, `host[:port]`, for the line that says both sides use the same one. `reverifyPeer`: the contact being verified again: the
/// screen says so, and a code of anybody else is refused (the core compares the anchors itself and answers `full_code_required` for a
/// remote re-verification). `discard`: closes a session at the relay without waiting; by default a `Task` of its own.
@MainActor
@Observable
public final class ContactExchangeFlow {
    public private(set) var state = AddContactState.chooseMode(selected: .inPerson, checking: false)

    /// What this person calls the contact being verified again, once the core told. Nil for a new contact. Not printed anywhere.
    public private(set) var targetName: String?

    public let reverifyPeer: String?

    @ObservationIgnored private let core: any ContactsCore
    @ObservationIgnored private let now: () -> ContinuousClock.Instant
    @ObservationIgnored private let customDiscard: ((any ContactExchangeSession) -> Void)?
    @ObservationIgnored private let relayAuthority: () async -> String?

    /// Bumped by every action that starts or abandons a piece of work: a late answer of an earlier one is dropped.
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var aborted = false
    @ObservationIgnored private var session: (any ContactExchangeSession)?
    @ObservationIgnored private var job: Task<Void, Never>?
    @ObservationIgnored private var lookup: Task<Void, Never>?
    @ObservationIgnored private var closing: [Task<Void, Never>] = []
    /// The mode of the exchange being prepared.
    @ObservationIgnored private var chosen = VerificationLevel.inPerson

    public init(
        core: any ContactsCore,
        now: @escaping () -> ContinuousClock.Instant = { ContinuousClock.now },
        relayAuthority: @escaping () async -> String? = { nil },
        reverifyPeer: String? = nil,
        discard: ((any ContactExchangeSession) -> Void)? = nil
    ) {
        self.core = core
        self.now = now
        self.relayAuthority = relayAuthority
        self.reverifyPeer = reverifyPeer
        customDiscard = discard
    }

    // MARK: Actions

    /// Looks up the contact being verified again, when the screen appears. A screen that went away (`abort()`) and comes back (a
    /// notification, a deep link, the Mac popover closing and opening again) starts over from the first step: the flow never stays dead.
    public func start() {
        if aborted {
            aborted = false
            generation += 1
            lookup = nil
            state = .chooseMode(selected: chosen, checking: false)
        }
        guard let peer = reverifyPeer, lookup == nil else { return }
        lookup = Task { [weak self] in
            guard let self else { return }
            // The title stays generic when the contact cannot be read.
            if let contact = try? await core.contact(peer: peer) { targetName = contact.petname }
        }
    }

    public func selectMode(_ level: VerificationLevel) {
        guard case let .chooseMode(_, checking) = state, !checking else { return }
        state = .chooseMode(selected: level, checking: false)
    }

    /// "Continue" of step 1: the name this person presents is needed before anything else.
    public func continueFromMode() {
        guard case let .chooseMode(selected, checking) = state, !checking else { return }
        chosen = selected
        let mode = selected
        generation += 1
        let gen = generation
        state = .chooseMode(selected: selected, checking: true)
        launchWork { [self] in
            let name: String?
            do {
                name = try await core.presentedName()
            } catch is CancellationError {
                return
            } catch {
                fail(gen, nil, reasonOf(error))
                return
            }
            publish(gen, name == nil ? .presentedName(mode: mode, invalid: false, saving: false, failure: nil) : afterName(mode))
        }
    }

    /// Saves the name this person presents (`PresentedNameInput`); the exchange goes on once the core stored it.
    public func savePresentedName(_ raw: String) {
        guard case let .presentedName(mode, _, saving, failure) = state, !saving else { return }
        guard let name = PresentedNameInput.submitted(raw) else {
            state = .presentedName(mode: mode, invalid: true, saving: false, failure: failure)
            return
        }
        generation += 1
        let gen = generation
        state = .presentedName(mode: mode, invalid: false, saving: true, failure: nil)
        launchWork { [self] in
            do {
                try await core.setPresentedName(name)
            } catch is CancellationError {
                return
            } catch {
                publish(gen, .presentedName(mode: mode, invalid: false, saving: false, failure: reasonOf(error)))
                return
            }
            publish(gen, afterName(mode))
        }
    }

    /// "I'm on a call": only now can a code be shown or typed in a remote exchange.
    public func confirmLiveCall() {
        guard case let .liveCall(mode) = state else { return }
        generation += 1
        state = .chooseRole(mode: mode)
    }

    /// "Show my code": this device invites, the other person types or scans.
    public func showMyCode() {
        guard case let .chooseRole(mode) = state else { return }
        generation += 1
        let gen = generation
        state = .starting(mode: mode)
        launchWork { [self] in
            let made: (any ContactExchangeSession)?
            do {
                made = try await create(gen) { try await self.core.startInvite(mode: mode) }
            } catch {
                failToStart(gen, mode, reasonOf(error))
                return
            }
            guard let made else { return }
            session = made
            guard let code = made.code() else {
                fail(gen, made, .unexpected)
                return
            }
            // A remote exchange has no QR code and no link: nothing of the kind reaches the screen, whatever the session answers.
            let qr = mode == .inPerson ? made.qr() : nil
            publish(gen, .showCode(mode: mode, code: code, qr: qr, deadline: now().advanced(by: .milliseconds(made.expiresInMs()))))
            await drive(made, gen, mode)
        }
    }

    /// "Enter their code": the code is typed (or scanned, in person).
    public func enterCode() {
        guard case let .chooseRole(mode) = state else { return }
        generation += 1
        state = .enterCode(mode: mode, invalid: false, joining: false)
    }

    /// The code was typed. Nothing is joined unless the person pressed "Connect".
    public func submitCode(_ text: SensitiveText) {
        join(text)
    }

    /// The code was read from a QR code. Scanning exists in person only: in a remote exchange this does nothing.
    public func submitScanned(_ text: SensitiveText) {
        guard state.canScan else { return }
        join(text)
    }

    /// "Identical". `petname` is what the person calls the contact, `fullCodeCompared` their tick on "I compared all 20 digits". Nothing is
    /// sent to the core when the full code is required and not ticked (the screen does not even enable the button).
    public func confirm(petname: String, fullCodeCompared: Bool) {
        guard case let .verify(current) = state, let open = session, let name = PetnameInput.submitted(petname) else { return }
        if current.fullCodeRequired && !fullCodeCompared {
            var noted = current
            noted.notice = .fullCodeRequired
            state = .verify(noted)
            return
        }
        generation += 1
        let gen = generation
        state = .confirming(mode: current.mode)
        launchWork { [self] in
            do {
                try await open.confirm(petname: name, fullCodeCompared: fullCodeCompared)
            } catch is CancellationError {
                return
            } catch {
                let reason = reasonOf(error)
                switch reason {
                case .fullCodeRequired:
                    // The exchange survives this (the adapter keeps it): the comparison stays, with the reason.
                    var noted = current
                    noted.notice = reason
                    publish(gen, .verify(noted))
                    return
                case .network:
                    // The core stored the confirmation before the network failed and sends it later: this side HAS confirmed, so it
                    // waits for the link.
                    break
                default:
                    fail(gen, open, reason)
                    return
                }
            }
            let contact: Contact
            do {
                contact = try await open.awaitDone()
            } catch is CancellationError {
                return
            } catch {
                fail(gen, open, reasonOf(error))
                return
            }
            // The adapter released the session when the link was stored.
            if gen == generation { session = nil }
            publish(gen, .done(contact: contact, reverified: current.reverify || reverifyPeer != nil))
        }
    }

    /// "Different": the codes do not match. Nothing was given to anybody; the exchange is closed.
    public func different() {
        guard case .verify = state else { return }
        generation += 1
        fail(generation, session, .wrongCode)
    }

    /// The system back or a "Cancel": one step back, with any open session closed. False when there is nowhere to go back to (the screen
    /// leaves). True and nothing done while this side's confirmation is out (`confirming`).
    public func back() -> Bool {
        let target: AddContactState
        switch state {
        case .chooseMode, .done:
            return false
        case .confirming:
            // This side's confirmation went out: back is ignored for the short wait, the "Cancel" button and the close button still leave.
            return true
        case .presentedName, .liveCall, .chooseRole, .failed:
            target = .chooseMode(selected: chosen, checking: false)
        case .enterCode, .starting, .showCode, .connecting, .verify:
            target = .chooseRole(mode: chosen)
        }
        generation += 1
        job?.cancel()
        closeSession()
        state = target
        return true
    }

    /// "Try again" after a failure: from the start, so that the name and the live-call checks are made again.
    public func retry() {
        guard case .failed = state else { return }
        generation += 1
        state = .chooseMode(selected: chosen, checking: false)
    }

    /// The screen is left: nothing is waited for any more and the open session is closed at the relay.
    public func abort() {
        aborted = true
        generation += 1
        job?.cancel()
        job = nil
        lookup?.cancel()
        closeSession()
    }

    /// Waits for the sessions that were closed to be closed (for the tests: closing is a `Task` of its own).
    public func closed() async {
        for task in closing { await task.value }
    }

    // MARK: Plumbing

    private func join(_ text: SensitiveText) {
        guard case let .enterCode(mode, _, joining) = state, !joining else { return }
        if text.isBlank {
            state = .enterCode(mode: mode, invalid: true, joining: false)
            return
        }
        generation += 1
        let gen = generation
        state = .enterCode(mode: mode, invalid: false, joining: true)
        launchWork { [self] in
            let made: (any ContactExchangeSession)?
            do {
                made = try await create(gen) { try await self.core.join(codeOrLink: text, mode: mode) }
            } catch {
                let reason = reasonOf(error)
                // A code or a link that cannot be read (a pairing code, a link of another relay...) consumed nothing: the person can fix it.
                if reason == .invalidCode {
                    publish(gen, .enterCode(mode: mode, invalid: true, joining: false))
                } else {
                    failToStart(gen, mode, reason)
                }
                return
            }
            guard let made else { return }
            session = made
            publish(gen, .connecting(mode: mode))
            await drive(made, gen, mode)
        }
    }

    private func afterName(_ mode: VerificationLevel) -> AddContactState {
        mode == .remote ? .liveCall(mode: mode) : .chooseRole(mode: mode)
    }

    private func launchWork(_ block: @escaping @MainActor () async -> Void) {
        job = Task { await block() }
    }

    private func publish(_ gen: Int, _ next: AddContactState) {
        if gen == generation && !aborted { state = next }
    }

    /// Opens a session with `make`. It is never cancelled half way: if the screen went away or the person went back meanwhile, the session
    /// that comes back is closed here and nil is returned. A failure of `make` is thrown.
    private func create(
        _ gen: Int, _ make: @escaping @MainActor () async throws -> any ContactExchangeSession
    ) async throws -> (any ContactExchangeSession)? {
        // A task of its own does not inherit the cancellation of this one, and awaiting it is not interrupted by it either.
        let made = try await Task { try await make() }.value
        if Task.isCancelled || gen != generation || aborted {
            discard(made)
            return nil
        }
        return made
    }

    /// Waits for the other person to say hello, then puts the comparison on screen.
    private func drive(_ open: any ContactExchangeSession, _ gen: Int, _ mode: VerificationLevel) async {
        let prompt: ContactExchangePrompt
        do {
            prompt = try await open.awaitPeer()
        } catch is CancellationError {
            return
        } catch {
            fail(gen, open, reasonOf(error))
            return
        }
        if gen != generation || aborted {
            discard(open)
            return
        }
        if let reverifyPeer, prompt.peerSpaceId != reverifyPeer {
            // Somebody else's code: the link being verified again is not touched, and nothing is confirmed.
            fail(gen, open, .wrongCode, otherPerson: true)
            return
        }
        // An existing contact keeps its name, whether or not this was opened for it (confirming with the name they present would rename
        // it). Not a contact (yet): the name they present is the start.
        let known = (try? await core.contact(peer: prompt.peerSpaceId))?.petname
        let relay = await relayAuthority()
        publish(
            gen,
            .verify(AddContactVerify(
                mode: mode,
                level: prompt.level,
                verificationCode: prompt.verificationCode,
                safetyCode: prompt.safetyCode,
                displayName: prompt.displayName,
                petname: PetnameInput.clamp(known ?? prompt.displayName).trimmingCharacters(in: .whitespacesAndNewlines),
                reverify: prompt.reverify,
                fullCodeRequired: prompt.fullCodeRequired,
                relayAuthority: relay
            ))
        )
    }

    /// A failure before any session exists. Without a name the person is asked for one; anything else ends the attempt.
    private func failToStart(_ gen: Int, _ mode: VerificationLevel, _ reason: ContactFailure) {
        if reason == .presentedNameRequired {
            publish(gen, .presentedName(mode: mode, invalid: false, saving: false, failure: nil))
        } else {
            fail(gen, nil, reason)
        }
    }

    /// The attempt is over without a link: `open` (when there is one) is closed again, and the reason is shown unless a newer action took
    /// over.
    private func fail(_ gen: Int, _ open: (any ContactExchangeSession)?, _ reason: ContactFailure, otherPerson: Bool = false) {
        if let open {
            if let current = session, current === open { session = nil }
            discard(open)
        }
        publish(gen, .failed(reason: reason, otherPerson: otherPerson))
    }

    private func closeSession() {
        let open = session
        session = nil
        if let open { discard(open) }
    }

    private func discard(_ open: any ContactExchangeSession) {
        if let customDiscard {
            customDiscard(open)
        } else {
            closing.append(Task { await open.cancel() })
        }
    }

    private func reasonOf(_ error: Error) -> ContactFailure {
        (error as? ContactFailure) ?? .unexpected
    }
}
