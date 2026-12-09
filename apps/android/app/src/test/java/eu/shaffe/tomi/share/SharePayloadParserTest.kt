package eu.shaffe.tomi.share

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SharePayloadParserTest {
    // Stands for PackageManager.resolveContentProvider: Tomi serves exactly one authority here.
    private val own = PackageManagerOwnAuthorityCheck("eu.shaffe.tomi") { authority ->
        if (authority == "eu.shaffe.tomi.fileprovider") "eu.shaffe.tomi" else null
    }

    private fun parse(input: ShareInput) = SharePayloadParser.parse(input, own)

    @Test
    fun chromeShareWithTitleAndUrlInText() {
        val parsed = parse(ShareInput(text = "Kotlin – Wikipédia https://fr.wikipedia.org/wiki/Kotlin"))
        assertEquals("https://fr.wikipedia.org/wiki/Kotlin", parsed.url)
        assertEquals("Kotlin – Wikipédia", parsed.title)
        assertNull(parsed.text)
    }

    @Test
    fun titleAndUrlOnSeparateLines() {
        val parsed = parse(ShareInput(text = "Un article\nhttps://example.org/a?b=1&c=2"))
        assertEquals("https://example.org/a?b=1&c=2", parsed.url)
        assertEquals("Un article", parsed.title)
    }

    @Test
    fun subjectBecomesTitleAndBareUrlIsTheLink() {
        val parsed = parse(ShareInput(subject = "Titre de la page", text = "https://example.org/"))
        assertEquals("https://example.org/", parsed.url)
        assertEquals("Titre de la page", parsed.title)
        assertNull(parsed.text)
    }

    @Test
    fun subjectEqualToLeftoverIsNotDuplicated() {
        val parsed = parse(ShareInput(subject = "Titre", text = "Titre https://example.org/x"))
        assertEquals("Titre", parsed.title)
        assertNull(parsed.text)
        assertEquals("https://example.org/x", parsed.url)
    }

    @Test
    fun subjectAndDifferentLeftoverKeepsBothAsComposite() {
        val parsed = parse(ShareInput(subject = "Sujet", text = "Voir cette page https://example.org/x"))
        assertEquals("Sujet", parsed.title)
        assertEquals("Voir cette page", parsed.text?.plain)
        assertEquals("https://example.org/x", parsed.url)
    }

    @Test
    fun trailingPunctuationIsNotPartOfTheUrl() {
        val parsed = parse(ShareInput(text = "Regarde https://example.org/page."))
        assertEquals("https://example.org/page", parsed.url)
    }

    @Test
    fun balancedParenthesisStaysInTheUrl() {
        val parsed = parse(ShareInput(text = "https://en.wikipedia.org/wiki/Kotlin_(programming_language)"))
        assertEquals("https://en.wikipedia.org/wiki/Kotlin_(programming_language)", parsed.url)
    }

    @Test
    fun urlInTheMiddleOfASentenceStaysText() {
        val parsed = parse(ShareInput(text = "See https://example.org/x for details"))
        assertNull(parsed.url)
        assertEquals("See https://example.org/x for details", parsed.text?.plain)
    }

    @Test
    fun twoUrlsStayText() {
        val parsed = parse(ShareInput(text = "https://a.example/1 https://b.example/2"))
        assertNull(parsed.url)
        assertEquals("https://a.example/1 https://b.example/2", parsed.text?.plain)
    }

    @Test
    fun nonHttpSchemesAreNotLinks() {
        val parsed = parse(ShareInput(text = "javascript:alert(1)"))
        assertNull(parsed.url)
        val file = parse(ShareInput(text = "file:///data/data/eu.shaffe.tomi/x"))
        assertNull(file.url)
    }

    @Test
    fun plainTextWithSubject() {
        val parsed = parse(ShareInput(subject = "Courses", text = "Lait\nPain"))
        assertEquals("Courses", parsed.title)
        assertEquals("Lait\nPain", parsed.text?.plain)
        assertNull(parsed.url)
    }

    @Test
    fun htmlTextIsKeptNextToPlain() {
        val parsed = parse(ShareInput(text = "Bonjour monde", htmlText = "<p>Bonjour <b>monde</b></p>"))
        assertEquals("Bonjour monde", parsed.text?.plain)
        assertEquals("<p>Bonjour <b>monde</b></p>", parsed.text?.html)
    }

    @Test
    fun htmlOnlyGetsAPlainFallback() {
        val parsed = parse(ShareInput(htmlText = "<h1>Titre</h1><p>Un &amp; deux</p><script>x()</script>"))
        assertEquals("Titre\nUn & deux", parsed.text?.plain)
        assertTrue(parsed.text?.html != null)
    }

    @Test
    fun markdownSyntaxIsDetectedAsSourceFormat() {
        val parsed = parse(ShareInput(text = "# Titre\n\n- un\n- deux"))
        assertEquals("# Titre\n\n- un\n- deux", parsed.text?.markdown)
    }

    // Same cases as detect.rs (Windows) and SharePayloadParserTests.swift (Apple): keep them aligned.
    @Test
    fun markdownCopiedAsLinesOfHtmlStaysMarkdown() {
        val plain = "# Titre\n\nDécisions : a\n\n## Conclusion"
        val html = "<div># Titre</div><div><br></div><div>Décisions : a</div><div><br></div><div>## Conclusion</div>"
        val parsed = parse(ShareInput(text = plain, htmlText = html))
        assertEquals(plain, parsed.text?.markdown)
        assertNull(parsed.text?.html)
    }

    @Test
    fun aWrapperOnlyHtmlFlavourIsNotKept() {
        val parsed = parse(ShareInput(text = "# Titre\n- a", htmlText = "<meta charset='utf-8'><span style=\"color: red\"># Titre</span>"))
        assertEquals("# Titre\n- a", parsed.text?.markdown)
        assertNull(parsed.text?.html)
        val plain = parse(ShareInput(text = "bonjour", htmlText = "<meta charset='utf-8'><span>bonjour</span>"))
        assertNull(plain.text?.html)
        assertNull(plain.text?.markdown)
    }

    @Test
    fun linesOfHtmlWithoutMarkdownAreKeptAsHtml() {
        val parsed = parse(ShareInput(text = "a\nb\nc", htmlText = "<div>a</div><div>b</div><div>c</div>"))
        assertEquals("<div>a</div><div>b</div><div>c</div>", parsed.text?.html)
        assertNull(parsed.text?.markdown)
    }

    @Test
    fun formattingTagsWinOverMarkdownSyntaxInThePlainText() {
        val parsed = parse(ShareInput(text = "# Titre", htmlText = "<h1>Titre</h1>"))
        assertEquals("<h1>Titre</h1>", parsed.text?.html)
        assertNull(parsed.text?.markdown)
    }

    @Test
    fun plainSentenceIsNotMarkdown() {
        val parsed = parse(ShareInput(text = "Rendez-vous demain à 14 h."))
        assertNull(parsed.text?.markdown)
    }

    // Same cases as detect.rs (Windows) and SharePayloadParserTests.swift (Apple).
    @Test
    fun linksInATextEndBeforeThePunctuationOfTheSentence() {
        fun spans(text: String) = LinkExtractor.spans(text).map { text.substring(it) }
        assertEquals(
            listOf("https://example.org/a", "http://b.org/x?y=1"),
            spans("voir https://example.org/a, puis http://b.org/x?y=1."),
        )
        assertEquals(
            listOf("https://fr.wikipedia.org/wiki/Tomi_(ville)"),
            spans("(https://fr.wikipedia.org/wiki/Tomi_(ville))"),
        )
        assertEquals(listOf("https://a.org/x"), spans("« https://a.org/x »"))
        assertTrue(spans("ftp://a.org, example.org, https:// rien").isEmpty())
    }

    // The same two lists are in detect.rs (Windows) and SharePayloadParserTests.swift (Apple).
    @Test
    fun oneSignOfMarkdownIsEnoughAndATextWithoutAnyStaysPlain() {
        listOf(
            "# Titre", "- un seul élément", "1. Bonjour", "2) deux", "> citation", "*italique*", "un mot en _italique_ ici",
            "__gras__", "~~barré~~", "du `code` en ligne", "| a | b |\n|---|---|\n| 1 | 2 |", "a | b\n--- | ---\n1 | 2",
            "- [ ] tâche", "   ```\ncode\n```", "~~~\ncode\n~~~", "**gras**", "voir [la doc](https://a.org/doc)", "(*note*)",
            "# Titre\r\n\r\ntexte", "a | b\r\n--- | ---\r\n1 | 2",
        ).forEach { assertTrue(it, MarkdownDetector.looksLikeMarkdown(it)) }
        listOf(
            "Rendez-vous à 14h - salle 3", "#hashtag", "2 * 3 * 4 = 24", "mon_nom_de_fichier.txt",
            "snake_case_name et autre_nom", "*.txt et *.md", "a*b_c*d", "Bonjour,\nà demain",
            "voir https://example.org/a_b_c demain", "5 > 3", "prix : 3 ~ 4", "C'est l'heure", "a | b", "---", "3.14 est pi",
            "-5 degrés", "note* voir conditions*", "", "trois\nlignes\nsimples", "2026.12.08", "x = a * b; y = c * d;",
            "~approximativement~",
        ).forEach { assertFalse(it, MarkdownDetector.looksLikeMarkdown(it)) }
    }

    @Test
    fun streamsFromOtherAppsAreKeptButOwnAndFileUrisAreDropped() {
        val parsed = parse(
            ShareInput(
                streams = listOf(
                    SharedStream("content://media/external/images/1", "image/png", "a.png", 10),
                    SharedStream("content://eu.shaffe.tomi.fileprovider/x", null, null, null),
                    SharedStream("file:///data/data/eu.shaffe.tomi/databases/x", null, null, null),
                ),
            ),
        )
        assertEquals(listOf("content://media/external/images/1"), parsed.streams.map { it.uri })
    }

    @Test
    fun anIntentWithOneTextAndTwoFilesIsASingleCompositeItem() {
        val parsed = parse(
            ShareInput(
                subject = "Photos",
                text = "Voici",
                streams = listOf(
                    SharedStream("content://media/1", "image/jpeg", "1.jpg", 1),
                    SharedStream("content://media/2", "image/jpeg", "2.jpg", 2),
                ),
            ),
        )
        assertEquals("Photos", parsed.title)
        assertEquals("Voici", parsed.text?.plain)
        assertEquals(2, parsed.streams.size)
    }

    @Test
    fun filesBeyondTheLimitOfOneItemAreCountedNotSilentlyLost() {
        val streams = (1..StreamPolicy.MAX_STREAMS + 3).map { SharedStream("content://media/$it", "image/jpeg", "$it.jpg", 1) }
        val parsed = parse(ShareInput(streams = streams))
        assertEquals(StreamPolicy.MAX_STREAMS, parsed.streams.size)
        assertEquals(3, parsed.droppedStreams)
        // The reader already left some out before the parser saw the list: both counts add up.
        assertEquals(5, parse(ShareInput(streams = streams, droppedStreams = 2)).droppedStreams)
        assertEquals(0, parse(ShareInput(streams = streams.take(2))).droppedStreams)
    }

    @Test
    fun emptyShareIsEmpty() {
        assertTrue(parse(ShareInput(text = "   ", subject = "")).isEmpty)
    }

    @Test
    fun controlAndBidiCharactersAreRemoved() {
        val parsed = parse(ShareInput(subject = "A\u202EB\u0007C", text = "x"))
        assertEquals("ABC", parsed.title)
    }

    @Test
    fun sensitiveClipOrPasswordManagerMarksTheShareAsSecret() {
        assertTrue(parse(ShareInput(text = "hello world", markedSensitive = true)).looksSecret)
        assertTrue(parse(ShareInput(text = "hello world", sourcePackage = "com.dashlane")).looksSecret)
        assertFalse(parse(ShareInput(text = "hello world", sourcePackage = "com.android.chrome")).looksSecret)
    }

    @Test
    fun aPasswordLikeTokenLooksSecretButALinkNeverDoes() {
        assertTrue(parse(ShareInput(text = "Xk9#mPq2!vLw")).looksSecret)
        assertFalse(parse(ShareInput(text = "https://example.org/Xk9mPq2vLw")).looksSecret)
    }
}
