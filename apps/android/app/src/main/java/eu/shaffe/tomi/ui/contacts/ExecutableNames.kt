package eu.shaffe.tomi.ui.contacts

import java.util.Locale

/**
 * "This file is a program": the warning of a request that carries one (`spec/contacts-v1.md` 7.1, `docs/contacts-direct-sharing.md` 5).
 *
 * It is a hint computed by the app from the sanitised name (the core already dropped control and format characters, the path characters and
 * the spaces and dots at both ends), never a restriction: the person can still accept. Only the LAST extension counts, because that is the one
 * the system acts on: `invoice.pdf.exe` is a program, `archive.tar.gz` is not. Trailing spaces and dots are dropped here too, so that a name
 * that reaches this function unsanitised (`invoice.exe .`) cannot hide its extension.
 *
 * This list exists once per platform on purpose (AGENTS.md, "Duplicated on purpose"): here, in Apple's `ExecutableNames.swift`
 * (`apps/apple/Packages/TomiKit`, same cases in `ExecutableNamesTests.swift`) and, to come, in Windows (`apps/windows`). The three must stay
 * aligned, with the same cases in the three test suites: a change to the list is made in all of them in the same commit
 * (`docs/contacts-direct-sharing.md` 14.8, 14.9).
 */
object ExecutableNames {
    /** Lower case, without the dot. Installers, scripts, shortcuts, disk images and packages of the desktop and mobile systems. */
    val EXTENSIONS: Set<String> = setOf(
        "exe", "msi", "msix", "bat", "cmd", "com", "scr", "pif", "ps1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "cpl", "jar",
        "apk", "aab", "xapk", "app", "dmg", "pkg", "sh", "command", "lnk", "reg", "appimage", "deb", "rpm", "run", "iso",
        // Windows installers, packages and shortcuts, scripting and application formats that run or load code when opened.
        "msp", "mst", "appx", "appxbundle", "msixbundle", "scf", "url", "inf", "psm1", "psd1", "ps1xml", "vb", "wsc", "gadget",
        "application", "xbap", "chm", "xll", "settingcontent-ms", "jnlp", "mjs",
        // Scripts and launchers of the other systems: interpreters, shells, desktop entries, iOS and macOS packages, disk images.
        "py", "pyw", "pl", "rb", "bash", "zsh", "csh", "ksh", "desktop", "ipa", "workflow", "img", "vhd", "vhdx",
    )

    /** Whether the last extension of [name] is one of [EXTENSIONS], whatever its case, however many extensions come before it. */
    fun isExecutable(name: String): Boolean {
        val trimmed = name.trimEnd { it == '.' || isBlank(it) }
        val dot = trimmed.lastIndexOf('.')
        if (dot < 0) return false
        val extension = trimmed.substring(dot + 1).trim { isBlank(it) }
        return extension.lowercase(Locale.ROOT) in EXTENSIONS
    }

    /** White space of any kind, the non-breaking and the zero-width ones included: they would hide the end of a name. */
    private fun isBlank(c: Char): Boolean =
        Character.isWhitespace(c) || Character.isSpaceChar(c) || Character.getType(c) == Character.FORMAT.toInt()
}
