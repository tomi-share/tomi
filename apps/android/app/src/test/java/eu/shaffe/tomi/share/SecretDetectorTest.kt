package eu.shaffe.tomi.share

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The cases of `SecretDetectorTests.swift` (Apple) and of the `secret_*` tests of `apps/windows/src-tauri/src/detect.rs`
 * (Windows), one for one: a change here is made there too. Only `null` and the password managers are Android and Apple only.
 */
class SecretDetectorTest {

    @Test
    fun mixedSingleWordsAreSecrets() {
        assertTrue(SecretDetector.looksLikeSecret("Tr0ub4dor&3"))
        assertTrue(SecretDetector.looksLikeSecret("  correcthorse9Battery!  "))
        assertTrue(SecretDetector.looksLikeSecret("p@ssw0rd"))
        assertTrue(SecretDetector.looksLikeSecret("kJ8#mQ2\$vL9!"))
        assertTrue(SecretDetector.looksLikeSecret("Ab1!efgh"))
        assertTrue(SecretDetector.looksLikeSecret("Ab1!🔑🔑"))
    }

    @Test
    fun longDigitTokensAreSecrets() {
        assertTrue(SecretDetector.looksLikeSecret("3f9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c"))
        assertTrue(SecretDetector.looksLikeSecret("abc123def456ghi789jk"))
        assertFalse(SecretDetector.looksLikeSecret("abc123def456ghi789j"))
        assertTrue(SecretDetector.looksLikeSecret("123e4567-e89b-12d3-a456-426614174000"))
    }

    @Test
    fun knownTokenPrefixesAndPrivateKeysAreSecrets() {
        assertTrue(SecretDetector.looksLikeSecret("ghp_abcdefghijklmnopqrstuvwxyz"))
        assertTrue(SecretDetector.looksLikeSecret("  ghp_AbCdEf0123456789xyz  "))
        assertTrue(SecretDetector.looksLikeSecret("ghp_abcdefghijkl"))
        assertFalse(SecretDetector.looksLikeSecret("ghp_abcdefghijk"))
        assertTrue(SecretDetector.looksLikeSecret("-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----"))
    }

    @Test
    fun ordinaryTextIsNotASecret() {
        assertFalse(SecretDetector.looksLikeSecret("Rendez-vous demain à 14 h"))
        assertFalse(SecretDetector.looksLikeSecret("bonjour"))
        assertFalse(SecretDetector.looksLikeSecret("Password"))
        assertFalse(SecretDetector.looksLikeSecret("crayon-lune"))
        assertFalse(SecretDetector.looksLikeSecret("correct horse battery staple"))
        assertFalse(SecretDetector.looksLikeSecret("Hello everyone 42!"))
        assertFalse(SecretDetector.looksLikeSecret("1234567890"))
        assertFalse(SecretDetector.looksLikeSecret(""))
        assertFalse(SecretDetector.looksLikeSecret("   "))
        assertFalse(SecretDetector.looksLikeSecret(null))
    }

    @Test
    fun linksEmailsAndPathsAreNotSecrets() {
        assertFalse(SecretDetector.looksLikeSecret("https://example.org/A1b2C3d4E5"))
        assertFalse(SecretDetector.looksLikeSecret("https://example.org/a?b=1&c=2"))
        assertFalse(SecretDetector.looksLikeSecret("jean.dupont42@example.org"))
        assertFalse(SecretDetector.looksLikeSecret("C:\\Users\\alice\\file.txt"))
        assertFalse(SecretDetector.looksLikeSecret("D:/projets/Tomi2/notes.md"))
    }

    @Test
    fun tooShortOrTooLongIsNotASecret() {
        assertFalse(SecretDetector.looksLikeSecret("Ab1!"))
        assertFalse(SecretDetector.looksLikeSecret("a1!"))
        assertFalse(SecretDetector.looksLikeSecret("Ab1!efg"))
        assertTrue(SecretDetector.looksLikeSecret("Aa1!".repeat(128)))
        assertFalse(SecretDetector.looksLikeSecret("Aa1!".repeat(128) + "x"))
        assertFalse(SecretDetector.looksLikeSecret("A1!".repeat(300)))
        assertTrue(SecretDetector.looksLikeSecret("sk-proj-" + "aB3dE5".repeat(25)))
    }

    @Test
    fun knownPasswordManagersAreRecognised() {
        assertTrue(SecretDetector.isPasswordManager("com.x8bit.bitwarden"))
        assertFalse(SecretDetector.isPasswordManager("com.android.chrome"))
        assertFalse(SecretDetector.isPasswordManager(null))
    }
}
