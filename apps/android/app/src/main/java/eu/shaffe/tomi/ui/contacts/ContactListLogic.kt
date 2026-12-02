package eu.shaffe.tomi.ui.contacts

import eu.shaffe.tomi.core.Contact
import eu.shaffe.tomi.core.ContactLinkState
import eu.shaffe.tomi.core.ContactRequest
import eu.shaffe.tomi.core.RequestStatus
import eu.shaffe.tomi.core.VerificationLevel
import java.text.Normalizer
import java.util.Locale

/** The chips of the contact list. */
enum class ContactFilter { All, Favourites, ToVerify }

/** What each chip counts: always over every contact, whatever the search says. */
data class ContactCounts(val all: Int, val favourites: Int, val toVerify: Int) {
    fun of(filter: ContactFilter): Int = when (filter) {
        ContactFilter.All -> all
        ContactFilter.Favourites -> favourites
        ContactFilter.ToVerify -> toVerify
    }
}

/** A letter of the list and its contacts, in order. [letter] is [ContactListLogic.OTHER_SECTION] for a name that starts with no letter. */
data class ContactSection(val letter: String, val contacts: List<Contact>)

/** One line of the list the screen draws. [key] is unique in the list (a contact can be in "Recent" and in its letter). */
sealed interface ContactListEntry {
    val key: String

    /** The sticky header of a letter. */
    data class Letter(val letter: String) : ContactListEntry {
        override val key: String get() = "letter:$letter"
    }

    /** The sticky header of the recents. */
    data object RecentHeader : ContactListEntry {
        override val key: String get() = "recent-header"
    }

    class Row(val contact: Contact, val inRecents: Boolean) : ContactListEntry {
        override val key: String get() = (if (inRecents) "recent:" else "contact:") + contact.peerSpaceId
    }
}

/** What the list shows for a filter and a search: the recents, then the letters. */
data class ContactListModel(
    val counts: ContactCounts,
    val recents: List<Contact>,
    val sections: List<ContactSection>,
) {
    /** How many contacts match (the recents are not counted twice). */
    val matching: Int get() = sections.sumOf { it.contacts.size }

    /** The letters of the index rail, in order. */
    val letters: List<String> get() = sections.map { it.letter }

    /** The index rail is only worth its width on a long list. */
    val showsIndex: Boolean get() = sections.size >= ContactListLogic.INDEX_MIN_SECTIONS

    /** The lines of the list: "Recent" and its rows, then each letter and its rows. */
    val entries: List<ContactListEntry>
        get() = buildList {
            if (recents.isNotEmpty()) {
                add(ContactListEntry.RecentHeader)
                recents.forEach { add(ContactListEntry.Row(it, inRecents = true)) }
            }
            for (section in sections) {
                add(ContactListEntry.Letter(section.letter))
                section.contacts.forEach { add(ContactListEntry.Row(it, inRecents = false)) }
            }
        }

    /** Where the header of [letter] stands in [entries], or null when that letter is not in the list. */
    fun indexOfLetter(letter: String): Int? = entries.indexOfFirst { it is ContactListEntry.Letter && it.letter == letter }.takeIf { it >= 0 }

    companion object {
        val Empty = ContactListModel(ContactCounts(0, 0, 0), emptyList(), emptyList())
    }
}

/** What the second line of a row (and the sheet) says about a contact, most urgent first. */
enum class ContactStatus { Suspended, NeedsVerification, NewDevice, InPerson, Remote, None }

/**
 * The rules of the contact list, with no Android in them: the search (accent and case insensitive), the three filters and their counts, the
 * letters, the recents and the index rail. The names are content (AGENTS.md, golden rule 3): nothing here logs or keeps one.
 */
object ContactListLogic {
    /** How many contacts the "Recent" section shows. */
    const val RECENTS_MAX = 3

    /** A short list does not need a "Recent" section: it would only repeat what is on screen. */
    const val RECENTS_MIN_CONTACTS = 8

    /** The index rail appears from this many letters. */
    const val INDEX_MIN_SECTIONS = 5

    /** The section of a name that starts with no letter (a digit, an emoji...). Always last. */
    const val OTHER_SECTION = "#"

    /** Letters that do not decompose in Unicode but that a person types without their stroke. */
    private val SPECIAL = mapOf('ß' to "ss", 'ł' to "l", 'ø' to "o", 'đ' to "d", 'æ' to "ae", 'œ' to "oe", 'ı' to "i")

    /**
     * [text] without its accents, in lower case, to compare what a person types with what is stored ("Élodie" and "elodie" are the same).
     * Only the combining marks are dropped, so the base letters are all kept.
     */
    fun fold(text: String): String {
        val decomposed = Normalizer.normalize(text, Normalizer.Form.NFD).lowercase(Locale.ROOT)
        val out = StringBuilder(decomposed.length)
        for (ch in decomposed) {
            if (Character.getType(ch) == Character.NON_SPACING_MARK.toInt()) continue
            val special = SPECIAL[ch]
            if (special != null) out.append(special) else out.append(ch)
        }
        return out.toString()
    }

    /**
     * Whether [contact] answers the search: every word typed is found, in any order, in the name this person gave or the name the contact
     * presents. A blank search matches everything.
     */
    fun matches(contact: Contact, query: String): Boolean {
        val words = fold(query).split(' ', '\t', '\n').filter { it.isNotEmpty() }
        if (words.isEmpty()) return true
        val haystack = fold(contact.petname) + " " + fold(contact.presentedName)
        return words.all { haystack.contains(it) }
    }

    /** "To verify again": the link is suspended, or the core says it needs a new verification. */
    fun needsReverification(contact: Contact): Boolean = contact.state == ContactLinkState.Suspended || contact.needsVerification

    /** A device that can receive files and that this person has not confirmed yet. */
    fun hasDeviceToConfirm(contact: Contact): Boolean = contact.devices.any { it.capable && !it.confirmed }

    fun statusOf(contact: Contact): ContactStatus = when {
        contact.state == ContactLinkState.Suspended -> ContactStatus.Suspended
        contact.needsVerification -> ContactStatus.NeedsVerification
        hasDeviceToConfirm(contact) -> ContactStatus.NewDevice
        contact.level == VerificationLevel.InPerson -> ContactStatus.InPerson
        contact.level == VerificationLevel.Remote -> ContactStatus.Remote
        else -> ContactStatus.None
    }

    fun counts(contacts: List<Contact>): ContactCounts = ContactCounts(
        all = contacts.size,
        favourites = contacts.count { it.favourite },
        toVerify = contacts.count { needsReverification(it) },
    )

    /** The contacts that pass [filter] and the search, in the order of the list (by name, then by space id so that two equal names keep a stable place). */
    fun filter(contacts: List<Contact>, filter: ContactFilter, query: String): List<Contact> =
        contacts
            .filter {
                when (filter) {
                    ContactFilter.All -> true
                    ContactFilter.Favourites -> it.favourite
                    ContactFilter.ToVerify -> needsReverification(it)
                }
            }
            .filter { matches(it, query) }
            .sortedWith(compareBy<Contact>({ fold(it.petname) }, { it.petname }, { it.peerSpaceId }))

    /** The section a name belongs to: its first letter without accent, in upper case, or [OTHER_SECTION]. */
    fun letterOf(name: String): String {
        val first = fold(name.trim()).firstOrNull() ?: return OTHER_SECTION
        return if (Character.isLetter(first)) first.uppercaseChar().toString() else OTHER_SECTION
    }

    /** What the round avatar shows: the first character of the name, as it is written. */
    fun initialOf(name: String): String {
        val trimmed = name.trim()
        if (trimmed.isEmpty()) return "?"
        return String(Character.toChars(trimmed.codePointAt(0))).uppercase(Locale.ROOT)
    }

    /** [contacts] (already ordered) cut in letters; [OTHER_SECTION] last. */
    fun sections(contacts: List<Contact>): List<ContactSection> {
        val byLetter = LinkedHashMap<String, MutableList<Contact>>()
        for (contact in contacts) byLetter.getOrPut(letterOf(contact.petname)) { mutableListOf() }.add(contact)
        return byLetter.entries
            .sortedWith(compareBy({ it.key == OTHER_SECTION }, { it.key }))
            .map { ContactSection(it.key, it.value) }
    }

    /** The contacts last sent to, most recent first. */
    fun recents(contacts: List<Contact>): List<Contact> =
        contacts.filter { it.lastUsed != null }.sortedByDescending { it.lastUsed }.take(RECENTS_MAX)

    /**
     * The list for a filter and a search. The "Recent" section is only there on the full list of a long enough address book, with no
     * search: a search or a filter wants the answer, not a second copy of it.
     */
    fun build(contacts: List<Contact>, filter: ContactFilter, query: String): ContactListModel {
        val shown = filter(contacts, filter, query)
        val withRecents = filter == ContactFilter.All && query.isBlank() && contacts.size >= RECENTS_MIN_CONTACTS
        return ContactListModel(
            counts = counts(contacts),
            recents = if (withRecents) recents(contacts) else emptyList(),
            sections = sections(shown),
        )
    }

    /** The requests that wait for an answer, which the "N pending requests" row counts. */
    fun pendingRequests(requests: List<ContactRequest>): Int = requests.count { it.status == RequestStatus.Pending }
}
