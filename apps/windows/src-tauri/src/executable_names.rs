//! "This file is a program": the warning of a request that carries one (`spec/contacts-v1.md` 7.1,
//! `docs/contacts-direct-sharing.md` 5).
//!
//! It is a hint computed by the app from the sanitised name (the core already dropped control and format
//! characters, the path characters and the spaces and dots at both ends), never a restriction: the person
//! can still accept. Only the LAST extension counts, because that is the one the system acts on:
//! `invoice.pdf.exe` is a program, `archive.tar.gz` is not. Trailing spaces and dots are dropped here too,
//! so that a name that reaches this function unsanitised (`invoice.exe .`) cannot hide its extension.
//!
//! **This list exists once per platform on purpose** (AGENTS.md, "Duplicated on purpose"): Android
//! (`ExecutableNames.kt`, the reference suite is `ExecutableNamesTest.kt`), Apple (`ExecutableNames.swift`,
//! `ExecutableNamesTests.swift`) and here. The three must stay aligned, with the same cases in the three
//! test suites: a change to the list is made in all of them in the same commit.
//!
//! Differences with the other two, none of which changes an answer for a name the core can send:
//! * "white space of any kind" is `char::is_whitespace` (Unicode `White_Space`: the no-break space, the
//!   line and paragraph separators, `U+0085`...) or a space separator or a format character (general
//!   categories `Zs`, `Zl`, `Zp`, `Cf`, the zero-width and bidirectional marks included), the second
//!   written out below because the standard library has no general category. Java's `isWhitespace` also
//!   counts the four control characters `U+001C` to `U+001F`; the core never lets a control character
//!   into a name.
//! * `to_lowercase` of Rust is the full Unicode mapping and does not depend on the language of the PC
//!   (Turkish "I" included), like `Locale.ROOT` on Android and `lowercased()` on Apple.

/// Lower case, without the dot. Installers, scripts, shortcuts, disk images and packages of the desktop and
/// mobile systems.
pub const EXTENSIONS: &[&str] = &[
    "exe",
    "msi",
    "msix",
    "bat",
    "cmd",
    "com",
    "scr",
    "pif",
    "ps1",
    "vbs",
    "vbe",
    "js",
    "jse",
    "wsf",
    "wsh",
    "hta",
    "cpl",
    "jar",
    "apk",
    "aab",
    "xapk",
    "app",
    "dmg",
    "pkg",
    "sh",
    "command",
    "lnk",
    "reg",
    "appimage",
    "deb",
    "rpm",
    "run",
    "iso",
    // Windows installers, packages and shortcuts, scripting and application formats that run or load code
    // when opened.
    "msp",
    "mst",
    "appx",
    "appxbundle",
    "msixbundle",
    "scf",
    "url",
    "inf",
    "psm1",
    "psd1",
    "ps1xml",
    "vb",
    "wsc",
    "gadget",
    "application",
    "xbap",
    "chm",
    "xll",
    "settingcontent-ms",
    "jnlp",
    "mjs",
    // Scripts and launchers of the other systems: interpreters, shells, desktop entries, iOS and macOS
    // packages, disk images.
    "py",
    "pyw",
    "pl",
    "rb",
    "bash",
    "zsh",
    "csh",
    "ksh",
    "desktop",
    "ipa",
    "workflow",
    "img",
    "vhd",
    "vhdx",
];

/// A format character (general category `Cf`): the zero-width, bidirectional and invisible ones that would
/// hide the end of a name.
fn is_format(c: char) -> bool {
    matches!(c as u32,
        0x00AD | 0x0600..=0x0605 | 0x061C | 0x06DD | 0x070F | 0x0890..=0x0891 | 0x08E2 | 0x180E
        | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF
        | 0xFFF9..=0xFFFB | 0x110BD | 0x110CD | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3
        | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F)
}

/// White space of any kind, the non-breaking and the zero-width ones included: they would hide the end of a
/// name.
fn is_blank(c: char) -> bool {
    c.is_whitespace() || is_format(c)
}

/// Whether the last extension of `name` is one of [`EXTENSIONS`], whatever its case, however many
/// extensions come before it.
pub fn is_executable(name: &str) -> bool {
    let trimmed = name.trim_end_matches(|c| c == '.' || is_blank(c));
    let Some(dot) = trimmed.rfind('.') else {
        return false;
    };
    let extension = trimmed[dot + 1..].trim_matches(is_blank).to_lowercase();
    EXTENSIONS.contains(&extension.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn assert_executable(names: &[&str]) {
        for n in names {
            assert!(is_executable(n), "{n} should warn");
        }
    }

    fn assert_plain(names: &[&str]) {
        for n in names {
            assert!(!is_executable(n), "{n} should not warn");
        }
    }

    // The cases of `ExecutableNamesTest.kt` (the reference suite) and of `ExecutableNamesTests.swift`.

    #[test]
    fn every_extension_of_the_list_is_a_program() {
        let expected: HashSet<&str> = [
            "exe",
            "msi",
            "msix",
            "bat",
            "cmd",
            "com",
            "scr",
            "pif",
            "ps1",
            "vbs",
            "vbe",
            "js",
            "jse",
            "wsf",
            "wsh",
            "hta",
            "cpl",
            "jar",
            "apk",
            "aab",
            "xapk",
            "app",
            "dmg",
            "pkg",
            "sh",
            "command",
            "lnk",
            "reg",
            "appimage",
            "deb",
            "rpm",
            "run",
            "iso",
            "msp",
            "mst",
            "appx",
            "appxbundle",
            "msixbundle",
            "scf",
            "url",
            "inf",
            "psm1",
            "psd1",
            "ps1xml",
            "vb",
            "wsc",
            "gadget",
            "application",
            "xbap",
            "chm",
            "xll",
            "settingcontent-ms",
            "jnlp",
            "mjs",
            "py",
            "pyw",
            "pl",
            "rb",
            "bash",
            "zsh",
            "csh",
            "ksh",
            "desktop",
            "ipa",
            "workflow",
            "img",
            "vhd",
            "vhdx",
        ]
        .into_iter()
        .collect();
        let ours: HashSet<&str> = EXTENSIONS.iter().copied().collect();
        // No extension twice in the list, and exactly the one of the other two platforms.
        assert_eq!(ours.len(), EXTENSIONS.len());
        assert_eq!(ours, expected);
        for ext in expected {
            assert_executable(&[&format!("file.{ext}")]);
        }
    }

    #[test]
    fn the_scripts_and_packages_of_other_systems_warn_too() {
        assert_executable(&[
            "setup.msp",
            "App.APPX",
            "site.url",
            "run.py",
            "tool.pyw",
            "x.pl",
            "x.rb",
            "x.bash",
            "x.zsh",
            "x.desktop",
            "app.ipa",
            "disk.vhdx",
            "help.chm",
            "x.settingcontent-ms",
            "mod.mjs",
        ]);
        assert_executable(&["report.pdf.url", "photo.png.py"]);
    }

    #[test]
    fn the_case_of_the_extension_does_not_matter() {
        assert_executable(&["SETUP.EXE", "Setup.Exe", "tool.AppImage", "run.SH", "X.Jar"]);
    }

    #[test]
    fn a_double_extension_is_judged_by_its_last_one() {
        assert_executable(&[
            "invoice.pdf.exe",
            "photo.jpg.scr",
            "notes.txt.bat",
            "a.b.c.sh",
        ]);
        assert_plain(&["invoice.exe.pdf", "setup.exe.txt"]);
    }

    #[test]
    fn an_archive_or_a_document_is_not_a_program() {
        assert_plain(&[
            "x.tar.gz",
            "archive.zip",
            "report.pdf",
            "photo.png",
            "notes.txt",
            "data.json",
            "movie.mp4",
            "deck.pptx",
            "bundle.tar",
        ]);
    }

    #[test]
    fn trailing_spaces_and_dots_do_not_hide_the_extension() {
        // The last two are a no-break space and a zero-width space.
        assert_executable(&[
            "invoice.exe ",
            "invoice.exe.",
            "invoice.exe..",
            "invoice.exe . ",
            "invoice.exe \t",
            "invoice.exe\u{00A0}",
            "invoice.exe\u{200B}",
        ]);
        assert_executable(&["invoice.pdf.exe   "]);
    }

    #[test]
    fn a_name_without_an_extension_is_not_a_program() {
        assert_plain(&["exe", "README", "Makefile", "", "   ", "...", ". ."]);
    }

    #[test]
    fn the_word_alone_is_not_an_extension_but_a_dotfile_is() {
        assert_plain(&["exe", "sh", "app"]);
        // A name that is only a dot and the word is an extension with an empty name: the warning errs on
        // the safe side.
        assert_executable(&[".exe", ".sh"]);
    }

    #[test]
    fn a_look_alike_is_not_a_program() {
        assert_plain(&[
            "file.exec",
            "file.exes",
            "file.shx",
            "file.jsx",
            "file.jsonc",
            "file.appx2",
            "file.pdf",
            "file.pyc",
            "file.pls",
            "file.rbx",
        ]);
    }

    #[test]
    fn the_language_of_the_pc_does_not_change_the_answer() {
        // In Turkish, "I".lowercase() is a dotless i on a platform that follows the locale: the comparison
        // must not depend on the language of the device. Rust's mapping never does.
        assert_executable(&["SETUP.EXE", "FILE.MSI", "TOOL.APPIMAGE"]);
        assert_plain(&["file.pdf"]);
        assert_eq!("I".to_lowercase(), "i");
    }

    // What is Windows's own: the other format characters and separators hide nothing either.
    #[test]
    fn the_other_invisible_characters_hide_nothing_either() {
        assert_executable(&[
            "invoice.exe\u{200E}",
            "invoice.exe\u{202E}",
            "invoice.exe\u{2060}",
            "invoice.exe\u{FEFF}",
            "invoice.exe\u{3000}",
            "invoice.exe\u{2028}",
            "invoice.exe\u{00AD}",
            "invoice.\u{200B}exe",
        ]);
        assert_plain(&["invoice.pdf\u{200B}", "invoice.\u{200B}", "\u{200B}"]);
    }
}
