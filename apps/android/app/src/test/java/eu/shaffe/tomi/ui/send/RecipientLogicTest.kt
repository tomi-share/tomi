package eu.shaffe.tomi.ui.send

import eu.shaffe.tomi.core.ContactLinkState
import eu.shaffe.tomi.core.FakeContactsCore.Companion.fakeContact
import eu.shaffe.tomi.share.ExpiryChoice
import eu.shaffe.tomi.share.ExpiryPolicy
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.Instant

/** The "Recipient" section: who the chips show, who can be chosen, and what choosing a contact does to the rest of the form. */
class RecipientLogicTest {
    private fun peer(n: Int) = "00000000-0000-4000-8000-00000000000$n"

    private fun contact(n: Int, name: String, used: Long? = null, favourite: Boolean = false, state: ContactLinkState = ContactLinkState.Active) =
        fakeContact(peer(n), name, state = state, lastUsed = used?.let { Instant.ofEpochSecond(it) }).copy(favourite = favourite)

    private val lea = Recipient.Contact(peer(1), "Léa")

    private fun rules(
        recipient: Recipient,
        hasText: Boolean,
        hasFiles: Boolean,
        secret: Boolean,
        receivesHidden: Boolean = true,
        filesIncomplete: Boolean = false,
    ) = RecipientLogic.rules(recipient, hasText, hasFiles, secret, receivesHidden, filesIncomplete)

    // --- the rules of the form ---

    @Test
    fun `my devices is the default and every quick path stays on it`() {
        assertEquals(Recipient.MyDevices, RecipientLogic.QUICK_PATH)
        for (secret in listOf(false, true)) {
            val rules = rules(Recipient.MyDevices, hasText = true, hasFiles = false, secret = secret)
            assertTrue(rules.canSend)
            assertEquals(RecipientHint.None, rules.hint)
            assertFalse(rules.expiryIsSuggestion)
            assertFalse("nothing to confirm", RecipientLogic.needsConfirmation(Recipient.MyDevices, secret))
        }
    }

    @Test
    fun `a contact gets a message, files, or both`() {
        for ((hasText, hasFiles) in listOf(false to true, true to false, true to true)) {
            val rules = rules(lea, hasText = hasText, hasFiles = hasFiles, secret = false, receivesHidden = false)
            assertTrue("text=$hasText files=$hasFiles", rules.canSend)
            assertEquals(RecipientHint.Approval, rules.hint)
        }
    }

    @Test
    fun `an empty draft goes to nobody`() {
        val rules = rules(lea, hasText = false, hasFiles = false, secret = false)
        assertFalse(rules.canSend)
        assertFalse(rules(lea, hasText = false, hasFiles = false, secret = true).canSend)
        assertEquals("the line still says that the contact accepts first", RecipientHint.Approval, rules.hint)
    }

    @Test
    fun `hidden content that cannot be read, then an incomplete share, are said before the approval`() {
        // The length of the message is no rule of the form: a contact has the limit of an item (1 MiB in all), which the core checks.
        assertEquals(
            RecipientHint.HiddenNotSupported,
            rules(lea, hasText = true, hasFiles = true, secret = true, receivesHidden = false, filesIncomplete = true).hint,
        )
        for (secret in listOf(false, true)) {
            val incomplete = rules(lea, hasText = true, hasFiles = true, secret = secret, filesIncomplete = true)
            assertFalse(incomplete.canSend)
            assertEquals(RecipientHint.FilesIncomplete, incomplete.hint)
        }
    }

    @Test
    fun `hidden content goes only to a contact who can read it, and is always confirmed`() {
        for ((hasText, hasFiles) in listOf(false to true, true to false, true to true)) {
            val rules = rules(lea, hasText = hasText, hasFiles = hasFiles, secret = true)
            assertTrue("text=$hasText files=$hasFiles", rules.canSend)
            assertEquals(RecipientHint.Approval, rules.hint)
            assertFalse("never After reading", ExpiryChoice.AfterFirstRead in rules.expiryOptions)
            val old = rules(lea, hasText = hasText, hasFiles = hasFiles, secret = true, receivesHidden = false)
            assertFalse(old.canSend)
            assertEquals(RecipientHint.HiddenNotSupported, old.hint)
        }
        assertTrue(RecipientLogic.needsConfirmation(lea, hidden = true))
        assertFalse(RecipientLogic.needsConfirmation(lea, hidden = false))
    }

    @Test
    fun `a contact who cannot read hidden content is disabled for it only, and stays chosen`() {
        val old = contact(1, "Léa").copy(canSendHidden = false)
        assertEquals(ContactAvailability.Ready, RecipientLogic.availability(old))
        assertEquals(ContactAvailability.NoHidden, RecipientLogic.availability(old, hidden = true))
        assertEquals(ContactAvailability.Ready, RecipientLogic.availability(contact(1, "Léa"), hidden = true))
        assertEquals("the other reasons come first", ContactAvailability.Blocked, RecipientLogic.availability(old.copy(blocked = true), hidden = true))
        assertFalse(RecipientLogic.receivesHidden(lea, listOf(old)))
        assertTrue(RecipientLogic.receivesHidden(lea, listOf(contact(1, "Léa"))))
        assertTrue("not listed yet: looked up again when sending", RecipientLogic.receivesHidden(lea, emptyList()))
        assertTrue(RecipientLogic.receivesHidden(Recipient.MyDevices, listOf(old)))
        // Chosen before the content became hidden: never replaced behind the person's back.
        assertEquals(lea, RecipientLogic.resolve(lea, listOf(old)))
    }

    @Test
    fun `the expiry chips of a contact drop After reading and mean a suggestion`() {
        val rules = rules(lea, hasText = false, hasFiles = true, secret = false)
        assertEquals(listOf(ExpiryChoice.Never, ExpiryChoice.Hour1, ExpiryChoice.Day1, ExpiryChoice.Day7, ExpiryChoice.Day30), rules.expiryOptions)
        assertFalse(ExpiryChoice.AfterFirstRead in rules.expiryOptions)
        assertTrue(rules.expiryIsSuggestion)
        // For the person's own devices the options are the ones of always.
        assertEquals(
            ExpiryPolicy.optionsFor(secret = true, hasAttachment = false),
            rules(Recipient.MyDevices, hasText = true, hasFiles = false, secret = true).expiryOptions,
        )
    }

    @Test
    fun `the keep time sent to the core is a number of seconds, and none for Never`() {
        assertNull(ExpiryPolicy.keepSecs(ExpiryChoice.Never))
        assertEquals(3_600L, ExpiryPolicy.keepSecs(ExpiryChoice.Hour1))
        assertEquals(86_400L, ExpiryPolicy.keepSecs(ExpiryChoice.Day1))
        assertEquals(7 * 86_400L, ExpiryPolicy.keepSecs(ExpiryChoice.Day7))
        assertEquals(30 * 86_400L, ExpiryPolicy.keepSecs(ExpiryChoice.Day30))
        // 30 days is the core's own maximum (2 592 000 s).
        assertEquals(2_592_000L, ExpiryPolicy.keepSecs(ExpiryChoice.Day30))
        // "After first read" has no duration: never a suggestion.
        assertNull(ExpiryPolicy.keepSecs(ExpiryChoice.AfterFirstRead))
        // Only a contact is given a suggestion.
        assertNull(RecipientLogic.keepSecs(Recipient.MyDevices, ExpiryChoice.Day7))
        assertEquals(7 * 86_400L, RecipientLogic.keepSecs(lea, ExpiryChoice.Day7))
    }

    @Test
    fun `turning to a contact keeps a choice it can have and drops the others to Never`() {
        assertEquals(ExpiryChoice.Day7, ExpiryPolicy.onRecipientIsContact(ExpiryChoice.Day7))
        assertEquals(ExpiryChoice.Never, ExpiryPolicy.onRecipientIsContact(ExpiryChoice.AfterFirstRead))
    }

    // --- the chip row ---

    @Test
    fun `the section is hidden with no contact`() {
        assertFalse(RecipientLogic.showsSection(emptyList()))
        assertTrue(RecipientLogic.showsSection(listOf(contact(1, "Léa"))))
    }

    @Test
    fun `the chip row shows the contacts last sent to, most recent first`() {
        val all = listOf(contact(1, "Adrien", used = 10), contact(2, "Bruno", used = 40), contact(3, "Camille", used = 30), contact(4, "Dina", used = 20))
        val row = RecipientLogic.chipRow(all)
        assertEquals(listOf("Bruno", "Camille", "Dina"), row.map { it.petname })
    }

    @Test
    fun `fewer than three recents are filled with favourites, then A to Z`() {
        val all = listOf(
            contact(1, "Zoé", used = 10),
            contact(2, "Yann", favourite = true),
            contact(3, "Alice"),
            contact(4, "Bruno"),
            contact(5, "Xavier", favourite = true),
        )
        // One recent (Zoé), then the favourites A to Z (Xavier, Yann): the row is full, Alice and Bruno stay behind "All".
        assertEquals(listOf("Zoé", "Xavier", "Yann"), RecipientLogic.chipRow(all).map { it.petname })
    }

    @Test
    fun `with no recent and no favourite the row is the first three by name`() {
        val all = listOf(contact(1, "Émile"), contact(2, "Bruno"), contact(3, "Alice"), contact(4, "Zoé"))
        // Accent-insensitive order: Alice, Bruno, Émile.
        assertEquals(listOf("Alice", "Bruno", "Émile"), RecipientLogic.chipRow(all).map { it.petname })
    }

    @Test
    fun `a contact is in the row once, even when it is recent and a favourite`() {
        val all = listOf(contact(1, "Léa", used = 5, favourite = true), contact(2, "Marc"))
        assertEquals(listOf("Léa", "Marc"), RecipientLogic.chipRow(all).map { it.petname })
    }

    @Test
    fun `the three-argument form fills the same way`() {
        val recents = listOf(contact(1, "Léa", used = 9))
        val favourites = listOf(contact(2, "Marc", favourite = true))
        val all = listOf(contact(1, "Léa", used = 9), contact(2, "Marc", favourite = true), contact(3, "Nina"), contact(4, "Omar"))
        assertEquals(listOf("Léa", "Marc", "Nina"), RecipientLogic.chipRow(recents, favourites, all).map { it.petname })
    }

    @Test
    fun `a contact chosen in the picker takes the first place of the row and the last chip makes room`() {
        val all = listOf(contact(1, "Alice"), contact(2, "Bruno"), contact(3, "Camille"), contact(4, "Zoé"))
        val row = RecipientLogic.chipRow(all, selectedPeer = peer(4))
        assertEquals(listOf("Zoé", "Alice", "Bruno"), row.map { it.petname })
        assertEquals(3, row.size)
    }

    @Test
    fun `the All chip is there only when the row does not show everybody`() {
        val three = listOf(contact(1, "Alice"), contact(2, "Bruno"), contact(3, "Camille"))
        assertFalse(RecipientLogic.showsAllChip(three, RecipientLogic.chipRow(three)))
        val four = three + contact(4, "Dina")
        assertTrue(RecipientLogic.showsAllChip(four, RecipientLogic.chipRow(four)))
    }

    // --- who can be chosen ---

    @Test
    fun `a suspended link, a contact with no confirmed device and a blocked one cannot be chosen`() {
        assertEquals(ContactAvailability.Ready, RecipientLogic.availability(contact(1, "Léa")))
        assertEquals(ContactAvailability.Suspended, RecipientLogic.availability(contact(1, "Léa", state = ContactLinkState.Suspended)))
        assertEquals(ContactAvailability.NotReady, RecipientLogic.availability(contact(1, "Léa").copy(canSend = false)))
        assertEquals(ContactAvailability.Blocked, RecipientLogic.availability(contact(1, "Léa").copy(blocked = true)))
    }

    @Test
    fun `a contact can be chosen only while the relay offers contacts and its link works`() {
        assertTrue(RecipientLogic.canChoose(contact(1, "Léa"), offered = true))
        assertFalse("contacts not offered", RecipientLogic.canChoose(contact(1, "Léa"), offered = false))
        assertFalse(RecipientLogic.canChoose(contact(1, "Léa", state = ContactLinkState.Suspended), offered = true))
        assertFalse(RecipientLogic.canChoose(contact(1, "Léa").copy(canSend = false), offered = true))
        assertFalse(RecipientLogic.canChoose(contact(1, "Léa").copy(blocked = true), offered = true))
    }

    @Test
    fun `a chosen contact that is gone or cannot receive any more is back to my devices`() {
        val contacts = listOf(contact(1, "Léa"), contact(2, "Marc", state = ContactLinkState.Suspended))
        assertEquals(Recipient.MyDevices, RecipientLogic.resolve(Recipient.MyDevices, contacts))
        assertEquals(Recipient.Contact(peer(1), "Léa"), RecipientLogic.resolve(lea, contacts))
        assertEquals(Recipient.MyDevices, RecipientLogic.resolve(Recipient.Contact(peer(2), "Marc"), contacts))
        assertEquals(Recipient.MyDevices, RecipientLogic.resolve(Recipient.Contact(peer(9), "Gone"), contacts))
        // A rename since the choice is followed.
        assertEquals(Recipient.Contact(peer(1), "Léa M."), RecipientLogic.resolve(lea, listOf(contact(1, "Léa M."))))
    }

    @Test
    fun `a recipient never prints a name`() {
        assertFalse(lea.toString().contains("Léa"))
    }

    // --- the picker ---

    @Test
    fun `the picker lists my devices, the recents, the favourites, then everybody by letter`() {
        val all = listOf(
            contact(1, "Alice", used = 5),
            contact(2, "Bruno", favourite = true),
            contact(3, "Camille"),
        )
        val model = RecipientLogic.pickerModel(all, query = "", myDevices = true)
        val shape = model.entries.map {
            when (it) {
                PickerEntry.MyDevices -> "devices"
                PickerEntry.RecentHeader -> "recent"
                PickerEntry.FavouritesHeader -> "favourites"
                is PickerEntry.AllHeader -> "all:${it.count}"
                is PickerEntry.Letter -> "letter:${it.letter}"
                is PickerEntry.Row -> "row:${it.contact.petname}"
            }
        }
        assertEquals(
            listOf(
                "devices", "recent", "row:Alice", "favourites", "row:Bruno", "all:3",
                "letter:A", "row:Alice", "letter:B", "row:Bruno", "letter:C", "row:Camille",
            ),
            shape,
        )
        assertEquals(listOf("A", "B", "C"), model.letters)
    }

    @Test
    fun `the picker of an item has no my devices row`() {
        val model = RecipientLogic.pickerModel(listOf(contact(1, "Alice")), query = "", myDevices = false)
        assertTrue(model.entries.none { it == PickerEntry.MyDevices })
    }

    @Test
    fun `the search ignores accents and case and shows only the answers`() {
        val all = listOf(contact(1, "Élodie", used = 3), contact(2, "Bruno"), contact(3, "Elodie Martin"))
        val model = RecipientLogic.pickerModel(all, query = "elo", myDevices = true)
        val rows = model.entries.filterIsInstance<PickerEntry.Row>().map { it.contact.petname }
        assertEquals(listOf("Élodie", "Elodie Martin"), rows)
        // A search wants the answer, not a second copy of it: no my devices, no recents, no favourites.
        assertTrue(model.entries.none { it == PickerEntry.MyDevices || it == PickerEntry.RecentHeader || it == PickerEntry.FavouritesHeader })
        assertEquals(2, model.matching)
        assertTrue(RecipientLogic.pickerModel(all, query = "zzz", myDevices = true).entries.isEmpty())
    }

    @Test
    fun `the index rail appears on a long list and finds a letter`() {
        val names = ('A'..'G').map { "$it-name" }
        val all = names.mapIndexed { i, name -> contact(i + 1, name) }
        val model = RecipientLogic.pickerModel(all, query = "", myDevices = false)
        assertTrue(model.showsIndex)
        val index = model.indexOfLetter("D")!!
        assertEquals(PickerEntry.Letter("D"), model.entries[index])
        assertNull(model.indexOfLetter("Z"))
        assertFalse(RecipientLogic.pickerModel(all.take(2), query = "", myDevices = false).showsIndex)
    }
}
