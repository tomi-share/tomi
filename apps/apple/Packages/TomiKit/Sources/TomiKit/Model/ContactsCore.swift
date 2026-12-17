import Foundation
import Observation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/core/ContactsCore.kt: contacts and direct sharing of the core, as the UI sees
// them (spec/contacts-v1.md, docs/contacts-direct-sharing.md): the exchange of two people, their contacts, and the files they send each
// other. Reached through `TomiCore.contacts`.
//
// The implementation is `TomiRuntime.RustContacts` over the Rust core; the tests and the previews use `FakeContactsCore`. The core owns
// everything that matters (keys, codes, sealed offers, relay): nothing here is cryptography or protocol, and no key crosses this
// boundary.
//
// Deviation from Kotlin: Android exposes `Flow`s (`contacts`, `requests`, `outgoingOffers`, `available`) that re-read on every change
// of the core. Swift observes a state object, like `CoreState`: `ContactsState` is filled by the adapter after every change the core
// announces (the same read as the feed), and what a screen shows is read from it.

/// What the UI observes about contacts. Updated on the main actor by the core adapter after every change.
@MainActor
@Observable
public final class ContactsState {
    /// Whether the relay offers contacts. False on a relay without the feature, before a session told, in the demo and outside a space:
    /// hide the contacts then.
    public var available = false
    /// The contacts, ordered by name. Empty while `available` is false. A failed read keeps the last list.
    public var contacts: [Contact] = []
    /// The offers this device holds, newest first (waiting, being accepted, answered). Empty while `available` is false.
    public var requests: [ContactRequest] = []
    /// The offers this person sent, newest first, from any of their devices. Empty while `available` is false.
    public var outgoingOffers: [OutgoingOffer] = []
    /// The first reading is done (an empty list is not a list that is still loading).
    public var loaded = false

    public init() {}
}

/// Contacts and direct sharing. Contract notes:
///
/// - A contact is another person's space. The recipient accepts every transfer: nothing is imported before `accept`, and a sender only
///   ever reads "not accepted" (`OfferState.notAccepted`), never whether it was a refusal.
/// - An offer carries files, a message (title, text, link) or both.
/// - Hidden content goes hidden or not at all: by its own calls (`sendOffer` with `secret`, `sendItem` with `hidden`), only to a contact whose
///   Tomi reads it (`Contact.canSendHidden`, else `ContactFailure.hiddenNotSupported`), and only after the screen confirmed it with the name
///   of the contact and authenticated the person. "After reading" is never sent to a contact (`ContactFailure.hiddenNotAllowed`).
/// - Every call throws `ContactFailure` and nothing else; any other error of this type is a bug. Cancelling the caller never cancels
///   what created something at the relay (an exchange, an offer): it runs to its end (`startInvite`, `join`, `sendOffer`, `accept`...).
@MainActor
public protocol ContactsCore: AnyObject {
    var state: ContactsState { get }

    /// The name this person presents in an exchange, nil until one is set (an exchange does not start without it).
    func presentedName() async throws -> String?

    /// Sets the name this person presents (1 to 64 characters, no control character).
    func setPresentedName(_ name: String) async throws

    /// Starts an exchange as the inviter: this device shows a code (and, in person, a link or QR code) that the other person types or
    /// scans. `mode` is how the comparison is made: a remote one shows no link and no QR code. Failures: `.presentedNameRequired`,
    /// `.exchangeBusy`, `.channelLimit`, `.network`... The caller owns the session: `cancel()` when the screen closes before the end.
    func startInvite(mode: VerificationLevel) async throws -> any ContactExchangeSession

    /// Joins the exchange of the person who shows `codeOrLink` (a typed code or a link). A link never starts anything by itself: call
    /// this when the user pressed "Add". `.invalidCode` for a code or link that cannot be read (nothing consumed).
    func join(codeOrLink: SensitiveText, mode: VerificationLevel) async throws -> any ContactExchangeSession

    /// One contact by its space (`.contactNotFound`).
    func contact(peer: String) async throws -> Contact

    /// The contacts last sent to, most recent first, at most `limit`.
    func recent(limit: Int) async throws -> [Contact]

    /// Renames a contact (1 to 255 bytes, no control character). Shared with the other devices of this person.
    func rename(peer: String, petname: String) async throws -> Contact

    /// Marks or unmarks a favourite. Local only.
    func setFavourite(peer: String, favourite: Bool) async throws -> Contact

    /// Reads the device sets of the contacts that need it again (a "refresh" gesture).
    func refreshAll() async throws

    /// Reads the device set of one contact again.
    func refreshDevices(peer: String) async throws -> Contact

    /// Removes a contact: the link is closed at the relay, its pending offers withdrawn and its open requests closed. Needs the network.
    func remove(peer: String) async throws

    /// Removes a contact AND refuses every new exchange with it (a local flag). The flag is set first, so a block that cannot reach the
    /// relay fails with the contact still listed and `Contact.blocked` true: blocking again retries the removal at the relay.
    func block(peer: String) async throws

    /// Lifts the block: a new exchange is allowed again (the link itself is not restored).
    func unblock(peer: String) async throws

    /// Sends `files` to a contact and returns the id of the offer. The files are read before this returns (the app may delete its staged
    /// copies after); the recipient is asked once the upload is done. `keep` is a suggestion the recipient may follow (1 second to 30
    /// days): it never expires or erases their copy. Runs to its end even if the caller goes away. After a network failure the offer
    /// stays `OfferState.uploading` and goes on at the next sync. `message` (title, text, link) goes with the files, or alone when there
    /// are none; an offer with neither is `.fileInvalid`, a message over its limits `.tooLarge`, and a contact whose Tomi takes files
    /// only `.filesOnly`. `secret`: the content is hidden. It is sent as such, or refused (`.hiddenNotSupported`): never unhidden instead.
    /// The caller has confirmed it and authenticated the person first. No default: only the caller can tell the core.
    func sendOffer(peer: String, files: [OfferFile], keep: Duration?, message: OfferMessage, secret: Bool) async throws -> String

    /// Forwards an item of the feed to a contact: its title, text and link with its files (same rules as `sendOffer`). `hidden`: the person
    /// confirmed that a hidden item goes to this contact, and authenticated. A hidden item without it is `.hiddenNotAllowed`.
    func sendItem(peer: String, itemId: String, hidden: Bool) async throws -> String

    /// Takes an offer back while the recipient has not accepted it (`.claimed`, `.closed`).
    func withdraw(offerId: String) async throws

    /// Clears a finished sent offer (accepted, not accepted, withdrawn, failed) from this device's list, so that old cards do not pile
    /// up. Local only: nothing is sent to the relay or the recipient, whose copy is never touched, and the person's other devices keep
    /// their own list. An offer still uploading or waiting for an answer is `.notFinished` (withdraw it first); so is a withdrawn one
    /// whose withdrawal the core has not settled at the relay yet; an unknown one is `.offerNotFound`. `OutgoingOffer.dismissable` says
    /// in advance which case an offer is in: a screen offers "Clear" only when it is true.
    func dismissOffer(offerId: String) async throws

    /// Reads the inbox and applies it (a "refresh" gesture or a wake). No file is downloaded. An unreachable relay is not an error
    /// (`offline`).
    func syncInbox() async throws -> InboxReport

    /// Accepts a request: imports its files as an ordinary item of this person's space and returns the id of that item. `keep` applies
    /// the sender's suggested keep time as an expiry; without it the item never expires. Runs to its end even if the caller goes away.
    /// After a network failure the request is pending again and nothing is left behind.
    func accept(offerId: String, keep: Bool) async throws -> String

    /// Refuses a request: the sender reads "not accepted" and nothing else.
    func refuse(offerId: String) async throws

    /// Forgets an answered request (accepted, refused, expired).
    func dismiss(offerId: String) async throws
}

/// One contact exchange, from the code to the link, for the inviter (`ContactsCore.startInvite`) and the joiner (`ContactsCore.join`)
/// alike. The core drives nothing by itself: the awaiting calls below ARE the driver.
///
///     inviter: code() / qr() on screen -> awaitPeer() -> prompt on screen -> [user compares] confirm() -> awaitDone()
///     joiner:  awaitPeer() -> prompt on screen -> [user compares] confirm() -> awaitDone()   [user: "Cancel" or leaves: cancel()]
///
/// The awaiting calls wait for the network and for the other person (minutes at most). Failures are `ContactFailure`; after
/// `.fullCodeRequired` and an unreadable input the exchange is still usable, after any other failure it is over.
public protocol ContactExchangeSession: AnyObject, Sendable {
    /// The level this side declared.
    var mode: VerificationLevel { get }

    /// Identifier of the channel at the relay (not secret).
    var channelId: String { get }

    /// The code to show (`4821-crayon-renard`); nil for the joiner and once the exchange is over. Read aloud in a remote exchange. Never
    /// copied.
    func code() -> SensitiveText?

    /// What to draw as a QR code, exactly as it is; nil in a remote exchange, for the joiner and once the exchange is over.
    func qr() -> SensitiveText?

    /// Milliseconds left before the relay drops the channel if nobody used the code (never negative).
    func expiresInMs() -> Int64

    /// Where the exchange is. Answers at once.
    func phase() -> ExchangePhase

    /// Until the codes can be compared. `.expired` when the code ran out.
    func awaitPeer() async throws -> ContactExchangePrompt

    /// The user compared the codes and confirmed. `petname` is what this person calls the contact (nil: the name they present).
    /// `fullCodeCompared`: the user compared all 20 digits, required when `ContactExchangePrompt.fullCodeRequired` (`.fullCodeRequired`
    /// otherwise, and the exchange stays usable). Nothing is sent but this side's confirmation: the link exists only when both
    /// confirmed (`awaitDone`).
    func confirm(petname: String?, fullCodeCompared: Bool) async throws

    /// Until the link is stored, and returns the contact.
    func awaitDone() async throws -> Contact

    /// The user refused or left the screen. Closes the channel at the relay and wipes the session. Safe to call at any time, more than
    /// once.
    func cancel() async
}

/// The contacts of a core that has none: the default of a `TomiCore` (tests, previews), and the demo's. `state.available` stays false
/// and every call fails with `ContactFailure.unavailable`.
@MainActor
public final class UnavailableContacts: ContactsCore {
    public static let shared = UnavailableContacts()

    public let state = ContactsState()

    public init() {
        state.loaded = true
    }

    private func unavailable() -> ContactFailure { .unavailable }

    public func presentedName() async throws -> String? { throw unavailable() }
    public func setPresentedName(_ name: String) async throws { throw unavailable() }
    public func startInvite(mode: VerificationLevel) async throws -> any ContactExchangeSession { throw unavailable() }
    public func join(codeOrLink: SensitiveText, mode: VerificationLevel) async throws -> any ContactExchangeSession { throw unavailable() }
    public func contact(peer: String) async throws -> Contact { throw unavailable() }
    public func recent(limit: Int) async throws -> [Contact] { throw unavailable() }
    public func rename(peer: String, petname: String) async throws -> Contact { throw unavailable() }
    public func setFavourite(peer: String, favourite: Bool) async throws -> Contact { throw unavailable() }
    public func refreshAll() async throws { throw unavailable() }
    public func refreshDevices(peer: String) async throws -> Contact { throw unavailable() }
    public func remove(peer: String) async throws { throw unavailable() }
    public func block(peer: String) async throws { throw unavailable() }
    public func unblock(peer: String) async throws { throw unavailable() }
    public func sendOffer(peer: String, files: [OfferFile], keep: Duration?, message: OfferMessage, secret: Bool) async throws -> String {
        throw unavailable()
    }
    public func sendItem(peer: String, itemId: String, hidden: Bool) async throws -> String { throw unavailable() }
    public func withdraw(offerId: String) async throws { throw unavailable() }
    public func dismissOffer(offerId: String) async throws { throw unavailable() }
    public func syncInbox() async throws -> InboxReport { throw unavailable() }
    public func accept(offerId: String, keep: Bool) async throws -> String { throw unavailable() }
    public func refuse(offerId: String) async throws { throw unavailable() }
    public func dismiss(offerId: String) async throws { throw unavailable() }
}
