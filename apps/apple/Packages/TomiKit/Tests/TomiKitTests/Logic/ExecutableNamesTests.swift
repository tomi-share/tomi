import XCTest
@testable import TomiKit

// Port of apps/android/app/src/test/java/eu/shaffe/tomi/ui/contacts/ExecutableNamesTest.kt, the reference suite of the "this file is a
// program" warning. The same list and the same cases must be written for Windows too (AGENTS.md, "Duplicated on purpose"): keep this
// file, Android's and the Windows one aligned.
final class ExecutableNamesTests: XCTestCase {
    private func assertExecutable(_ names: String..., file: StaticString = #filePath, line: UInt = #line) {
        for name in names { XCTAssertTrue(ExecutableNames.isExecutable(name), "\(name) should warn", file: file, line: line) }
    }

    private func assertPlain(_ names: String..., file: StaticString = #filePath, line: UInt = #line) {
        for name in names { XCTAssertFalse(ExecutableNames.isExecutable(name), "\(name) should not warn", file: file, line: line) }
    }

    func testEveryExtensionOfTheListIsAProgram() {
        let expected: Set<String> = [
            "exe", "msi", "msix", "bat", "cmd", "com", "scr", "pif", "ps1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "cpl", "jar",
            "apk", "aab", "xapk", "app", "dmg", "pkg", "sh", "command", "lnk", "reg", "appimage", "deb", "rpm", "run", "iso",
            "msp", "mst", "appx", "appxbundle", "msixbundle", "scf", "url", "inf", "psm1", "psd1", "ps1xml", "vb", "wsc", "gadget",
            "application", "xbap", "chm", "xll", "settingcontent-ms", "jnlp", "mjs",
            "py", "pyw", "pl", "rb", "bash", "zsh", "csh", "ksh", "desktop", "ipa", "workflow", "img", "vhd", "vhdx",
        ]
        XCTAssertEqual(ExecutableNames.extensions, expected)
        for ext in expected { assertExecutable("file.\(ext)") }
    }

    func testTheScriptsAndPackagesOfOtherSystemsWarnToo() {
        assertExecutable(
            "setup.msp", "App.APPX", "site.url", "run.py", "tool.pyw", "x.pl", "x.rb", "x.bash", "x.zsh", "x.desktop", "app.ipa",
            "disk.vhdx", "help.chm", "x.settingcontent-ms", "mod.mjs"
        )
        assertExecutable("report.pdf.url", "photo.png.py")
    }

    func testTheCaseOfTheExtensionDoesNotMatter() {
        assertExecutable("SETUP.EXE", "Setup.Exe", "tool.AppImage", "run.SH", "X.Jar")
    }

    func testADoubleExtensionIsJudgedByItsLastOne() {
        assertExecutable("invoice.pdf.exe", "photo.jpg.scr", "notes.txt.bat", "a.b.c.sh")
        assertPlain("invoice.exe.pdf", "setup.exe.txt")
    }

    func testAnArchiveOrADocumentIsNotAProgram() {
        assertPlain("x.tar.gz", "archive.zip", "report.pdf", "photo.png", "notes.txt", "data.json", "movie.mp4", "deck.pptx", "bundle.tar")
    }

    func testTrailingSpacesAndDotsDoNotHideTheExtension() {
        // The last two are a no-break space and a zero-width space.
        assertExecutable(
            "invoice.exe ", "invoice.exe.", "invoice.exe..", "invoice.exe . ", "invoice.exe \t", "invoice.exe\u{00A0}", "invoice.exe\u{200B}"
        )
        assertExecutable("invoice.pdf.exe   ")
    }

    func testANameWithoutAnExtensionIsNotAProgram() {
        assertPlain("exe", "README", "Makefile", "", "   ", "...", ". .")
    }

    func testTheWordAloneIsNotAnExtensionButADotfileIs() {
        assertPlain("exe", "sh", "app")
        // A name that is only a dot and the word is an extension with an empty name: the warning errs on the safe side.
        assertExecutable(".exe", ".sh")
    }

    func testALookAlikeIsNotAProgram() {
        assertPlain("file.exec", "file.exes", "file.shx", "file.jsx", "file.jsonc", "file.appx2", "file.pdf", "file.pyc", "file.pls", "file.rbx")
    }

    func testTheLanguageOfThePhoneDoesNotChangeTheAnswer() {
        // In Turkish, "I".lowercase() is a dotless i: the comparison must not depend on the language of the device. Swift's `lowercased()`
        // is the locale-free one, so the same capitals warn whatever the device says.
        assertExecutable("SETUP.EXE", "FILE.MSI", "TOOL.APPIMAGE")
        assertPlain("file.pdf")
        XCTAssertEqual("I".lowercased(), "i")
    }
}
