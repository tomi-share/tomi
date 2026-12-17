package eu.shaffe.tomi.core

import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.flowOf
import java.time.Duration

/**
 * Contacts and direct sharing of the core, as the UI sees them (spec/contacts-v1.md, docs/contacts-direct-sharing.md): the exchange of
 * two people, their contacts, and the files they send each other. Reached through [TomiCore.contacts].
 *
 * The implementation is [RealContacts] over the Rust core; the tests use `FakeContactsCore`. The core owns everything that matters (keys,
 * codes, sealed offers, relay): nothing here is cryptography or protocol, and no key crosses this boundary.
 *
 * Contract notes:
 * - A contact is another person's space. The recipient accepts every transfer: nothing is imported before [accept], and a sender only ever
 *   reads "not accepted" ([OfferState.NotAccepted]), never whether it was a refusal.
 * - An offer carries a message (title, text, link), files, or both. A contact whose Tomi is older takes files only ([ContactFailure.FilesOnly]).
 * - Hidden content goes hidden or not at all: by its own calls ([sendOffer] with `secret`, [sendItem] with `hidden`), only to a contact whose Tomi
 *   reads it ([Contact.canSendHidden], else [ContactFailure.HiddenNotSupported]), and only after the screen confirmed it with the name of the
 *   contact and authenticated the person. "After reading" is never sent to a contact ([ContactFailure.HiddenNotAllowed]).
 * - Every suspending call may throw [ContactException]; any other exception of this type is a bug. Cancelling the caller never cancels what
 *   created something at the relay (an exchange, an offer): it runs to its end ([sendOffer], [startInvite], [join], [accept]...).
 * - [available] is false on a relay without the feature, before a session told, and on the demo: hide the contacts then.
 */
interface ContactsCore {
    /** Whether the relay offers contacts. Answers at once, no network. */
    val available: StateFlow<Boolean>

    /** The contacts, ordered by name. Empty while [available] is false. A failed read keeps the last list. */
    val contacts: Flow<List<Contact>>

    /** The offers this device holds, newest first (waiting, being accepted, answered). Empty while [available] is false. */
    val requests: Flow<List<ContactRequest>>

    /** The offers this person sent, newest first, from any of their devices. Empty while [available] is false. */
    val outgoingOffers: Flow<List<OutgoingOffer>>

    /** The name this person presents in an exchange, null until one is set (an exchange does not start without it). */
    suspend fun presentedName(): String?

    /** Sets the name this person presents (1 to 64 characters, no control character). */
    suspend fun setPresentedName(name: String)

    /**
     * Starts an exchange as the inviter: this device shows a code (and, in person, a link or QR code) that the other person types or scans.
     * [mode] is how the comparison is made: a remote one shows no link and no QR code. Failures are [ContactException]
     * ([ContactFailure.PresentedNameRequired], [ContactFailure.ExchangeBusy], [ContactFailure.ChannelLimit], [ContactFailure.Network]...).
     * The caller owns the session: [ContactExchangeSession.cancel] when the screen closes before the end.
     */
    suspend fun startInvite(mode: VerificationLevel): ContactExchangeSession

    /**
     * Joins the exchange of the person who shows [codeOrLink] (a typed code or a link). A link never starts anything by itself: call this when
     * the user pressed "Add". [ContactFailure.InvalidCode] for a code or link that cannot be read (nothing consumed).
     */
    suspend fun join(codeOrLink: SensitiveText, mode: VerificationLevel): ContactExchangeSession

    /** One contact by its space ([ContactFailure.ContactNotFound]). */
    suspend fun contact(peer: String): Contact

    /** The contacts last sent to, most recent first, at most [limit]. */
    suspend fun recent(limit: Int): List<Contact>

    /** Renames a contact (1 to 255 bytes, no control character). Shared with the other devices of this person. */
    suspend fun rename(peer: String, petname: String): Contact

    /** Marks or unmarks a favourite. Local only. */
    suspend fun setFavourite(peer: String, favourite: Boolean): Contact

    /** Reads the device sets of the contacts that need it again (a "refresh" gesture). */
    suspend fun refreshAll()

    /** Reads the device set of one contact again. */
    suspend fun refreshDevices(peer: String): Contact

    /** Removes a contact: the link is closed at the relay, its pending offers withdrawn and its open requests closed. Needs the network. */
    suspend fun remove(peer: String)

    /**
     * Removes a contact AND refuses every new exchange with it (a local flag). The flag is set first, so a block that cannot reach the relay fails with
     * the contact still listed and [Contact.blocked] true: blocking again retries the removal at the relay (there is no way back through [unblock] from
     * a screen, which would only undo the block).
     */
    suspend fun block(peer: String)

    /** Lifts the block: a new exchange is allowed again (the link itself is not restored). */
    suspend fun unblock(peer: String)

    /**
     * Sends [files] and [message] to a contact (either may be empty, not both) and returns the id of the offer. The files are read before this
     * returns (the app may delete its staged copies after); the recipient is asked once the upload is done. [keep] is a suggestion the recipient
     * may follow (1 second to 30 days): it never expires or erases their copy. Suspends for the upload (up to 100 MiB) and runs to its end even
     * if the caller goes away. After a network failure the offer stays [OfferState.Uploading] and goes on at the next sync.
     * [secret]: the content is hidden. It is sent as such, or refused ([ContactFailure.HiddenNotSupported]): never unhidden instead. The caller has
     * confirmed it and authenticated the person first. No default: only the caller can tell the core.
     */
    suspend fun sendOffer(
        peer: String,
        files: List<OfferFile>,
        keep: Duration? = null,
        message: OfferMessage = OfferMessage.NONE,
        secret: Boolean,
    ): String

    /**
     * Forwards an item of the feed to a contact: its title, text and link with its files (same rules as [sendOffer]). [hidden]: the person
     * confirmed that a hidden item goes to this contact, and authenticated. A hidden item without it is [ContactFailure.HiddenNotAllowed].
     */
    suspend fun sendItem(peer: String, itemId: String, hidden: Boolean): String

    /** Takes an offer back while the recipient has not accepted it ([ContactFailure.Claimed], [ContactFailure.Closed]). */
    suspend fun withdraw(offerId: String)

    /**
     * Clears a finished sent offer (accepted, not accepted, withdrawn, failed) from this device's list, so that old cards do not pile up. Local only:
     * nothing is sent to the relay or the recipient, whose copy is never touched, and the person's other devices keep their own list. Clearing twice is
     * fine. An offer still uploading or waiting for an answer is [ContactFailure.NotFinished] (withdraw it first); so is a withdrawn one whose
     * withdrawal the core has not settled at the relay yet (shown as "being withdrawn": it can stay so on a relay without contacts, and clears
     * after the next sync); an unknown one is [ContactFailure.OfferNotFound]. [OutgoingOffer.dismissable] says in advance which case an offer is in: a
     * screen offers "Clear" only when it is true, and shows a withdrawn offer that is not as "being withdrawn".
     */
    suspend fun dismissOffer(offerId: String)

    /** Reads the inbox and applies it (a "refresh" gesture or a wake). No file is downloaded. An unreachable relay is not an error (`offline`). */
    suspend fun syncInbox(): InboxReport

    /**
     * Accepts a request: imports its message and its files as an ordinary item of this person's space and returns the id of that item. Each
     * image gets a thumbnail made on this device from its decrypted bytes, in memory (the sender's thumbnail never travels). [keep] applies the
     * sender's suggested keep time as an expiry; without it the item never expires. Suspends for the whole import (up to 100 MiB) and runs to
     * its end even if the caller goes away. After a network failure the request is pending again and nothing is left behind.
     */
    suspend fun accept(offerId: String, keep: Boolean): String

    /** Refuses a request: the sender reads "not accepted" and nothing else. */
    suspend fun refuse(offerId: String)

    /** Forgets an answered request (accepted, refused, expired). */
    suspend fun dismiss(offerId: String)

    /** The contacts of a core that has none: the tests' default, the demo. Every call fails with [ContactFailure.Unavailable]. */
    object Unavailable : ContactsCore {
        override val available: StateFlow<Boolean> = MutableStateFlow(false)
        // One empty list, not an empty flow: a flow that never emits would blank a `combine()` of this one with another.
        override val contacts: Flow<List<Contact>> = flowOf(emptyList())
        override val requests: Flow<List<ContactRequest>> = flowOf(emptyList())
        override val outgoingOffers: Flow<List<OutgoingOffer>> = flowOf(emptyList())

        private fun unavailable(): Nothing = throw ContactException(ContactFailure.Unavailable)

        override suspend fun presentedName(): String? = unavailable()
        override suspend fun setPresentedName(name: String) = unavailable()
        override suspend fun startInvite(mode: VerificationLevel): ContactExchangeSession = unavailable()
        override suspend fun join(codeOrLink: SensitiveText, mode: VerificationLevel): ContactExchangeSession = unavailable()
        override suspend fun contact(peer: String): Contact = unavailable()
        override suspend fun recent(limit: Int): List<Contact> = unavailable()
        override suspend fun rename(peer: String, petname: String): Contact = unavailable()
        override suspend fun setFavourite(peer: String, favourite: Boolean): Contact = unavailable()
        override suspend fun refreshAll() = unavailable()
        override suspend fun refreshDevices(peer: String): Contact = unavailable()
        override suspend fun remove(peer: String) = unavailable()
        override suspend fun block(peer: String) = unavailable()
        override suspend fun unblock(peer: String) = unavailable()
        override suspend fun sendOffer(peer: String, files: List<OfferFile>, keep: Duration?, message: OfferMessage, secret: Boolean): String = unavailable()
        override suspend fun sendItem(peer: String, itemId: String, hidden: Boolean): String = unavailable()
        override suspend fun withdraw(offerId: String) = unavailable()
        override suspend fun dismissOffer(offerId: String) = unavailable()
        override suspend fun syncInbox(): InboxReport = unavailable()
        override suspend fun accept(offerId: String, keep: Boolean): String = unavailable()
        override suspend fun refuse(offerId: String) = unavailable()
        override suspend fun dismiss(offerId: String) = unavailable()
    }
}

/**
 * One contact exchange, from the code to the link, for the inviter ([ContactsCore.startInvite]) and the joiner ([ContactsCore.join]) alike.
 * The core drives nothing by itself: the suspending calls below ARE the driver.
 *
 * ```
 * inviter: code() / qr() on screen -> awaitPeer() -> prompt on screen -> [user compares] confirm() -> awaitDone()
 * joiner:  awaitPeer() -> prompt on screen -> [user compares] confirm() -> awaitDone()   [user: "Cancel" or leaves: cancel()]
 * ```
 *
 * The suspending calls wait for the network and for the other person (minutes at most). Cancelling the coroutine that waits ends the whole
 * exchange, like [cancel]. Failures are [ContactException]; after [ContactFailure.FullCodeRequired] and an unreadable input the exchange is
 * still usable, after any other failure it is over.
 */
interface ContactExchangeSession {
    /** The level this side declared. */
    val mode: VerificationLevel

    /** Identifier of the channel at the relay (not secret). */
    val channelId: String

    /** The code to show (`4821-crayon-renard`); null for the joiner and once the exchange is over. Read aloud in a remote exchange. Never copied. */
    fun code(): SensitiveText?

    /** What to draw as a QR code, exactly as it is; null in a remote exchange, for the joiner and once the exchange is over. */
    fun qr(): SensitiveText?

    /** Milliseconds left before the relay drops the channel if nobody used the code (never negative). */
    fun expiresInMs(): Long

    /** Where the exchange is. Answers at once. */
    fun phase(): ExchangePhase

    /** Suspends until the codes can be compared. [ContactFailure.Expired] when the code ran out. */
    suspend fun awaitPeer(): ContactExchangePrompt

    /**
     * The user compared the codes and confirmed. [petname] is what this person calls the contact (null: the name they present).
     * [fullCodeCompared]: the user compared all 20 digits, required when [ContactExchangePrompt.fullCodeRequired]
     * ([ContactFailure.FullCodeRequired] otherwise, and the exchange stays usable). Nothing is sent but this side's confirmation: the link
     * exists only when both confirmed ([awaitDone]).
     */
    suspend fun confirm(petname: String?, fullCodeCompared: Boolean = false)

    /** Suspends until the link is stored, and returns the contact. */
    suspend fun awaitDone(): Contact

    /** The user refused or left the screen. Closes the channel at the relay and wipes the session. Safe to call at any time, more than once. */
    suspend fun cancel()
}
