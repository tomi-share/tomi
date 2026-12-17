package eu.shaffe.tomi.ui.send

import eu.shaffe.tomi.core.Contact
import eu.shaffe.tomi.core.ContactLinkState
import eu.shaffe.tomi.core.ContactsCore
import eu.shaffe.tomi.share.ExpiryChoice
import eu.shaffe.tomi.share.ExpiryPolicy
import eu.shaffe.tomi.ui.contacts.ContactFilter
import eu.shaffe.tomi.ui.contacts.ContactListLogic
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.combine

/**
 * Who a send goes to: this person's own devices (the default, and the only value the quick paths use), or a contact (another person's
 * space, which has to accept). Never restored from memory: a screen starts on [MyDevices].
 */
sealed interface Recipient {
    data object MyDevices : Recipient

    /** [petname] is what this person calls the contact: a name is content, so it is never printed. */
    data class Contact(val peer: String, val petname: String) : Recipient {
        override fun toString(): String = "Recipient.Contact(<redacted>)"
    }
}

/** Whether a contact can be chosen right now, and why not. */
enum class ContactAvailability {
    Ready,
    Blocked,
    Suspended,
    NotReady,

    /** The content is hidden and the contact's Tomi does not read hidden content yet. */
    NoHidden,
}

/** What the line under the "Recipient" section says. */
enum class RecipientHint {
    None,

    /** A contact is chosen: the contact accepts first, and the transfer can be withdrawn until they answer. */
    Approval,

    /** The content is hidden and the contact chosen has a Tomi that cannot read it: nothing is sent. */
    HiddenNotSupported,

    /** A contact is chosen but only some of the shared files can be sent (too many, or not readable): an offer is all or nothing. */
    FilesIncomplete,
}

/**
 * What the rest of the send form does for the chosen recipient. A hint for the screen: the core sends what it is told is hidden as such or not at
 * all (`hidden_not_supported`), so this never is the only guard.
 */
data class RecipientRules(
    /** The draft can be sent as it is to this recipient. */
    val canSend: Boolean,
    val hint: RecipientHint,
    /** The expiry chips, in order. For a contact: no "After reading". */
    val expiryOptions: List<ExpiryChoice>,
    /** The expiry is a suggestion that the contact may or may not apply ("Léa decides whether to apply this expiry"). */
    val expiryIsSuggestion: Boolean,
)

/** One line of the picker of the contacts. */
sealed interface PickerEntry {
    val key: String

    /** The "My devices" row, first when the picker offers it. */
    data object MyDevices : PickerEntry {
        override val key: String get() = "my-devices"
    }

    data object RecentHeader : PickerEntry {
        override val key: String get() = "recent-header"
    }

    data object FavouritesHeader : PickerEntry {
        override val key: String get() = "favourites-header"
    }

    /** The title of the alphabetical part, with the number of contacts. */
    data class AllHeader(val count: Int) : PickerEntry {
        override val key: String get() = "all-header"
    }

    data class Letter(val letter: String) : PickerEntry {
        override val key: String get() = "letter:$letter"
    }

    /** A contact in one of the parts ([part] keeps the key unique: a contact can be in Recent, Favourites and its letter). */
    class Row(val contact: Contact, val part: String) : PickerEntry {
        override val key: String get() = "$part:${contact.peerSpaceId}"
    }
}

/** The lines of the picker for a search, and its index rail. */
data class PickerModel(val entries: List<PickerEntry>, val letters: List<String>) {
    /** The index rail is only worth its width on a long list. */
    val showsIndex: Boolean get() = letters.size >= ContactListLogic.INDEX_MIN_SECTIONS

    private val letterIndex: Map<String, Int> by lazy {
        val list = entries
        buildMap {
            list.forEachIndexed { index, entry ->
                if (entry is PickerEntry.Letter) put(entry.letter, index)
            }
        }
    }

    /** Where the header of [letter] stands, or null. */
    fun indexOfLetter(letter: String): Int? = letterIndex[letter]

    /** How many contacts match the search (a contact in several parts counts once). */
    val matching: Int get() = entries.filterIsInstance<PickerEntry.Row>().filter { it.part == PART_LETTER }.size

    companion object {
        const val PART_RECENT = "recent"
        const val PART_FAVOURITE = "favourite"
        const val PART_LETTER = "contact"
    }
}

/**
 * The rules of the "Recipient" section, with no Android in them: which chips the row shows, who can be chosen, and what choosing a contact does
 * to the rest of the form. The names are content: nothing here logs or keeps one.
 */
object RecipientLogic {
    /** How many contacts the chip row shows besides "My devices" (the other ones are behind "All"). */
    const val CHIP_CONTACTS = 3

    /** The recipient of every quick path (share sheet "Send", direct share, tile...): the person's own devices, whatever was chosen before. */
    val QUICK_PATH: Recipient = Recipient.MyDevices

    /** The section is only there when there is somebody to choose: with no contact (or contacts not offered) every screen is as it was. */
    fun showsSection(contacts: List<Contact>): Boolean = contacts.isNotEmpty()

    /**
     * The contacts of the chip row, at most [CHIP_CONTACTS]: the last ones sent to first (most recent first), then the favourites and then everybody
     * else, A to Z, until the row is full. [selectedPeer], when it is none of them (chosen from the picker), takes the first place so that the choice
     * stays visible; the last chip makes room.
     */
    fun chipRow(recents: List<Contact>, favourites: List<Contact>, all: List<Contact>, selectedPeer: String? = null): List<Contact> {
        val row = LinkedHashMap<String, Contact>()
        fun fill(list: List<Contact>) {
            for (contact in list) {
                if (row.size >= CHIP_CONTACTS) return
                row.putIfAbsent(contact.peerSpaceId, contact)
            }
        }
        fill(recents.filter { it.lastUsed != null }.sortedByDescending { it.lastUsed })
        fill(byName(favourites))
        fill(byName(all))
        val selected = selectedPeer?.let { peer -> all.firstOrNull { it.peerSpaceId == peer } }
        if (selected == null || selected.peerSpaceId in row) return row.values.toList()
        val rest = row.values.toList().take(CHIP_CONTACTS - 1)
        return listOf(selected) + rest
    }

    /** [chipRow] over a whole address book. */
    fun chipRow(contacts: List<Contact>, selectedPeer: String? = null): List<Contact> =
        chipRow(ContactListLogic.recents(contacts), contacts.filter { it.favourite }, contacts, selectedPeer)

    /** The "All · N" chip is there when the row does not show everybody. */
    fun showsAllChip(contacts: List<Contact>, row: List<Contact>): Boolean = contacts.size > row.size

    private fun byName(contacts: List<Contact>): List<Contact> = ContactListLogic.sortByName(contacts)

    /** Whether [contact] can be chosen for a content that is [hidden] or not. Without it: whatever the content is. */
    fun availability(contact: Contact, hidden: Boolean = false): ContactAvailability = when {
        contact.blocked -> ContactAvailability.Blocked
        contact.state == ContactLinkState.Suspended -> ContactAvailability.Suspended
        !contact.canSend -> ContactAvailability.NotReady
        hidden && !contact.canSendHidden -> ContactAvailability.NoHidden
        else -> ContactAvailability.Ready
    }

    /**
     * Whether the contact chosen as [recipient] can be sent hidden content, as [contacts] says now. True for the person's own devices, and for a
     * contact that is not in the list (yet): the send looks it up again.
     */
    fun receivesHidden(recipient: Recipient, contacts: List<Contact>): Boolean =
        recipient !is Recipient.Contact || contacts.firstOrNull { it.peerSpaceId == recipient.peer }?.canSendHidden != false

    /**
     * Whether this send has to be confirmed first, with the name of the contact, then authenticated ([ConfirmHiddenSend]): hidden content to a
     * contact, every time. The person's own devices never ask.
     */
    fun needsConfirmation(recipient: Recipient, hidden: Boolean): Boolean = hidden && recipient is Recipient.Contact

    /**
     * Whether [contact] can be chosen as the recipient right now, by the rules of the picker: the relay offers contacts ([offered], what
     * [selectable] reads) and the link works ([availability] is [ContactAvailability.Ready]). The draft decides the rest ([rules]). The "Send"
     * button of a contact's sheet is shown only when this is true.
     */
    fun canChoose(contact: Contact, offered: Boolean): Boolean = offered && availability(contact) == ContactAvailability.Ready

    /**
     * [recipient] as it can still be used: a contact that is gone, blocked, suspended or that cannot receive any more is [Recipient.MyDevices] (the
     * caller tells the person), the others keep their id with the name this person gives them now, the one whose Tomi cannot read a content that
     * became hidden included ([RecipientHint.HiddenNotSupported]).
     */
    fun resolve(recipient: Recipient, contacts: List<Contact>): Recipient {
        if (recipient !is Recipient.Contact) return recipient
        val contact = contacts.firstOrNull { it.peerSpaceId == recipient.peer } ?: return Recipient.MyDevices
        return if (availability(contact) == ContactAvailability.Ready) Recipient.Contact(contact.peerSpaceId, contact.petname) else Recipient.MyDevices
    }

    /**
     * What the form does for [recipient] and the draft: [hasText] is a title, a text or a link (anything that is not a file), [hasFiles] an
     * attachment, [secret] the content is hidden. A contact gets what the person's own devices get (title, text, link, files, any of them), as
     * long as it is not empty and complete, with the same size limit as an item (1 MiB in all, checked by the core). Hidden content goes hidden,
     * and only when [receivesHidden] (see the function of the same name). [filesIncomplete]: some of the shared files were left out before the
     * screen saw them.
     */
    fun rules(
        recipient: Recipient,
        hasText: Boolean,
        hasFiles: Boolean,
        secret: Boolean,
        receivesHidden: Boolean,
        filesIncomplete: Boolean = false,
    ): RecipientRules = when (recipient) {
        Recipient.MyDevices -> RecipientRules(
            canSend = true,
            hint = RecipientHint.None,
            expiryOptions = ExpiryPolicy.optionsFor(secret, hasFiles),
            expiryIsSuggestion = false,
        )
        is Recipient.Contact -> {
            val hint = when {
                secret && !receivesHidden -> RecipientHint.HiddenNotSupported
                filesIncomplete -> RecipientHint.FilesIncomplete
                else -> RecipientHint.Approval
            }
            RecipientRules(
                // An empty draft has nothing to send, whoever it is for.
                canSend = hint == RecipientHint.Approval && (hasText || hasFiles),
                hint = hint,
                expiryOptions = ExpiryPolicy.optionsForContact(),
                expiryIsSuggestion = true,
            )
        }
    }

    /** The suggestion for the core: seconds, null for "Never". */
    fun keepSecs(recipient: Recipient, expiry: ExpiryChoice): Long? =
        if (recipient is Recipient.Contact) ExpiryPolicy.keepSecs(expiry) else null

    /**
     * The lines of the picker for a search (accent and case insensitive, like the list of the contacts). With no search: [myDevices] first when the
     * picker offers it, then the contacts last sent to, the favourites, and everybody by letter. With a search: only the letters, which hold the
     * answers.
     */
    fun pickerModel(contacts: List<Contact>, query: String, myDevices: Boolean): PickerModel {
        val searching = query.isNotBlank()
        val matching = ContactListLogic.filter(contacts, ContactFilter.All, query)
        val sections = ContactListLogic.sections(matching)
        val entries = buildList {
            if (myDevices && !searching) add(PickerEntry.MyDevices)
            if (!searching) {
                val recents = ContactListLogic.recents(contacts)
                if (recents.isNotEmpty()) {
                    add(PickerEntry.RecentHeader)
                    recents.forEach { add(PickerEntry.Row(it, PickerModel.PART_RECENT)) }
                }
                val favourites = byName(contacts.filter { it.favourite })
                if (favourites.isNotEmpty()) {
                    add(PickerEntry.FavouritesHeader)
                    favourites.forEach { add(PickerEntry.Row(it, PickerModel.PART_FAVOURITE)) }
                }
                if (contacts.isNotEmpty()) add(PickerEntry.AllHeader(contacts.size))
            }
            for (section in sections) {
                add(PickerEntry.Letter(section.letter))
                section.contacts.forEach { add(PickerEntry.Row(it, PickerModel.PART_LETTER)) }
            }
        }
        return PickerModel(entries, sections.map { it.letter })
    }
}

/**
 * The contacts a screen may offer: all of them while the relay offers contacts, none otherwise (never in the demo). One empty list, never an empty
 * flow, so that a `combine()` with another flow is not blanked.
 */
fun ContactsCore.selectable(): Flow<List<Contact>> = combine(available, contacts) { on, list -> if (on) list else emptyList() }
