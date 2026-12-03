import Foundation
import Observation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/ui/contacts/RequestsViewModel.kt (`RequestCardState`, `RequestsUiState`,
// `RequestFailure`). Same deviation as the other contacts view models: the state is `ContactsCore.state`, observed, and `ui` is computed
// from it on each read; the actions are `async` methods the screen wraps in a `Task`.

/// One open request, with what the card needs to draw it and to enable its buttons. Printing it prints no name (the request is redacted).
public struct RequestCardState: Equatable, Sendable {
    public var request: ContactRequest
    /// The card is expanded: it shows the files, the warnings and the buttons.
    public var expanded: Bool
    /// The box "Keep them for ... only" is ticked. Never true for a request without a suggestion.
    public var keep: Bool
    /// A call of this screen is running for it.
    public var working: Bool
    /// The link with the sender is suspended: nothing is accepted from them.
    public var contactSuspended: Bool

    public init(request: ContactRequest, expanded: Bool, keep: Bool, working: Bool, contactSuspended: Bool) {
        self.request = request
        self.expanded = expanded
        self.keep = keep
        self.working = working
        self.contactSuspended = contactSuspended
    }

    public var warnings: [RequestWarning] { RequestLogic.warnings(request) }
    public var canAccept: Bool { RequestLogic.canAccept(request, contactSuspended: contactSuspended, working: working) }
    public var canRefuse: Bool { RequestLogic.canRefuse(request, working: working) }
    public var canBlock: Bool { RequestLogic.canBlock(request, working: working) }
}

/// What the Requests screen shows. `loaded` is false until the core has answered once.
public struct RequestsUiState: Equatable, Sendable {
    public var loaded = false
    /// The requests that wait for an answer or are being accepted, newest first.
    public var open: [RequestCardState] = []
    /// The answered ones, newest first, each with its "Clear".
    public var answered: [ContactRequest] = []
    /// The requests waiting for an answer (the chip of the title).
    public var pendingCount = 0

    public init(loaded: Bool = false, open: [RequestCardState] = [], answered: [ContactRequest] = [], pendingCount: Int = 0) {
        self.loaded = loaded
        self.open = open
        self.answered = answered
        self.pendingCount = pendingCount
    }
}

/// What the screen tells the person after an action that did not go through (the key of the message; `sequence` makes two failures in a
/// row different values).
public struct RequestFailure: Equatable, Sendable {
    public var messageKey: String
    public var sequence: Int
}

/// The Requests screen: what the core holds, and the person's answers. The recipient accepts or refuses EVERY transfer: there is no
/// "accept all" and no auto-accept, and nothing is shown of the content before consent (the names, sizes and count come from the capped
/// envelope).
///
/// A failed call is a message (`RequestLogic.failureMessage`), never a crash, and leaves the request where the core left it: a request
/// that another device is accepting (`ContactFailure.claimed`) stays, and one whose import failed on the network is pending again
/// (nothing is left behind). Nothing here logs a name (golden rule 3).
@MainActor
@Observable
public final class RequestsViewModel {
    private let core: any ContactsCore
    /// The card the person opened, the boxes they ticked, the requests a call is running for.
    public private(set) var chosen: String?
    public private(set) var kept: Set<String> = []
    public private(set) var working: Set<String> = []
    public private(set) var failure: RequestFailure?
    @ObservationIgnored private var failures = 0

    public init(core: any ContactsCore) {
        self.core = core
    }

    public var ui: RequestsUiState {
        let state = core.state
        let suspended = Set(state.contacts.filter { $0.state == .suspended }.map(\.peerSpaceId))
        let open = RequestLogic.open(state.requests)
        let expanded = RequestLogic.expandedId(open, chosen: chosen)
        let cards = open.map { request in
            RequestCardState(
                request: request,
                expanded: request.offerId == expanded,
                keep: RequestLogic.keepApplies(request, ticked: kept.contains(request.offerId)),
                working: working.contains(request.offerId),
                contactSuspended: request.from.map { suspended.contains($0.peerSpaceId) } ?? false
            )
        }
        return RequestsUiState(
            loaded: state.loaded,
            open: cards,
            answered: RequestLogic.answered(state.requests),
            pendingCount: RequestLogic.pendingCount(state.requests)
        )
    }

    /// The person opened a collapsed card: it expands and the one that was open collapses.
    public func expand(_ offerId: String) {
        chosen = offerId
    }

    /// The box "Keep them for ... only" of a card. Ticking has an effect only for a request whose sender suggested a keep time.
    public func setKeep(_ offerId: String, _ keep: Bool) {
        if keep { kept.insert(offerId) } else { kept.remove(offerId) }
    }

    /// Accepts: the files become an ordinary item of this person's space. With `keep` false, which is the default, the item never
    /// expires; the sender's suggestion is applied only when the box was ticked and the sender suggested one.
    public func accept(_ offerId: String) async {
        guard let card = ui.open.first(where: { $0.request.offerId == offerId }), card.canAccept else { return }
        // Already false for a request with no suggestion, and for one the person did not tick: the default is no expiry.
        let keep = card.keep
        await act(offerId) { _ = try await self.core.accept(offerId: offerId, keep: keep) }
    }

    /// Refuses: the sender reads "not accepted" and nothing else.
    public func refuse(_ offerId: String) async {
        await act(offerId) { try await self.core.refuse(offerId: offerId) }
    }

    /// Refuses the request, then blocks its sender (removes the contact and refuses any new exchange with it). The refusal comes first so
    /// that the sender reads "not accepted" even if the block cannot reach the relay; a refusal that fails is not a reason to keep the
    /// block from going through, because removing the link closes the request all the same. A block that fails is the message of the
    /// failure, and the contact is then listed as blocked (the core sets the flag first): blocking again, from its page, retries.
    public func block(_ offerId: String) async {
        guard let card = ui.open.first(where: { $0.request.offerId == offerId }), card.canBlock,
              let peer = card.request.from?.peerSpaceId else { return }
        await act(offerId) {
            do {
                try await self.core.refuse(offerId: offerId)
            } catch is CancellationError {
                throw CancellationError()
            } catch {
                // Closed with the link below.
            }
            try await self.core.block(peer: peer)
        }
    }

    /// Forgets an answered request.
    public func dismiss(_ offerId: String) async {
        await act(offerId) { try await self.core.dismiss(offerId: offerId) }
    }

    /// One call at a time per request: a second tap while the first runs does nothing. Other requests stay answerable meanwhile.
    private func act(_ offerId: String, _ block: () async throws -> Void) async {
        if working.contains(offerId) { return }
        working.insert(offerId)
        defer { working.remove(offerId) }
        do {
            try await block()
        } catch is CancellationError {
            // The screen left: nothing to tell.
        } catch {
            failures += 1
            failure = RequestFailure(messageKey: RequestLogic.failureMessage(error), sequence: failures)
        }
    }
}
