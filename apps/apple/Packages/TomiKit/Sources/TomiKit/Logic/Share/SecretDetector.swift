import Foundation

// Port of apps/android/app/src/main/java/eu/shaffe/tomi/share/SecretDetector.kt.

/// Heuristics deciding whether a piece of text "looks like a secret" (password, token, key).
/// The result is only a suggestion: the user can always change the "secret" switch.
///
/// Same rule, same order and same test cases as `SecretDetector.kt` (Android) and `looks_like_secret` in
/// `apps/windows/src-tauri/src/detect.rs` (Windows). AGENTS.md, "Duplicated on purpose": a change here is made in the three
/// in the same commit.
public enum SecretDetector {
    /// Android package names of the known password managers. On iOS the share extension has no
    /// referrer: `sourcePackage` is whatever identifier the app can obtain (bundle id), often nil.
    private static let passwordManagerPackages: Set<String> = [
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
    ]

    private static let knownTokenPrefixes = ["sk-", "ghp_", "gho_", "github_pat_", "xoxb-", "xoxp-", "AKIA", "AIza", "eyJ"]

    private static let email = try! NSRegularExpression(pattern: "\\A[^@\\s]+@[^@\\s]+\\.[A-Za-z]{2,}\\z")

    private static let minLength = 8
    private static let maxLength = 512
    private static let longTokenLength = 20

    /// True when the share comes from a known password manager.
    public static func isPasswordManager(_ sourcePackage: String?) -> Bool {
        guard let sourcePackage else { return false }
        return passwordManagerPackages.contains(sourcePackage)
    }

    /// A recognisable private-key block, or a single word (no whitespace, not a link, an email address or a Windows path) that
    /// starts with a well-known token prefix or mixes character classes (three of lower case, upper case, digits and symbols;
    /// or two with digits from 20 characters on, like a hex digest). Lengths are UTF-16 units.
    public static func looksLikeSecret(_ text: String?) -> Bool {
        guard let value = text?.trimmingCharacters(in: .whitespacesAndNewlines) else { return false }
        if value.isEmpty { return false }
        if value.contains("-----BEGIN") && value.contains("PRIVATE KEY") { return true }
        if value.contains(where: \.isWhitespace) { return false }
        // Lengths and classes follow Kotlin, which works on UTF-16 units (Java chars): never weaker than Android.
        let length = value.utf16.count
        if length < minLength || length > maxLength { return false }
        if value.contains("://") || isEmail(value) || isWindowsPath(value) { return false }
        if knownTokenPrefixes.contains(where: { value.hasPrefix($0) }) && length >= 16 { return true }

        var lower = false
        var upper = false
        var digit = false
        var symbol = false
        for scalar in value.unicodeScalars {
            // A character outside the BMP is two Java chars (surrogates), neither a letter nor a digit there.
            if scalar.value > 0xFFFF {
                symbol = true
            } else if scalar.properties.isLowercase {
                lower = true
            } else if scalar.properties.isUppercase {
                upper = true
            } else if scalar.properties.generalCategory == .decimalNumber {
                digit = true
            } else {
                symbol = true
            }
        }
        let classes = [lower, upper, digit, symbol].filter { $0 }.count
        return classes >= 3 || (classes == 2 && digit && length >= longTokenLength)
    }

    private static func isEmail(_ value: String) -> Bool {
        email.firstMatch(in: value, range: NSRange(location: 0, length: (value as NSString).length)) != nil
    }

    /// "C:\..." or "C:/...": a path copied from a file manager or a terminal is never a password.
    private static func isWindowsPath(_ value: String) -> Bool {
        let units = Array(value.utf16.prefix(3))
        guard units.count == 3 else { return false }
        let letter = (units[0] >= 0x41 && units[0] <= 0x5A) || (units[0] >= 0x61 && units[0] <= 0x7A)
        // ":" then "\" or "/".
        return letter && units[1] == 0x3A && (units[2] == 0x5C || units[2] == 0x2F)
    }
}
