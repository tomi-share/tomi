package eu.shaffe.tomi.ui.pairing

import androidx.annotation.StringRes
import eu.shaffe.tomi.R
import eu.shaffe.tomi.core.LinkReader
import eu.shaffe.tomi.core.PairingCodeCheck
import java.text.Normalizer

/**
 * Help while a pairing code is typed (spec/pairing-v1.md 4.4): what the core says about the text, and the words of the list that fit the
 * letters being typed. The reading is the core's ([LinkReader.checkPairingCode], [LinkReader.suggestPairingWords]), so the three platforms
 * agree; this object only decides what to ask and what to say.
 *
 * It never blocks: a partial code says nothing, the join button keeps its own rule, and a code judged wrong is still sent if the person
 * insists (the core has the last word). Nothing here is stored or logged, and no answer echoes the text.
 */
object PairingCodeHelp {
    /** Most words offered at once. */
    const val MAX_SUGGESTIONS = 6

    /** What the core says about [text]; [PairingCodeCheck.Empty] when [skipLinks] and the text is a link (read elsewhere). */
    fun check(text: String, links: LinkReader, skipLinks: Boolean = false): PairingCodeCheck =
        if (skipLinks && text.contains("://")) PairingCodeCheck.Empty else links.checkPairingCode(text)

    /**
     * The word being typed, folded as the core folds a code (accents and capitals do not count): the last run of letters, once a number came
     * before it, and only while the text ends on a letter (a separator closes the word). Null when no word is being typed.
     */
    fun typedWord(text: String): String? {
        if (text.contains("://") || text.lastOrNull()?.isLetter() != true) return null
        val folded = Normalizer.normalize(text, Normalizer.Form.NFD).replace(MARKS, "").lowercase()
        val tokens = folded.split(SEPARATORS).filter { it.isNotEmpty() }
        val last = tokens.lastOrNull() ?: return null
        return last.takeIf { tokens.size >= 2 && LETTERS.matches(it) }
    }

    /** The words that fit the word being typed, none when the only one is already typed in full. */
    fun suggestions(text: String, links: LinkReader): List<String> {
        val word = typedWord(text) ?: return emptyList()
        val words = links.suggestPairingWords(word, MAX_SUGGESTIONS)
        return if (words.size == 1 && words[0] == word) emptyList() else words
    }

    /** [text] with the last run of letters (accents included) replaced by [word]; what follows it stays. */
    fun complete(text: String, word: String): String = LAST_WORD.replace(text) { word + it.groupValues[1] }

    /** The sentence for [check], or null when there is nothing to say (nothing typed, or a code still being typed). */
    @StringRes
    fun message(check: PairingCodeCheck): Int? = when (check) {
        PairingCodeCheck.Valid -> R.string.pair_check_ok
        PairingCodeCheck.InvalidChannel -> R.string.pair_check_channel
        PairingCodeCheck.UnknownFirstWord -> R.string.pair_check_first_word
        PairingCodeCheck.UnknownSecondWord -> R.string.pair_check_second_word
        PairingCodeCheck.InvalidFormat -> R.string.pair_check_format
        PairingCodeCheck.Empty, PairingCodeCheck.Incomplete -> null
    }

    /** Whether the sentence of [check] is a good sign (shown calmly) rather than a warning. */
    fun isGood(check: PairingCodeCheck): Boolean = check == PairingCodeCheck.Valid

    private val MARKS = Regex("\\p{Mn}")
    private val SEPARATORS = Regex("[^a-z0-9]+")
    private val LETTERS = Regex("[a-z]{2,}")
    private val LAST_WORD = Regex("[\\p{L}\\p{M}]+([^\\p{L}\\p{M}]*)$")
}
