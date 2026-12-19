package eu.shaffe.tomi.ui.pairing

import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.LinkReader
import eu.shaffe.tomi.core.PairLink
import eu.shaffe.tomi.core.PairingCodeCheck
import eu.shaffe.tomi.core.SetupLink
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The help under the code field: what is asked of the core, and what is said. The answers of the core itself are tested in Rust. */
class PairingCodeHelpTest {
    /** A reader whose answers are set by the test, and that records what it was asked. */
    private class Reader(private val check: PairingCodeCheck = PairingCodeCheck.Empty, private val words: List<String> = emptyList()) : LinkReader {
        val asked = mutableListOf<String>()
        var suggested: Pair<String, Int>? = null

        override fun parsePair(text: String): PairLink? = null

        override fun parseSetup(text: String): SetupLink? = null

        override fun isInstallTokenShape(text: String) = false

        override fun checkPairingCode(text: String): PairingCodeCheck {
            asked += text
            return check
        }

        override fun suggestPairingWords(prefix: String, limit: Int): List<String> {
            suggested = prefix to limit
            return words
        }
    }

    @Test
    fun theWordBeingTypedIsTheLastRunOfLettersAfterANumber() {
        assertEquals("cra", PairingCodeHelp.typedWord("4821-cra"))
        assertEquals("rena", PairingCodeHelp.typedWord("4821 Crayon RENA"))
        // Accents and capitals are folded as the core folds them.
        assertEquals("elephant", PairingCodeHelp.typedWord("12-Éléphant"))
        // Nothing to suggest: no number before, one letter, a separator closes the word, a link, nothing.
        for (text in listOf("cra", "4821-c", "4821-crayon-", "4821-crayon ", "https://relay.example/l/pair#4821-cra", "", "4821")) {
            assertNull(text, PairingCodeHelp.typedWord(text))
        }
    }

    @Test
    fun theCoreIsAskedForTheWordsThatFit() {
        val reader = Reader(words = listOf("crayon", "crabe"))
        assertEquals(listOf("crayon", "crabe"), PairingCodeHelp.suggestions("4821-cra", reader))
        assertEquals("cra" to PairingCodeHelp.MAX_SUGGESTIONS, reader.suggested)
    }

    @Test
    fun noSuggestionIsMadeWhenNoWordIsBeingTypedOrTheOnlyWordIsTyped() {
        val reader = Reader(words = listOf("crayon"))
        assertTrue(PairingCodeHelp.suggestions("4821-", reader).isEmpty())
        assertNull(reader.suggested)
        assertTrue(PairingCodeHelp.suggestions("4821-crayon", reader).isEmpty())
    }

    @Test
    fun aSuggestedWordReplacesTheLetterBeingTyped() {
        assertEquals("4821-crayon", PairingCodeHelp.complete("4821-cra", "crayon"))
        assertEquals("4821 crayon", PairingCodeHelp.complete("4821 CRÀ", "crayon"))
        assertEquals("4821-crayon-renard", PairingCodeHelp.complete("4821-crayon-ren", "renard"))
    }

    @Test
    fun aLinkIsNotJudgedWhenAskedToSkipIt() {
        val reader = Reader(check = PairingCodeCheck.InvalidFormat)
        assertEquals(PairingCodeCheck.Empty, PairingCodeHelp.check("https://relay.example/l/contact#x", reader, skipLinks = true))
        assertTrue(reader.asked.isEmpty())
        assertEquals(PairingCodeCheck.InvalidFormat, PairingCodeHelp.check("https://relay.example/l/contact#x", reader, skipLinks = false))
        assertEquals(PairingCodeCheck.InvalidFormat, PairingCodeHelp.check("4821-a-b-c", reader, skipLinks = true))
    }

    @Test
    fun onlyAWrongOrCompleteCodeSaysSomething() {
        assertNull(PairingCodeHelp.message(PairingCodeCheck.Empty))
        assertNull(PairingCodeHelp.message(PairingCodeCheck.Incomplete))
        assertEquals(R.string.pair_check_ok, PairingCodeHelp.message(PairingCodeCheck.Valid))
        assertEquals(R.string.pair_check_channel, PairingCodeHelp.message(PairingCodeCheck.InvalidChannel))
        assertEquals(R.string.pair_check_first_word, PairingCodeHelp.message(PairingCodeCheck.UnknownFirstWord))
        assertEquals(R.string.pair_check_second_word, PairingCodeHelp.message(PairingCodeCheck.UnknownSecondWord))
        assertEquals(R.string.pair_check_format, PairingCodeHelp.message(PairingCodeCheck.InvalidFormat))
        assertTrue(PairingCodeHelp.isGood(PairingCodeCheck.Valid))
        assertFalse(PairingCodeHelp.isGood(PairingCodeCheck.InvalidFormat))
    }

    @Test
    fun everyCheckHasASentenceOrIsDeliberatelySilent() {
        val silent = setOf(PairingCodeCheck.Empty, PairingCodeCheck.Incomplete)
        for (check in PairingCodeCheck.entries) assertEquals(check.name, check in silent, PairingCodeHelp.message(check) == null)
    }
}
