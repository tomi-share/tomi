package eu.shaffe.tomi.ui.contacts

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The "this file is a program" warning of a request. The same list and the same cases must be written for Windows and Apple (AGENTS.md,
 * "Duplicated on purpose"): this is the reference suite for them.
 */
class ExecutableNamesTest {
    private fun assertExecutable(vararg names: String) = names.forEach { assertTrue("$it should warn", ExecutableNames.isExecutable(it)) }
    private fun assertPlain(vararg names: String) = names.forEach { assertFalse("$it should not warn", ExecutableNames.isExecutable(it)) }

    @Test
    fun everyExtensionOfTheListIsAProgram() {
        val expected = setOf(
            "exe", "msi", "msix", "bat", "cmd", "com", "scr", "pif", "ps1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta", "cpl", "jar",
            "apk", "aab", "xapk", "app", "dmg", "pkg", "sh", "command", "lnk", "reg", "appimage", "deb", "rpm", "run", "iso",
            "msp", "mst", "appx", "appxbundle", "msixbundle", "scf", "url", "inf", "psm1", "psd1", "ps1xml", "vb", "wsc", "gadget",
            "application", "xbap", "chm", "xll", "settingcontent-ms", "jnlp", "mjs",
            "py", "pyw", "pl", "rb", "bash", "zsh", "csh", "ksh", "desktop", "ipa", "workflow", "img", "vhd", "vhdx",
        )
        assertEquals(expected, ExecutableNames.EXTENSIONS)
        expected.forEach { assertExecutable("file.$it") }
    }

    @Test
    fun theScriptsAndPackagesOfOtherSystemsWarnToo() {
        assertExecutable("setup.msp", "App.APPX", "site.url", "run.py", "tool.pyw", "x.pl", "x.rb", "x.bash", "x.zsh", "x.desktop", "app.ipa", "disk.vhdx", "help.chm", "x.settingcontent-ms", "mod.mjs")
        assertExecutable("report.pdf.url", "photo.png.py")
    }

    @Test
    fun theCaseOfTheExtensionDoesNotMatter() {
        assertExecutable("SETUP.EXE", "Setup.Exe", "tool.AppImage", "run.SH", "X.Jar")
    }

    @Test
    fun aDoubleExtensionIsJudgedByItsLastOne() {
        assertExecutable("invoice.pdf.exe", "photo.jpg.scr", "notes.txt.bat", "a.b.c.sh")
        assertPlain("invoice.exe.pdf", "setup.exe.txt")
    }

    @Test
    fun anArchiveOrADocumentIsNotAProgram() {
        assertPlain("x.tar.gz", "archive.zip", "report.pdf", "photo.png", "notes.txt", "data.json", "movie.mp4", "deck.pptx", "bundle.tar")
    }

    @Test
    fun trailingSpacesAndDotsDoNotHideTheExtension() {
        assertExecutable("invoice.exe ", "invoice.exe.", "invoice.exe..", "invoice.exe . ", "invoice.exe \t", "invoice.exe ", "invoice.exe​")
        assertExecutable("invoice.pdf.exe   ")
    }

    @Test
    fun aNameWithoutAnExtensionIsNotAProgram() {
        assertPlain("exe", "README", "Makefile", "", "   ", "...", ". .")
    }

    @Test
    fun theWordAloneIsNotAnExtensionButADotfileIs() {
        assertPlain("exe", "sh", "app")
        // A name that is only a dot and the word is an extension with an empty name: the warning errs on the safe side.
        assertExecutable(".exe", ".sh")
    }

    @Test
    fun aLookAlikeIsNotAProgram() {
        assertPlain("file.exec", "file.exes", "file.shx", "file.jsx", "file.jsonc", "file.appx2", "file.pdf", "file.pyc", "file.pls", "file.rbx")
    }

    @Test
    fun theLocaleOfThePhoneDoesNotChangeTheAnswer() {
        val saved = java.util.Locale.getDefault()
        try {
            // In Turkish, "I".lowercase() is a dotless i: the comparison must not depend on the language of the device.
            java.util.Locale.setDefault(java.util.Locale.forLanguageTag("tr-TR"))
            assertExecutable("SETUP.EXE", "FILE.MSI", "TOOL.APPIMAGE")
            assertPlain("file.pdf")
        } finally {
            java.util.Locale.setDefault(saved)
        }
    }
}
