import Foundation
import Observation

// Port of ContactsViewModel.kt and ContactSheetViewModel.kt (apps/android/app/src/main/java/eu/shaffe/tomi/ui/contacts/).
//
// Deviation from Kotlin: Android combines `Flow`s of the core into a `StateFlow`. Here the state is `ContactsCore.state`
// (`ContactsState`, observed by SwiftUI), and `ui` is computed from it on each read, so a view that reads it follows every change of the
// core. The names stay in memory of the screen only; nothing here logs one (golden rule 3).

/// What the contact list shows. `loaded` is false until the core has answered once (an empty list is not a list that is still loading).
public struct ContactsUiState: Sendable, Hashable {
    public var loaded = false
    public var query = ""
    public var filter = ContactFilter.all
    public var model = ContactListModel.empty
    /// Requests that wait for an answer (the "N pending requests" row).
    public var pendingRequests = 0

    public init(
        loaded: Bool = false, query: String = "", filter: ContactFilter = .all, model: ContactListModel = .empty,
        pendingRequests: Int = 0
    ) {
        self.loaded = loaded
        self.query = query
        self.filter = filter
        self.model = model
        self.pendingRequests = pendingRequests
    }

    /// The address book has no contact at all, whatever the filter and the search.
    public var noContacts: Bool { loaded && model.counts.all == 0 }
}

/// The contact list: the core's contacts, the search and the filter of the person. It asks the core for nothing when it opens: the core
/// reads the device sets itself after each sync.
@MainActor
@Observable
public final class ContactsViewModel {
    private let core: any ContactsCore
    public var query = ""
    public var filter = ContactFilter.all

    public init(core: any ContactsCore) {
        self.core = core
    }

    public var ui: ContactsUiState {
        let state = core.state
        return ContactsUiState(
            loaded: state.loaded,
            query: query,
            filter: filter,
            model: ContactListLogic.build(state.contacts, filter: filter, query: query),
            pendingRequests: ContactListLogic.pendingRequests(state.requests)
        )
    }
}

/// What the page of one contact shows.
public struct ContactSheetState: Sendable, Hashable {
    /// False until the core has answered once.
    public var loaded = false
    /// The contact; nil once it is gone (removed here or on another device of this person).
    public var contact: Contact?
    /// The offers sent to this contact, newest first.
    public var offers: [OutgoingOffer] = []
    /// An action that talks to the relay is running: the buttons wait.
    public var busy = false
    /// The contact was there and is not any more: the page has nothing left to show. A contact that never was there is not "gone".
    public var gone = false
    /// The "Send" button is shown: the picker of the send screen would let this contact be chosen right now (the relay offers contacts
    /// and the link works, `RecipientLogic.canChoose`).
    public var canSend = false

    public init(
        loaded: Bool = false, contact: Contact? = nil, offers: [OutgoingOffer] = [], busy: Bool = false, gone: Bool = false,
        canSend: Bool = false
    ) {
        self.loaded = loaded
        self.contact = contact
        self.offers = offers
        self.busy = busy
        self.gone = gone
        self.canSend = canSend
    }
}

/// What the page tells the person after an action that did not go through. `sequence` makes two failures in a row different values, so
/// that a screen that watches `ContactSheetViewModel.failure` shows the second one too.
public struct ContactSheetFailure: Sendable, Hashable {
    /// The key of the message (`ContactMessages`).
    public var messageKey: String
    public var sequence: Int
}

/// The page of one contact (`peer` is its space id: an identifier, never printed). It reads the contact and the offers sent to it from the
/// core, and runs every action of the page. A failed action is a message (`ContactMessages`), never a crash.
@MainActor
@Observable
public final class ContactSheetViewModel {
    private let core: any ContactsCore
    public let peer: String

    /// An action that talks to the relay is running.
    public private(set) var busy = false
    /// The last action that did not go through; nil until one fails.
    public private(set) var failure: ContactSheetFailure?

    /// Whether the contact was listed at least once: only then does its absence mean that it was removed. Not observed: it follows what
    /// `ui` reads and is not itself something a view draws.
    @ObservationIgnored private var wasPresent: Bool
    @ObservationIgnored private var failures = 0

    public init(core: any ContactsCore, peer: String) {
        self.core = core
        self.peer = peer
        wasPresent = core.state.contacts.contains { $0.peerSpaceId == peer }
    }

    public var ui: ContactSheetState {
        let state = core.state
        let contact = state.contacts.first { $0.peerSpaceId == peer }
        if contact != nil { wasPresent = true }
        return ContactSheetState(
            loaded: state.loaded,
            contact: contact,
            offers: state.outgoingOffers.filter { $0.peerSpaceId == peer },
            busy: busy,
            gone: wasPresent && contact == nil,
            canSend: contact.map { RecipientLogic.canChoose($0, offered: state.available) } ?? false
        )
    }

    /// The device set of this contact may have changed (it decides who can receive files): read it again. Silent, like the list.
    public func refresh() async {
        _ = try? await core.refreshDevices(peer: peer)
    }

    public func rename(_ name: String) async {
        guard let petname = PetnameInput.submitted(name) else { return }
        await act { _ = try await self.core.rename(peer: self.peer, petname: petname) }
    }

    public func setFavourite(_ favourite: Bool) async {
        await act { _ = try await self.core.setFavourite(peer: self.peer, favourite: favourite) }
    }

    /// Closes the link at the relay (needs the network). The page goes away by itself when the core no longer lists the contact.
    public func remove() async {
        await act { try await self.core.remove(peer: self.peer) }
    }

    /// Removes the contact and refuses any new exchange with it. The core flags the contact first: a block that cannot reach the relay
    /// fails and leaves it listed as blocked, and blocking again is the retry. There is no unblock here: from this screen it could only
    /// undo a block that is half done.
    public func block() async {
        await act { try await self.core.block(peer: self.peer) }
    }

    /// Takes a sent offer back, while the recipient has not answered.
    public func withdraw(_ offerId: String) async {
        await act { try await self.core.withdraw(offerId: offerId) }
    }

    /// Clears a finished sent offer from this device's list. The recipient's copy is never touched.
    public func dismissOffer(_ offerId: String) async {
        await act { try await self.core.dismissOffer(offerId: offerId) }
    }

    /// One action at a time: a second tap while the first talks to the relay does nothing.
    private func act(_ block: () async throws -> Void) async {
        if busy { return }
        busy = true
        defer { busy = false }
        do {
            try await block()
        } catch is CancellationError {
            // The screen left: nothing to tell.
        } catch {
            failures += 1
            failure = ContactSheetFailure(messageKey: ContactMessages.key(of: error), sequence: failures)
        }
    }
}
