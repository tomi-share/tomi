import Foundation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/ui/contacts/ExecutableNames.kt: "this file is a program", the warning of a request
// that carries one (spec/contacts-v1.md 7.1, docs/contacts-direct-sharing.md 5).

/// A hint computed by the app from the sanitised name (the core already dropped control and format characters, the path characters and
/// the spaces and dots at both ends), never a restriction: the person can still accept. Only the LAST extension counts, because that is
/// the one the system acts on: `invoice.pdf.exe` is a program, `archive.tar.gz` is not. Trailing spaces and dots are dropped here too, so
/// that a name that reaches this function unsanitised (`invoice.exe .`) cannot hide its extension.
///
/// **This list exists once per platform on purpose** (AGENTS.md, "Duplicated on purpose"): Android (`ExecutableNames.kt`, the reference
/// suite is `ExecutableNamesTest.kt`), Apple (this file) and, to come, Windows (`apps/windows`). The three must stay aligned, with the
/// same cases in the three test suites: a change to one extension list is made in all of them in the same commit.
public enum ExecutableNames {
    /// Lower case, without the dot. Installers, scripts, shortcuts, disk images and packages of the desktop and mobile systems.
    public static let extensions: Set<String> = [
        "exe", "msi", "msix", "bat", "cmd", "com", "scr", "pif", "ps1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "cpl", "jar",
        "apk", "aab", "xapk", "app", "dmg", "pkg", "sh", "command", "lnk", "reg", "appimage", "deb", "rpm", "run", "iso",
        // Windows installers, packages and shortcuts, scripting and application formats that run or load code when opened.
        "msp", "mst", "appx", "appxbundle", "msixbundle", "scf", "url", "inf", "psm1", "psd1", "ps1xml", "vb", "wsc", "gadget",
        "application", "xbap", "chm", "xll", "settingcontent-ms", "jnlp", "mjs",
        // Scripts and launchers of the other systems: interpreters, shells, desktop entries, iOS and macOS packages, disk images.
        "py", "pyw", "pl", "rb", "bash", "zsh", "csh", "ksh", "desktop", "ipa", "workflow", "img", "vhd", "vhdx",
    ]

    /// Whether the last extension of `name` is one of `extensions`, whatever its case, however many extensions come before it.
    public static func isExecutable(_ name: String) -> Bool {
        var scalars = Array(name.unicodeScalars)
        while let last = scalars.last, last == "." || isBlank(last) { scalars.removeLast() }
        guard let dot = scalars.lastIndex(of: ".") else { return false }
        var extensionScalars = Array(scalars[(dot + 1)...])
        while let first = extensionScalars.first, isBlank(first) { extensionScalars.removeFirst() }
        while let last = extensionScalars.last, isBlank(last) { extensionScalars.removeLast() }
        var text = String.UnicodeScalarView()
        text.append(contentsOf: extensionScalars)
        // `lowercased()` does not depend on the language of the device (Turkish "I" included).
        return extensions.contains(String(text).lowercased())
    }

    /// White space of any kind, the non-breaking and the zero-width ones included: they would hide the end of a name.
    private static func isBlank(_ scalar: Unicode.Scalar) -> Bool {
        if scalar.properties.isWhitespace { return true }
        switch scalar.properties.generalCategory {
        case .spaceSeparator, .lineSeparator, .paragraphSeparator, .format: return true
        default: return false
        }
    }
}
