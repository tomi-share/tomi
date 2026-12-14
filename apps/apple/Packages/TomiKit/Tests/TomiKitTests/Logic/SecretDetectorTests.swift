import XCTest
@testable import TomiKit

// The cases of apps/android/.../share/SecretDetectorTest.kt (Android) and of the `secret_*` tests of
// apps/windows/src-tauri/src/detect.rs (Windows), one for one: a change here is made there too. Only `nil` and the
// password managers are Android and Apple only.
final class SecretDetectorTests: XCTestCase {
    func testMixedSingleWordsAreSecrets() {
        XCTAssertTrue(SecretDetector.looksLikeSecret("Tr0ub4dor&3"))
        XCTAssertTrue(SecretDetector.looksLikeSecret("  correcthorse9Battery!  "))
        XCTAssertTrue(SecretDetector.looksLikeSecret("p@ssw0rd"))
        XCTAssertTrue(SecretDetector.looksLikeSecret("kJ8#mQ2$vL9!"))
        XCTAssertTrue(SecretDetector.looksLikeSecret("Ab1!efgh"))
        XCTAssertTrue(SecretDetector.looksLikeSecret("Ab1!🔑🔑"))
    }

    func testLongDigitTokensAreSecrets() {
        XCTAssertTrue(SecretDetector.looksLikeSecret("3f9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c"))
        XCTAssertTrue(SecretDetector.looksLikeSecret("abc123def456ghi789jk"))
        XCTAssertFalse(SecretDetector.looksLikeSecret("abc123def456ghi789j"))
        XCTAssertTrue(SecretDetector.looksLikeSecret("123e4567-e89b-12d3-a456-426614174000"))
    }

    func testKnownTokenPrefixesAndPrivateKeysAreSecrets() {
        XCTAssertTrue(SecretDetector.looksLikeSecret("ghp_abcdefghijklmnopqrstuvwxyz"))
        XCTAssertTrue(SecretDetector.looksLikeSecret("  ghp_AbCdEf0123456789xyz  "))
        XCTAssertTrue(SecretDetector.looksLikeSecret("ghp_abcdefghijkl"))
        XCTAssertFalse(SecretDetector.looksLikeSecret("ghp_abcdefghijk"))
        XCTAssertTrue(SecretDetector.looksLikeSecret("-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----"))
    }

    func testOrdinaryTextIsNotASecret() {
        XCTAssertFalse(SecretDetector.looksLikeSecret("Rendez-vous demain à 14 h"))
        XCTAssertFalse(SecretDetector.looksLikeSecret("bonjour"))
        XCTAssertFalse(SecretDetector.looksLikeSecret("Password"))
        XCTAssertFalse(SecretDetector.looksLikeSecret("crayon-lune"))
        XCTAssertFalse(SecretDetector.looksLikeSecret("correct horse battery staple"))
        XCTAssertFalse(SecretDetector.looksLikeSecret("Hello everyone 42!"))
        XCTAssertFalse(SecretDetector.looksLikeSecret("1234567890"))
        XCTAssertFalse(SecretDetector.looksLikeSecret(""))
        XCTAssertFalse(SecretDetector.looksLikeSecret("   "))
        XCTAssertFalse(SecretDetector.looksLikeSecret(nil))
    }

    func testLinksEmailsAndPathsAreNotSecrets() {
        XCTAssertFalse(SecretDetector.looksLikeSecret("https://example.org/A1b2C3d4E5"))
        XCTAssertFalse(SecretDetector.looksLikeSecret("https://example.org/a?b=1&c=2"))
        XCTAssertFalse(SecretDetector.looksLikeSecret("jean.dupont42@example.org"))
        XCTAssertFalse(SecretDetector.looksLikeSecret("C:\\Users\\alice\\file.txt"))
        XCTAssertFalse(SecretDetector.looksLikeSecret("D:/projets/Tomi2/notes.md"))
    }

    func testTooShortOrTooLongIsNotASecret() {
        XCTAssertFalse(SecretDetector.looksLikeSecret("Ab1!"))
        XCTAssertFalse(SecretDetector.looksLikeSecret("a1!"))
        XCTAssertFalse(SecretDetector.looksLikeSecret("Ab1!efg"))
        XCTAssertTrue(SecretDetector.looksLikeSecret(String(repeating: "Aa1!", count: 128)))
        XCTAssertFalse(SecretDetector.looksLikeSecret(String(repeating: "Aa1!", count: 128) + "x"))
        XCTAssertFalse(SecretDetector.looksLikeSecret(String(repeating: "A1!", count: 300)))
        XCTAssertTrue(SecretDetector.looksLikeSecret("sk-proj-" + String(repeating: "aB3dE5", count: 25)))
    }

    func testKnownPasswordManagersAreRecognised() {
        XCTAssertTrue(SecretDetector.isPasswordManager("com.x8bit.bitwarden"))
        XCTAssertFalse(SecretDetector.isPasswordManager("com.android.chrome"))
        XCTAssertFalse(SecretDetector.isPasswordManager(nil))
    }
}
