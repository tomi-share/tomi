package eu.shaffe.tomi.share

/**
 * Heuristics deciding whether a piece of text "looks like a secret" (password, token, key).
 * The result is only a suggestion: the user can always change the "secret" switch.
 *
 * Same rule, same order and same test cases as `SecretDetector.swift` (Apple) and `looks_like_secret` in
 * `apps/windows/src-tauri/src/detect.rs` (Windows). AGENTS.md, "Duplicated on purpose": a change here is made in the three
 * in the same commit.
 */
object SecretDetector {

    private val PASSWORD_MANAGER_PACKAGES = setOf(
        "com.dashlane",
        "com.x8bit.bitwarden",
        "com.bitwarden.authenticator",
        "com.agilebits.onepassword",
        "com.onepassword.android",
        "org.keepassdroid",
        "keepass2android.keepass2android",
        "com.lastpass.lpandroid",
        "proton.android.pass",
        "me.proton.android.pass",
    )

    private val KNOWN_TOKEN_PREFIXES = listOf("sk-", "ghp_", "gho_", "github_pat_", "xoxb-", "xoxp-", "AKIA", "AIza", "eyJ")

    private val EMAIL = Regex("^[^@\\s]+@[^@\\s]+\\.[A-Za-z]{2,}$")

    /** True when the share comes from a known password manager. */
    fun isPasswordManager(sourcePackage: String?): Boolean =
        sourcePackage != null && sourcePackage in PASSWORD_MANAGER_PACKAGES

    /**
     * A recognisable private-key block, or a single word (no whitespace, not a link, an email address or a Windows path) that
     * starts with a well-known token prefix or mixes character classes (three of lower case, upper case, digits and symbols; or
     * two with digits from 20 characters on, like a hex digest). Lengths are UTF-16 units.
     */
    fun looksLikeSecret(text: String?): Boolean {
        val value = text?.trim() ?: return false
        if (value.isEmpty()) return false
        if (value.contains("-----BEGIN") && value.contains("PRIVATE KEY")) return true
        if (value.any { it.isWhitespace() }) return false
        if (value.length < MIN_LENGTH || value.length > MAX_LENGTH) return false
        if (value.contains("://") || EMAIL.matches(value) || isWindowsPath(value)) return false
        if (KNOWN_TOKEN_PREFIXES.any { value.startsWith(it) } && value.length >= 16) return true

        var lower = false
        var upper = false
        var digit = false
        var symbol = false
        for (ch in value) {
            when {
                ch.isLowerCase() -> lower = true
                ch.isUpperCase() -> upper = true
                ch.isDigit() -> digit = true
                else -> symbol = true
            }
        }
        val classes = listOf(lower, upper, digit, symbol).count { it }
        return classes >= 3 || (classes == 2 && digit && value.length >= LONG_TOKEN_LENGTH)
    }

    /** "C:\..." or "C:/...": a path copied from a file manager or a terminal is never a password. */
    private fun isWindowsPath(value: String): Boolean =
        value.length >= 3 &&
            (value[0] in 'a'..'z' || value[0] in 'A'..'Z') &&
            value[1] == ':' &&
            (value[2] == '\\' || value[2] == '/')

    private const val MIN_LENGTH = 8
    private const val MAX_LENGTH = 512
    private const val LONG_TOKEN_LENGTH = 20
}
