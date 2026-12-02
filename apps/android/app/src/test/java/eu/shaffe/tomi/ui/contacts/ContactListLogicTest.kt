package eu.shaffe.tomi.ui.contacts

import eu.shaffe.tomi.core.Contact
import eu.shaffe.tomi.core.ContactDevice
import eu.shaffe.tomi.core.ContactLinkState
import eu.shaffe.tomi.core.ContactRequest
import eu.shaffe.tomi.core.FakeContactsCore.Companion.fakeContact
import eu.shaffe.tomi.core.RequestStatus
import eu.shaffe.tomi.core.VerificationLevel
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.Instant

/** The rules of the contact list: search, filters and counts, letters, index, recents. Pure logic, no Android. */
class ContactListLogicTest {
    private var counter = 0

    private fun contact(
        name: String,
        favourite: Boolean = false,
        state: ContactLinkState = ContactLinkState.Active,
        needsVerification: Boolean = false,
        level: VerificationLevel? = VerificationLevel.InPerson,
        lastUsed: Instant? = null,
        presented: String = name,
        devices: List<ContactDevice>? = null,
    ): Contact {
        val id = "00000000-0000-4000-8000-" + (++counter).toString().padStart(12, '0')
        val base = if (devices != null) fakeContact(id, name, state, devices) else fakeContact(id, name, state)
        return base.copy(favourite = favourite, needsVerification = needsVerification, level = level, lastUsed = lastUsed, presentedName = presented)
    }

    private fun names(contacts: List<Contact>) = contacts.map { it.petname }

    private fun request(status: RequestStatus) = ContactRequest(
        offerId = "offer-${++counter}",
        from = null,
        status = status,
        receivedAt = Instant.EPOCH,
        expiresAt = Instant.EPOCH,
        handledElsewhere = false,
        reason = null,
        itemId = null,
        preview = null,
    )

    // ---- search ----

    @Test
    fun `fold drops accents and case and keeps the letters`() {
        assertEquals("elodie", ContactListLogic.fold("Élodie"))
        assertEquals("caglar", ContactListLogic.fold("ÇAĞLAR"))
        assertEquals("lukasz", ContactListLogic.fold("Łukasz"))
        assertEquals("strasse", ContactListLogic.fold("Straße"))
        assertEquals("adrien roux", ContactListLogic.fold("Adrien Roux"))
        // A letter without a Latin base stays itself.
        assertEquals("иван", ContactListLogic.fold("Иван"))
    }

    @Test
    fun `search ignores accents and case in both directions`() {
        val elodie = contact("Élodie")
        val adrien = contact("Adrien")
        for (query in listOf("elo", "ÉLO", "élodie", "ELODIE", "  elodie  ")) {
            assertTrue(query, ContactListLogic.matches(elodie, query))
            assertFalse(query, ContactListLogic.matches(adrien, query))
        }
        // The stored name has no accent, the person types one.
        assertTrue(ContactListLogic.matches(contact("Lea"), "Léa"))
    }

    @Test
    fun `every word typed must be found, in any order`() {
        val adrien = contact("Adrien Roux")
        assertTrue(ContactListLogic.matches(adrien, "roux adrien"))
        assertTrue(ContactListLogic.matches(adrien, "dri ou"))
        assertFalse(ContactListLogic.matches(adrien, "adrien martin"))
    }

    @Test
    fun `the name the contact presents is searched too, and a blank search matches everyone`() {
        val marc = contact("Marc du bureau", presented = "Marcel Dupont")
        assertTrue(ContactListLogic.matches(marc, "dupont"))
        assertTrue(ContactListLogic.matches(marc, ""))
        assertTrue(ContactListLogic.matches(marc, "   "))
        assertFalse(ContactListLogic.matches(marc, "zoé"))
    }

    // ---- filters and counts ----

    @Test
    fun `the filters and their counts`() {
        val all = listOf(
            contact("Ana", favourite = true),
            contact("Bea"),
            contact("Cleo", favourite = true, state = ContactLinkState.Suspended),
            contact("Dan", needsVerification = true),
            contact("Eve"),
        )
        val counts = ContactListLogic.counts(all)
        assertEquals(ContactCounts(all = 5, favourites = 2, toVerify = 2), counts)
        assertEquals(5, counts.of(ContactFilter.All))
        assertEquals(2, counts.of(ContactFilter.Favourites))
        assertEquals(2, counts.of(ContactFilter.ToVerify))

        assertEquals(listOf("Ana", "Cleo"), names(ContactListLogic.filter(all, ContactFilter.Favourites, "")))
        assertEquals(listOf("Cleo", "Dan"), names(ContactListLogic.filter(all, ContactFilter.ToVerify, "")))
        assertEquals(5, ContactListLogic.filter(all, ContactFilter.All, "").size)
    }

    @Test
    fun `a filter and a search narrow together, and the counts do not follow the search`() {
        val all = listOf(contact("Ana", favourite = true), contact("Anouk"), contact("Bea", favourite = true))
        val model = ContactListLogic.build(all, ContactFilter.Favourites, "an")
        assertEquals(listOf("Ana"), model.sections.flatMap { names(it.contacts) })
        assertEquals(1, model.matching)
        assertEquals(ContactCounts(3, 2, 0), model.counts)
    }

    @Test
    fun `a suspended link and a link that needs verification both read to verify again`() {
        assertTrue(ContactListLogic.needsReverification(contact("A", state = ContactLinkState.Suspended)))
        assertTrue(ContactListLogic.needsReverification(contact("A", needsVerification = true)))
        assertFalse(ContactListLogic.needsReverification(contact("A")))
    }

    // ---- the status line ----

    @Test
    fun `the status line says the most urgent thing first`() {
        val newDevice = listOf(
            ContactDevice(ByteArray(32) { 1 }, "AAAA BBBB CCCC DDDD", capable = true, confirmed = true),
            ContactDevice(ByteArray(32) { 2 }, "1111 2222 3333 4444", capable = true, confirmed = false),
        )
        val oldDevice = listOf(ContactDevice(ByteArray(32) { 3 }, "9999 8888 7777 6666", capable = false, confirmed = false))
        assertEquals(ContactStatus.Suspended, ContactListLogic.statusOf(contact("A", state = ContactLinkState.Suspended, needsVerification = true, devices = newDevice)))
        assertEquals(ContactStatus.NeedsVerification, ContactListLogic.statusOf(contact("A", needsVerification = true, devices = newDevice)))
        assertEquals(ContactStatus.NewDevice, ContactListLogic.statusOf(contact("A", devices = newDevice)))
        // A device that cannot receive files yet is nothing to confirm.
        assertEquals(ContactStatus.InPerson, ContactListLogic.statusOf(contact("A", devices = oldDevice)))
        assertEquals(ContactStatus.Remote, ContactListLogic.statusOf(contact("A", level = VerificationLevel.Remote)))
        assertEquals(ContactStatus.None, ContactListLogic.statusOf(contact("A", level = null)))
    }

    // ---- letters and the index ----

    @Test
    fun `sections are the letters of the names without their accents, and the others come last`() {
        val all = listOf(contact("Élodie"), contact("Adrien"), contact("Amélie"), contact("42 rue"), contact("Zoé"), contact("😀 Smiley"), contact("émile"))
        val sections = ContactListLogic.sections(ContactListLogic.filter(all, ContactFilter.All, ""))
        assertEquals(listOf("A", "E", "Z", "#"), sections.map { it.letter })
        assertEquals(listOf("Adrien", "Amélie"), names(sections[0].contacts))
        // Élodie and émile share the E, in the order of their names without accents.
        assertEquals(listOf("Élodie", "émile"), names(sections[1].contacts))
        assertEquals(listOf("42 rue", "😀 Smiley"), names(sections.last().contacts))
        assertEquals("S", ContactListLogic.letterOf("Straße"))
        assertEquals("#", ContactListLogic.letterOf("   "))
    }

    @Test
    fun `the index lists the letters in the list and says where each header stands`() {
        val all = (listOf("Ana", "Bea", "Cleo", "Dan", "Eve", "Fay")).map { contact(it) }
        val model = ContactListLogic.build(all, ContactFilter.All, "")
        assertEquals(listOf("A", "B", "C", "D", "E", "F"), model.letters)
        assertTrue(model.showsIndex)
        // One header and one row per letter.
        assertEquals(0, model.indexOfLetter("A"))
        assertEquals(4, model.indexOfLetter("C"))
        assertNull(model.indexOfLetter("Z"))

        val short = ContactListLogic.build(all.take(ContactListLogic.INDEX_MIN_SECTIONS - 1), ContactFilter.All, "")
        assertFalse(short.showsIndex)
    }

    @Test
    fun `an empty result has no section and no entry`() {
        val model = ContactListLogic.build(listOf(contact("Ana")), ContactFilter.All, "zzz")
        assertTrue(model.entries.isEmpty())
        assertEquals(0, model.matching)
        assertEquals(1, model.counts.all)
    }

    // ---- recents ----

    private fun addressBook(size: Int, used: Map<Int, Long> = emptyMap()): List<Contact> =
        (0 until size).map { i ->
            contact("Person ${'A' + i}", lastUsed = used[i]?.let { Instant.ofEpochSecond(it) })
        }

    @Test
    fun `recents are the contacts last sent to, newest first, at most three`() {
        val book = addressBook(10, used = mapOf(0 to 100L, 3 to 400L, 5 to 300L, 7 to 200L, 9 to 50L))
        val recents = ContactListLogic.recents(book)
        assertEquals(listOf("Person D", "Person F", "Person H"), names(recents))
    }

    @Test
    fun `the recent section is only on a long full list without a search`() {
        val used = mapOf(1 to 10L, 2 to 20L)
        val long = addressBook(ContactListLogic.RECENTS_MIN_CONTACTS, used)
        val withRecents = ContactListLogic.build(long, ContactFilter.All, "")
        assertEquals(listOf("Person C", "Person B"), names(withRecents.recents))
        assertTrue(withRecents.entries.first() is ContactListEntry.RecentHeader)
        // The section is not counted twice, and no key repeats: a contact can be in the recents and in its letter.
        assertEquals(long.size, withRecents.matching)
        val keys = withRecents.entries.map { it.key }
        assertEquals(keys.size, keys.toSet().size)

        assertTrue(ContactListLogic.build(long, ContactFilter.All, "person").recents.isEmpty())
        assertTrue(ContactListLogic.build(long, ContactFilter.Favourites, "").recents.isEmpty())
        val short = addressBook(ContactListLogic.RECENTS_MIN_CONTACTS - 1, used)
        assertTrue(ContactListLogic.build(short, ContactFilter.All, "").recents.isEmpty())
    }

    @Test
    fun `a header index counts the recent rows that come before it`() {
        val long = addressBook(ContactListLogic.RECENTS_MIN_CONTACTS, mapOf(0 to 10L))
        val model = ContactListLogic.build(long, ContactFilter.All, "")
        // The header of the recents and its one row come first.
        assertEquals(2, model.indexOfLetter("P"))
    }

    // ---- the rest ----

    @Test
    fun `only the requests that wait for an answer are pending`() {
        val requests = listOf(
            request(RequestStatus.Pending),
            request(RequestStatus.Pending),
            request(RequestStatus.Accepting),
            request(RequestStatus.Accepted),
            request(RequestStatus.Refused),
            request(RequestStatus.Rejected),
            request(RequestStatus.Expired),
        )
        assertEquals(2, ContactListLogic.pendingRequests(requests))
        assertEquals(0, ContactListLogic.pendingRequests(emptyList()))
    }

    @Test
    fun `the avatar shows the first character as it is written`() {
        assertEquals("É", ContactListLogic.initialOf("  élodie"))
        assertEquals("😀", ContactListLogic.initialOf("😀 Smiley"))
        assertEquals("?", ContactListLogic.initialOf("   "))
    }
}
