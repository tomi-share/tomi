package eu.shaffe.tomi.share

/**
 * Detects Markdown syntax; the result is only a display hint (`source_format`), never a restriction.
 *
 * Wide on purpose: one sign is enough (a heading, one list line, a quote, a table, emphasis, strike, inline code, a link, a
 * fence), because a text shown raw with its `*` and `#` is the common frustration and the receiver can always switch to the
 * source. What keeps a text plain is having no sign at all: an emphasis mark must hug a word on both sides (`2 * 3 * 4`,
 * `*.txt`, `snake_case` are not emphasis). The same patterns, in the same order, are in `detect.rs` (Windows) and
 * `ContentDetectors.swift` (Apple): keep the three aligned, with the same cases in the three test suites.
 */
object MarkdownDetector {
    private val PATTERNS = listOf(
        // Heading, bullet (task lists included), numbered line, fence, quote, table delimiter row.
        "^[ \\t]{0,3}#{1,6}[ \\t]+\\S",
        "^[ \\t]*[-*+][ \\t]+\\S",
        "^[ \\t]*\\d{1,9}[.)][ \\t]+\\S",
        "^[ \\t]*(?:```|~~~)",
        "^[ \\t]{0,3}>[ \\t]*\\S",
        "^[ \\t]*\\|?[ \\t]*:?-+:?[ \\t]*(?:\\|[ \\t]*:?-+:?[ \\t]*)+\\|?[ \\t]*\\r?$",
        // Link, bold (`**` and `__`), italic (`*` and `_`), strike, inline code.
        "\\[[^\\]\\n]+\\]\\([^)\\s]+\\)",
        "\\*\\*[^*\\n]+\\*\\*",
        "(?:^|[^\\p{L}\\p{N}_])__[^\\s_](?:[^_\\n]*[^\\s_])?__(?:$|[^\\p{L}\\p{N}_])",
        "(?:^|[^\\p{L}\\p{N}*])\\*[^\\s*](?:[^*\\n]*[^\\s*])?\\*(?:$|[^\\p{L}\\p{N}*])",
        "(?:^|[^\\p{L}\\p{N}_])_[^\\s_](?:[^_\\n]*[^\\s_])?_(?:$|[^\\p{L}\\p{N}_])",
        "~~[^\\s~](?:[^~\\n]*[^\\s~])?~~",
        "`[^`\\n]+`",
    ).map { Regex(it, RegexOption.MULTILINE) }

    fun looksLikeMarkdown(text: String): Boolean = PATTERNS.any { it.containsMatchIn(text) }
}

/**
 * Decides whether an HTML flavour (clipboard or share) tells anything the plain text does not. Same rules as
 * `detect.rs` (Windows) and `HtmlFlavour` (Apple): keep the three aligned.
 *
 * Browsers and editors put an HTML flavour on every copy, even a plain selection (`<meta><span>text</span>`), and copy raw
 * Markdown as one `<div>` per line. Neither is a rendering: only real formatting tags are.
 */
object HtmlFlavour {
    enum class Richness {
        /** Nothing but wrappers. */
        Plain,

        /** Only lines and paragraphs (`div`, `p`, `br`, at least three of them), no formatting tag. */
        Layout,

        /** Real formatting tags: links, emphasis, headings, lists, tables, code... */
        Formatted,
    }

    private val FORMATTING_TAGS = setOf(
        "a", "b", "strong", "i", "em", "u", "ul", "ol", "li", "h1", "h2", "h3", "h4", "h5", "h6",
        "table", "pre", "code", "blockquote", "img", "hr",
    )
    private val LAYOUT_TAGS = setOf("p", "div", "br")
    private val TAG_NAME = Regex("<([A-Za-z0-9]+)")
    private const val LAYOUT_MIN_TAGS = 3

    fun richness(html: String): Richness {
        var layout = 0
        for (match in TAG_NAME.findAll(html)) {
            val name = match.groupValues[1].lowercase(java.util.Locale.ROOT)
            if (name in FORMATTING_TAGS) return Richness.Formatted
            if (name in LAYOUT_TAGS) layout++
        }
        return if (layout >= LAYOUT_MIN_TAGS) Richness.Layout else Richness.Plain
    }

    /**
     * True when [html] is worth sending next to [plain]. Wrappers are not. Lines of HTML are not either when the plain text is
     * Markdown (the receivers would lay the raw `# Title` / `- item` out as HTML instead of rendering them).
     * [plain] is null when the HTML is all there is.
     */
    fun isWorthKeeping(html: String, plain: String?): Boolean = when (richness(html)) {
        Richness.Formatted -> true
        Richness.Layout -> plain == null || !MarkdownDetector.looksLikeMarkdown(plain)
        Richness.Plain -> false
    }
}

/** Minimal HTML to plain text conversion used only when an app shares HTML without a plain text version. */
object HtmlText {
    private val BLOCK_BREAKS = Regex("(?i)<(br\\s*/?|/p|/div|/h[1-6]|/li|/tr)>")
    private val SCRIPT_STYLE = Regex("(?is)<(script|style)\\b.*?</\\1>")
    private val TAGS = Regex("<[^>]*>")
    private val MULTI_NEWLINES = Regex("\n{3,}")

    fun toPlain(html: String): String {
        val noScripts = SCRIPT_STYLE.replace(html, "")
        val withBreaks = BLOCK_BREAKS.replace(noScripts, "\n")
        return TAGS.replace(withBreaks, "")
            .replace("&nbsp;", " ")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&#39;", "'")
            .replace("&amp;", "&")
            .lines().joinToString("\n") { it.trim() }
            .replace(MULTI_NEWLINES, "\n\n")
            .trim()
    }
}

/** Tells whether a `content://` authority is served by Tomi itself. */
fun interface OwnAuthorityCheck {
    /** [authority] is the authority of the URI as returned by `Uri.getAuthority()`, possibly with a `userId@` prefix. */
    fun isOwn(authority: String): Boolean
}

/**
 * Asks the system who owns a content authority, instead of comparing strings: `owningPackageOf` is
 * `{ packageManager.resolveContentProvider(it, 0)?.packageName }` in production.
 *
 * The authority is tried as given and in lower case, because a provider lookup is exact and the caller does not
 * control the case used by the sender; the part before the last `@` (Android's `userId@authority` form) is ignored.
 * If the lookup itself fails, the URI is treated as ours: refusing a file is better than leaking one.
 */
class PackageManagerOwnAuthorityCheck(
    private val ownPackage: String,
    private val owningPackageOf: (authority: String) -> String?,
) : OwnAuthorityCheck {
    override fun isOwn(authority: String): Boolean {
        val bare = authority.substringAfterLast('@')
        return setOf(bare, bare.lowercase(java.util.Locale.ROOT)).any { candidate ->
            try {
                owningPackageOf(candidate) == ownPackage
            } catch (_: RuntimeException) {
                true
            }
        }
    }
}

/** Decides which content:// URIs received through an intent we agree to read. */
object StreamPolicy {
    /**
     * Only `content://` URIs are accepted. `file://` URIs (which could point at this app's private files)
     * and content URIs served by this very app are refused, so another app cannot make Tomi send its own data.
     * [scheme] and [authority] are what `Uri.getScheme()` / `Uri.getAuthority()` return.
     */
    fun isAcceptable(scheme: String?, authority: String?, own: OwnAuthorityCheck): Boolean {
        if (!"content".equals(scheme, ignoreCase = true)) return false
        if (authority.isNullOrEmpty() || authority.substringAfterLast('@').isEmpty()) return false
        return !own.isOwn(authority)
    }

    /**
     * Same decision for a URI kept as a string. It is parsed like `android.net.Uri` does (the authority is
     * percent-decoded), so `content://eu.shaffe%2Etomi.provider/x` cannot slip through.
     */
    fun isAcceptableUri(uri: String, own: OwnAuthorityCheck): Boolean {
        val parsed = try {
            java.net.URI(uri)
        } catch (_: java.net.URISyntaxException) {
            return false
        }
        return isAcceptable(parsed.scheme, parsed.authority, own)
    }

    const val DEFAULT_MAX_FILE_BYTES: Long = 30L * 1024 * 1024
    /** The largest file of this space, as the core last said (the relay may set another one). */
    @Volatile
    var maxFileBytes: Long = DEFAULT_MAX_FILE_BYTES
    /** An offer to a contact keeps its own limit (`spec/contacts-v1.md`). */
    const val MAX_OFFER_FILE_BYTES: Long = 25L * 1024 * 1024
    const val MAX_ITEM_BYTES: Long = 100L * 1024 * 1024
    /** Files in one item: what every app offers (`spec/api-v1.md` 2.8, `MAX_ITEM_FILES` of the core). */
    const val MAX_STREAMS: Int = 32
}
