package eu.shaffe.tomi.send

import eu.shaffe.tomi.core.OfferFile
import eu.shaffe.tomi.core.OfferMessage

/**
 * What a staged offer needs to be sent later by a background job: who it goes to, the suggested keep time, the message (title, text, link) and
 * the staged files. It sits in
 * `manifest.sealed` (the manifest, sealed) next to the sealed files (`cache/offer-staging/<draftId>/`) and nowhere else: NOTHING of it goes into the data of a WorkManager job,
 * which is a plain SQLite database. The file names and the message are content (AGENTS.md, golden rule 3), so [toString] prints only the shape.
 *
 * [started]: the job handed the offer to the core. It is never handed over twice (the core runs a send to its end even when the job is
 * stopped, so a second call would make a second offer).
 */
data class OfferManifest(
    /** The space id of the contact: an identifier, not a name. */
    val peer: String,
    /** The sender's suggestion to keep the files, in seconds (1 to 2 592 000); null for none. */
    val keepSecs: Long?,
    val files: List<OfferFile>,
    val started: Boolean = false,
    /** The title, the text and the link sent with the files (a manifest written before they existed has none). */
    val message: OfferMessage = OfferMessage.NONE,
    /** The content is hidden: the person confirmed it and authenticated when they sent it, and the core sends it as such or not at all. */
    val secret: Boolean = false,
) {
    override fun toString(): String = "OfferManifest(files=${files.size}, started=$started, <redacted>)"

    /** The manifest as the text that [FileOfferStaging] seals into `manifest.sealed`. */
    fun encode(): String = buildString {
        append("{\"peer\":").append(quote(peer))
        append(",\"keepSecs\":").append(keepSecs?.toString() ?: "null")
        append(",\"started\":").append(started)
        if (secret) append(",\"secret\":true")
        message.title?.let { append(",\"title\":").append(quote(it)) }
        message.text?.let { append(",\"text\":").append(quote(it)) }
        if (message.markdown) append(",\"markdown\":true")
        message.url?.let { append(",\"url\":").append(quote(it)) }
        append(",\"files\":[")
        files.forEachIndexed { index, file ->
            if (index > 0) append(',')
            append("{\"path\":").append(quote(file.path)).append(",\"name\":").append(quote(file.name)).append('}')
        }
        append("]}")
    }

    companion object {
        /** The manifest written by [encode], or null for anything else (a damaged file is not an offer). */
        fun decode(text: String): OfferManifest? = try {
            val root = Reader(text).readDocument() as? Map<*, *>
            val files = (root?.get("files") as? List<*>)?.map { entry ->
                val file = entry as? Map<*, *> ?: return null
                OfferFile(path = file["path"] as? String ?: return null, name = file["name"] as? String ?: return null)
            }
            val keep = root?.get("keepSecs")
            val title = root?.get("title")
            val text = root?.get("text")
            val url = root?.get("url")
            // Absent: not hidden (the form [encode] writes, and every manifest of before the field).
            val secret = root?.get("secret") ?: false
            val badMessage = (title != null && title !is String) || (text != null && text !is String) || (url != null && url !is String)
            if (root == null || files == null || (keep != null && keep !is Long) || badMessage || secret !is Boolean) {
                null
            } else {
                OfferManifest(
                    peer = root["peer"] as? String ?: return null,
                    keepSecs = keep as Long?,
                    files = files,
                    started = root["started"] == true,
                    message = OfferMessage(title = title, text = text, markdown = root["markdown"] == true, url = url),
                    secret = secret,
                )
            }
        } catch (_: IllegalArgumentException) {
            null
        }

        private fun quote(text: String): String = buildString {
            append('"')
            for (c in text) {
                when {
                    c == '"' -> append("\\\"")
                    c == '\\' -> append("\\\\")
                    c == '\n' -> append("\\n")
                    c == '\r' -> append("\\r")
                    c == '\t' -> append("\\t")
                    c < ' ' -> append("\\u").append(c.code.toString(16).padStart(4, '0'))
                    else -> append(c)
                }
            }
            append('"')
        }
    }

    /** A reader for the small subset of JSON [encode] writes: objects, arrays, strings, integers, booleans and null. */
    private class Reader(private val text: String) {
        private var pos = 0

        fun readDocument(): Any? {
            val value = readValue()
            skipSpace()
            require(pos == text.length) { "trailing characters" }
            return value
        }

        private fun skipSpace() {
            while (pos < text.length && text[pos].isWhitespace()) pos++
        }

        private fun peek(): Char {
            skipSpace()
            require(pos < text.length) { "unexpected end" }
            return text[pos]
        }

        private fun expect(c: Char) {
            require(peek() == c) { "expected a character" }
            pos++
        }

        private fun readValue(): Any? = when (val c = peek()) {
            '{' -> readObject()
            '[' -> readArray()
            '"' -> readString()
            't' -> literal("true", true)
            'f' -> literal("false", false)
            'n' -> literal("null", null)
            else -> if (c == '-' || c.isDigit()) readNumber() else throw IllegalArgumentException("unexpected character")
        }

        private fun literal(word: String, value: Any?): Any? {
            require(text.startsWith(word, pos)) { "unexpected literal" }
            pos += word.length
            return value
        }

        private fun readNumber(): Long {
            val start = pos
            if (text[pos] == '-') pos++
            while (pos < text.length && text[pos].isDigit()) pos++
            return text.substring(start, pos).toLongOrNull() ?: throw IllegalArgumentException("bad number")
        }

        private fun readObject(): Map<String, Any?> {
            expect('{')
            val map = LinkedHashMap<String, Any?>()
            if (peek() == '}') {
                pos++
                return map
            }
            while (true) {
                val key = readString()
                expect(':')
                map[key] = readValue()
                when (peek()) {
                    ',' -> pos++
                    '}' -> {
                        pos++
                        return map
                    }
                    else -> throw IllegalArgumentException("bad object")
                }
            }
        }

        private fun readArray(): List<Any?> {
            expect('[')
            val list = ArrayList<Any?>()
            if (peek() == ']') {
                pos++
                return list
            }
            while (true) {
                list += readValue()
                when (peek()) {
                    ',' -> pos++
                    ']' -> {
                        pos++
                        return list
                    }
                    else -> throw IllegalArgumentException("bad array")
                }
            }
        }

        private fun readString(): String {
            expect('"')
            val out = StringBuilder()
            while (true) {
                require(pos < text.length) { "unterminated string" }
                val c = text[pos++]
                when (c) {
                    '"' -> return out.toString()
                    '\\' -> {
                        require(pos < text.length) { "unterminated escape" }
                        when (val e = text[pos++]) {
                            '"', '\\', '/' -> out.append(e)
                            'n' -> out.append('\n')
                            'r' -> out.append('\r')
                            't' -> out.append('\t')
                            'b' -> out.append('\b')
                            'f' -> out.append('\u000C')
                            'u' -> {
                                require(pos + 4 <= text.length) { "short unicode escape" }
                                out.append(text.substring(pos, pos + 4).toInt(16).toChar())
                                pos += 4
                            }
                            else -> throw IllegalArgumentException("bad escape")
                        }
                    }
                    else -> out.append(c)
                }
            }
        }
    }
}
