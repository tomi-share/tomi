package eu.shaffe.tomi.core

import java.time.Duration
import java.time.Instant

/*
 * Contacts and direct sharing, as the UI sees them (spec/contacts-v1.md, docs/contacts-direct-sharing.md). A contact is ANOTHER person's
 * space, not a device of this person's: what is sent to one is an offer (a title, a text, a link, files: any of them) that the recipient
 * accepts or not.
 *
 * Every name here is content (AGENTS.md, golden rule 3): the name this person gave a contact, the name the contact presents, the names of
 * the files. The `toString()` of every class that holds one is redacted, so that a log line, a crash report or a `"$state"` cannot leak it.
 * The codes of an exchange (verification code, safety code, pairing code) are [VerificationCode], [SafetyCode] and [SensitiveText].
 * Nothing here carries a key the core did not choose to show: a device key ([ContactDevice.key]) is never displayed.
 */

/** How a link was verified: face to face, or by a live call. A link takes the weaker of the two people's declarations. */
enum class VerificationLevel { InPerson, Remote }

/** State of a link with a contact. A removed link is never listed. */
enum class ContactLinkState {
    /** Files can be sent to this contact (when [Contact.canSend]). */
    Active,

    /** Nothing is sent to or accepted from this contact until a new exchange (or a newer device set of theirs) cures it. */
    Suspended,
}

/**
 * The 20 digits of the two pins in five groups of four, compared by the two people (and, in a remote re-verification, read aloud in full).
 * Shown, never logged: [toString] is redacted. [groups] is the only way out.
 */
@JvmInline
value class SafetyCode(private val raw: String) {
    /** The groups of digits as the core wrote them (`"9257"`, `"6426"`...), whatever the separator. */
    fun groups(): List<String> = raw.split(' ', ' ', '-').filter { it.isNotEmpty() }

    override fun toString(): String = "SafetyCode(<redacted>)"
}

/**
 * A device of a contact, as the link trusts it. Not shown anywhere: a contact's devices are not this person's business, and the core trusts every
 * device of the contact's accepted device set ([confirmed] is always true now). [key] is never displayed.
 */
class ContactDevice(
    val key: ByteArray,
    /** Four groups of four hexadecimal digits: the short name of the device. */
    val fingerprint: String,
    val capable: Boolean,
    val confirmed: Boolean,
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is ContactDevice) return false
        return fingerprint == other.fingerprint && capable == other.capable && confirmed == other.confirmed && key.contentEquals(other.key)
    }

    override fun hashCode(): Int {
        var result = key.contentHashCode()
        result = 31 * result + fingerprint.hashCode()
        result = 31 * result + capable.hashCode()
        result = 31 * result + confirmed.hashCode()
        return result
    }

    override fun toString(): String = "ContactDevice(capable=$capable, confirmed=$confirmed, <redacted>)"
}

/** A contact, for a list or a sheet. [peerSpaceId] is what every call about a contact names it by. */
data class Contact(
    val peerSpaceId: String,
    /** What this person calls the contact. */
    val petname: String,
    /** What the contact presented itself as: not verified by anything. */
    val presentedName: String,
    val state: ContactLinkState,
    /** How the link was verified last; null for a link that carries no level. */
    val level: VerificationLevel?,
    val favourite: Boolean,
    /** Local only: a new exchange with this contact is refused. */
    val blocked: Boolean,
    /** Local only: when this device last sent to the contact; null if never. */
    val lastUsed: Instant?,
    val safetyCode: SafetyCode,
    val devices: List<ContactDevice>,
    /** The link shows "needs verification": show it and offer a new exchange. */
    val needsVerification: Boolean,
    /** Something can be sent right now: active, with a contact-capable device. */
    val canSend: Boolean,
    /** Hidden content can be sent right now: [canSend], and one of their devices has a Tomi that reads hidden content (and keeps it hidden). */
    val canSendHidden: Boolean = false,
) {
    /** The names and the codes are content: only the shape is printed. */
    override fun toString(): String = "Contact(state=$state, favourite=$favourite, blocked=$blocked, devices=${devices.size}, <redacted>)"
}

/** Where an exchange is. */
enum class ExchangePhase { AwaitPeer, Verify, AwaitConfirmation, Completing, Done, Cancelled, Failed }

/**
 * What the user compares and decides on, from the moment the other person said hello. [displayName] is what they CLAIM to be called, not
 * verified by anything: it is checked with the person. [fullCodeRequired]: a remote re-verification, where all 20 digits of [safetyCode]
 * are read aloud and compared, and [ContactExchangeSession.confirm] needs `fullCodeCompared`.
 */
data class ContactExchangePrompt(
    val verificationCode: VerificationCode,
    val safetyCode: SafetyCode,
    val displayName: String,
    /** The level the link will have if confirmed: the weaker of the two declared modes. */
    val level: VerificationLevel,
    /** One side re-verifies an existing link (suspended, or a new anchor). */
    val reverify: Boolean,
    val fullCodeRequired: Boolean,
    val peerSpaceId: String,
    /** Devices of theirs that their first statement lists. */
    val peerDeviceCount: Int,
) {
    override fun toString(): String = "ContactExchangePrompt(level=$level, reverify=$reverify, fullCodeRequired=$fullCodeRequired, <redacted>)"
}

/** One file of a received offer, as the user is shown it before consenting. */
data class RequestFile(val name: String, val size: Long) {
    override fun toString(): String = "RequestFile(<redacted>)"
}

/**
 * The message an offer carries besides its files: a title, a text (plain or Markdown, never HTML) and an `http(s)` link, each optional.
 * Content (golden rule 3): [toString] prints only the shape. The limit is the one of an item, enforced by the core: 1 MiB for the
 * whole message, none per part.
 */
data class OfferMessage(
    val title: String? = null,
    val text: String? = null,
    /** [text] is Markdown (rendered as such by the recipient); plain text otherwise. */
    val markdown: Boolean = false,
    val url: String? = null,
) {
    /** No title, no text, no link: an offer of files only. */
    val isEmpty: Boolean get() = title.isNullOrEmpty() && text.isNullOrEmpty() && url.isNullOrEmpty()

    override fun toString(): String =
        "OfferMessage(title=${title != null}, text=${text != null}, markdown=$markdown, url=${url != null}, <redacted>)"

    companion object {
        val NONE = OfferMessage()
    }
}

/**
 * What the user is shown before consenting: the message and the names and sizes of the files; nothing is downloaded yet. Of [hidden] content, only
 * that it is hidden, how many files there are and their total size.
 */
data class RequestPreview(
    /** None for a message alone, and for hidden content, whose names are not given before the acceptance ([fileCount] counts them). */
    val files: List<RequestFile>,
    val totalBytes: Long,
    /** The sender's suggestion to keep the files; applied only if the user accepts with `keep`. Never an expiry the sender imposes. */
    val keepSuggestion: Duration?,
    /** The title, the text and the link that came with the files (sanitised by the core). */
    val message: OfferMessage = OfferMessage.NONE,
    /** The content is hidden: [files] and [message] are empty, and the accepted item is hidden too. */
    val hidden: Boolean = false,
    /** How many files there are, hidden ones included. */
    val fileCount: Int = files.size,
    /** One of the files is a program or a script: the core looked at the names, which hidden content does not give here. */
    val hasExecutable: Boolean = false,
) {
    override fun toString(): String = "RequestPreview(files=$fileCount, totalBytes=$totalBytes, hidden=$hidden, <redacted>)"
}

/** The contact an attributed request comes from. */
data class RequestSender(
    val peerSpaceId: String,
    /** What this person calls the contact, now. */
    val petname: String,
    val level: VerificationLevel?,
) {
    override fun toString(): String = "RequestSender(level=$level, <redacted>)"
}

/** Where a received request stands. */
enum class RequestStatus { Pending, Accepting, Accepted, Refused, Rejected, Expired }

/** A received offer, for a list or a sheet. */
data class ContactRequest(
    val offerId: String,
    /** The contact it comes from; null when it was refused before its signature verified: shown as an unknown sender. */
    val from: RequestSender?,
    val status: RequestStatus,
    val receivedAt: Instant,
    val expiresAt: Instant,
    /** Another device of the person is accepting it. */
    val handledElsewhere: Boolean,
    /** A stable code: why this device refused it without asking, or how the relay closed it. */
    val reason: String?,
    /** The item the files became, once accepted. */
    val itemId: String?,
    /** Present while the request is open. */
    val preview: RequestPreview?,
) {
    override fun toString(): String = "ContactRequest(offerId=$offerId, status=$status, attributed=${from != null}, <redacted>)"
}

/** Status of an offer this person sent. [NotAccepted] is one answer for a refusal and for an offer that ended: the sender never learns which. */
enum class OfferState { Uploading, Pending, Accepted, NotAccepted, Withdrawn, Failed }

/** An offer this person sent, from any of their devices. */
data class OutgoingOffer(
    val offerId: String,
    val peerSpaceId: String,
    val state: OfferState,
    val createdAt: Instant,
    /** Time of the last change of state. */
    val changedAt: Instant,
    /** When the relay drops the offer. */
    val expiresAt: Instant,
    val fileCount: Int,
    val totalBytes: Long,
    /** The file names, in order. For an offer another device made, only the first is known (the others are empty). */
    val names: List<String>,
    /** [ContactsCore.withdraw] can still take it back. */
    val withdrawable: Boolean,
    /**
     * [ContactsCore.dismissOffer] clears it now. False while it is uploading or waiting for an answer, and for a withdrawn offer whose withdrawal the
     * core has not settled at the relay yet (shown as "being withdrawn"): clearing it would be refused with [ContactFailure.NotFinished].
     */
    val dismissable: Boolean,
    /**
     * What was sent with the files. The device that sent the offer knows all of it; another device of the person knows only the title (the text
     * and the link are null there).
     */
    val message: OfferMessage = OfferMessage.NONE,
    /** The offer carried a title, a text or a link (known on the device that sent it). */
    val hasMessage: Boolean = false,
    /** The size of each file, in the order of [names]; empty when this device does not know them (another device sent it). */
    val sizes: List<Long> = emptyList(),
    /** Hidden content was sent: [names], [sizes] and [message] are empty, on every device of the person. */
    val hidden: Boolean = false,
) {
    override fun toString(): String = "OutgoingOffer(offerId=$offerId, state=$state, fileCount=$fileCount, hidden=$hidden, <redacted>)"
}

/** What one read of the inbox did. */
data class InboxReport(
    val newRequests: Int,
    val rejected: Int,
    val replayed: Int,
    val closed: Int,
    /** The relay could not be reached: nothing changed. */
    val offline: Boolean,
    val failed: Int,
)

/** Where an accepted item came from. [petname] is what this person called the contact when they ACCEPTED: it does not follow a rename. */
data class Provenance(
    val peerSpaceId: String,
    val petname: String,
    val level: VerificationLevel,
    val acceptedAt: Instant,
) {
    override fun toString(): String = "Provenance(level=$level, <redacted>)"
}

/** A file to send: where the app staged it, and the name the recipient sees. Never a path into the core's own `files/` tree. */
data class OfferFile(val path: String, val name: String) {
    /** The path and the name of a file are not printed. */
    override fun toString(): String = "OfferFile(<redacted>)"
}

/** Why a contacts call did not go through. Each value has its own message in the UI. */
enum class ContactFailure {
    /** The relay does not offer contacts (or this is the demo): hide them. */
    Unavailable,

    /** This person has not set the name they present yet. */
    PresentedNameRequired,

    /** Another exchange is already running on this device. */
    ExchangeBusy,

    /** The code ran out. */
    Expired,

    /** Another device already used this code. */
    Taken,

    /** The other person (or this one) cancelled. */
    Cancelled,

    /** The key exchange failed: indistinguishable from a wrong code. */
    WrongCode,

    /** The other side needs a newer app, or the relay requires one: update Tomi. */
    UpdateRequired,

    /** The code is one of this person's own spaces. */
    SelfLink,

    /** One of the two people has more devices than a link can carry. */
    TooManyDevices,

    /** This person blocked that contact. */
    ContactBlocked,

    /** A remote re-verification: all 20 digits must be compared first. The exchange stays usable. */
    FullCodeRequired,

    /** The recipient did not accept (removed, blocked or unknown contact, or the offer ended): one answer for all. */
    NotAccepted,

    /** The link is suspended: a new exchange cures it. */
    Suspended,

    /** The contact has no device that can receive yet (shown like [RecipientNotCapable]: the contact is not ready). */
    NoConfirmedRecipient,

    /** No device of the contact can receive files yet (an older app). */
    RecipientNotCapable,

    /** More than 32 files, a file above 25 MiB, an offer above 100 MiB, or a title, a text or a link over its limit ([OfferMessage]). */
    TooLarge,

    /** Too many offers already wait for this contact. */
    OfferLimit,

    /** The contact's inbox is full. */
    InboxFull,

    /** Hidden content was about to be sent as if it were not, or is "After reading", which is never sent to a contact. Nothing was sent. */
    HiddenNotAllowed,

    /** No device of this contact has a Tomi that reads hidden content yet. Nothing was sent, and never unhidden instead. */
    HiddenNotSupported,

    /** This contact's Tomi (their devices or their relay) can only receive files for now (an older version): send the files without the message. */
    FilesOnly,

    /** The recipient is accepting this offer right now: it cannot be withdrawn. */
    Claimed,

    /** The offer already ended. */
    Closed,

    /** A sent offer is not finished: it is still uploading or waiting for an answer, or its withdrawal is not settled yet. Withdraw it first, or wait for the next sync. */
    NotFinished,

    /** The offer reached its 7 days. */
    OfferExpired,

    /** The offer is not known (any more). */
    OfferNotFound,

    /** A file of the offer cannot be imported. */
    FileInvalid,

    /** The contact is not known (any more). */
    ContactNotFound,

    /** The upload could not go on (its staged files or its slot at the relay are gone): send again. */
    SendInterrupted,

    /** The relay could not be reached, or answered with a temporary error. Try again. */
    Network,

    /** Two exchanges are already open at the relay. */
    ChannelLimit,

    /** This device can no longer use the relay (removed from the space...). */
    DeviceBlocked,

    /** The code or the link cannot be read. Nothing was consumed: the user can fix the typo and retry. */
    InvalidCode,

    /** Storage failure, internal error or a refusal the app has no message for. */
    Unexpected,
}

/** Error of the contacts calls. The core's exception is its cause; its message never carries a name, a path or a code. */
class ContactException(val reason: ContactFailure, cause: Throwable? = null) :
    TomiCoreException("contacts failed: ${reason.name}", cause)
