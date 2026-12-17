//! Makes the `tomi` command usable in a terminal: puts the folder the installer ships it in
//! (`<folder of the app>\bin`) on the PATH of the current Windows user while the person has turned
//! "Command line" on, and takes it off when they turn it off.
//!
//! The PATH belongs to the user, so it is handled with care:
//!
//! - it is read and written as raw UTF-16, its type (`REG_EXPAND_SZ` or `REG_SZ`) is kept, and no
//!   other entry is expanded, reordered, cleaned or dropped;
//! - the folder goes last and only once, so a `tomi` that was already reachable keeps its priority;
//! - only the folder of *this* installation is ever added or removed (a copy built by hand with
//!   `cargo install` is someone else's entry);
//! - a value that is not understood is left alone.
//!
//! The uninstaller does the removal through this same code (`--remove-cli-from-path`, see
//! `installer-hooks.nsh`): NSIS cannot, its strings are cut at 1024 characters.

/// Argument of the uninstaller: undo [`sync`] and exit, without starting the app.
pub const REMOVE_ARG: &str = "--remove-cli-from-path";

#[cfg(not(windows))]
pub use other::*;
#[cfg(windows)]
pub use win::*;

/// The command line is Windows only.
#[cfg(not(windows))]
mod other {
    pub fn sync(_wanted: impl FnOnce() -> bool) -> std::io::Result<()> {
        Ok(())
    }
    pub fn is_on_path() -> bool {
        false
    }
    pub fn remove_for_uninstall() -> bool {
        true
    }
}

const SEPARATOR: u16 = b';' as u16;

/// One entry as it is compared: no surrounding spaces or quotes, no final `\`, any case.
fn comparable(entry: &[u16]) -> String {
    String::from_utf16_lossy(entry)
        .trim()
        .trim_matches('"')
        .trim_end_matches(['\\', '/'])
        .to_lowercase()
}

fn contains(path: &[u16], dir: &str) -> bool {
    let dir = comparable(&dir.encode_utf16().collect::<Vec<_>>());
    path.split(|c| *c == SEPARATOR)
        .any(|entry| comparable(entry) == dir)
}

/// `path` with `dir` at the end; `None` when it is already there. A final `;` is kept final, so
/// that [`without_dir`] gives back exactly what there was.
fn with_dir(path: &[u16], dir: &str) -> Option<Vec<u16>> {
    if contains(path, dir) {
        return None;
    }
    let mut new = path.to_vec();
    let ended = path.last() == Some(&SEPARATOR);
    if !path.is_empty() && !ended {
        new.push(SEPARATOR);
    }
    new.extend(dir.encode_utf16());
    if ended {
        new.push(SEPARATOR);
    }
    Some(new)
}

/// `path` without any entry for `dir`, everything else untouched; `None` when there is none.
fn without_dir(path: &[u16], dir: &str) -> Option<Vec<u16>> {
    if !contains(path, dir) {
        return None;
    }
    let dir = comparable(&dir.encode_utf16().collect::<Vec<_>>());
    let kept: Vec<&[u16]> = path
        .split(|c| *c == SEPARATOR)
        .filter(|entry| comparable(entry) != dir)
        .collect();
    Some(kept.join(&SEPARATOR))
}

#[cfg(windows)]
mod win {
    use std::borrow::Cow;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;

    use winreg::enums::{RegType, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE};
    use winreg::{RegKey, RegValue};

    use super::{contains, with_dir, without_dir};

    const VALUE: &str = "Path";
    const TOOL: &str = "tomi.exe";
    /// Windows refuses an environment variable longer than this (in UTF-16 units).
    const MAX_VALUE: usize = 32_767;

    /// One change at a time: the person may flip the switch faster than the registry follows.
    static CHANGING: Mutex<()> = Mutex::new(());

    /// Brings the PATH in line with the setting. `wanted` is read once no other change is in
    /// progress, so the last state of the switch wins. Does nothing when there is nothing to do.
    /// Turning on fails when this copy of the app has no `tomi.exe` next to it (a development build).
    pub fn sync(wanted: impl FnOnce() -> bool) -> io::Result<()> {
        let _one = crate::lock(&CHANGING);
        let dir = tool_dir()?;
        let changed = if wanted() {
            if !dir.join(TOOL).is_file() {
                return Err(io::ErrorKind::NotFound.into());
            }
            add(&environment(KEY_QUERY_VALUE | KEY_SET_VALUE)?, &dir)?
        } else {
            remove(&environment(KEY_QUERY_VALUE | KEY_SET_VALUE)?, &dir)?
        };
        if changed {
            // Not awaited: a window that is slow to answer must not hold the settings.
            std::thread::spawn(announce);
        }
        Ok(())
    }

    /// A new terminal finds the `tomi` of this installation.
    pub fn is_on_path() -> bool {
        tool_dir().is_ok_and(|dir| {
            dir.join(TOOL).is_file()
                && environment(KEY_QUERY_VALUE)
                    .and_then(|env| read(&env))
                    .ok()
                    .flatten()
                    .is_some_and(|v| contains(&v.0, &dir.to_string_lossy()))
        })
    }

    /// For the uninstaller ([`super::REMOVE_ARG`]): takes the folder off the PATH and waits until
    /// the other programs have been told. Returns whether the PATH is clean.
    pub fn remove_for_uninstall() -> bool {
        let removed = tool_dir().and_then(|dir| {
            let env = environment(KEY_QUERY_VALUE | KEY_SET_VALUE)?;
            remove(&env, &dir)
        });
        if matches!(removed, Ok(true)) {
            announce();
        }
        removed.is_ok()
    }

    fn environment(access: u32) -> io::Result<RegKey> {
        RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags("Environment", access)
    }

    /// `<folder of the app>\bin`, in its full form so that the app and the uninstaller agree.
    fn tool_dir() -> io::Result<PathBuf> {
        let exe = std::env::current_exe()?;
        let parent = exe.parent().ok_or(io::ErrorKind::NotFound)?;
        Ok(plain(parent).join("bin"))
    }

    /// The long form of a folder, without the `\\?\` prefix that a PATH entry must not have.
    fn plain(dir: &Path) -> PathBuf {
        let Ok(full) = dir.canonicalize() else {
            return dir.to_path_buf();
        };
        match full.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
            Some(rest) if !rest.starts_with(r"UNC\") => PathBuf::from(rest),
            _ => dir.to_path_buf(),
        }
    }

    /// The PATH of the user as it is stored, `None` when they have none.
    fn read(env: &RegKey) -> io::Result<Option<(Vec<u16>, RegType)>> {
        let value = match env.get_raw_value(VALUE) {
            Ok(value) => value,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let text = matches!(value.vtype, RegType::REG_SZ | RegType::REG_EXPAND_SZ);
        if !text || value.bytes.len() % 2 != 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut units: Vec<u16> = value
            .bytes
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect();
        while units.last() == Some(&0) {
            units.pop();
        }
        if units.contains(&0) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Some((units, value.vtype)))
    }

    fn write(env: &RegKey, path: &[u16], vtype: RegType) -> io::Result<()> {
        if path.len() >= MAX_VALUE {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let bytes: Vec<u8> = path
            .iter()
            .chain(std::iter::once(&0))
            .flat_map(|c| c.to_le_bytes())
            .collect();
        env.set_raw_value(
            VALUE,
            &RegValue {
                bytes: Cow::Owned(bytes),
                vtype,
            },
        )
    }

    /// Returns whether the PATH changed.
    fn add(env: &RegKey, dir: &Path) -> io::Result<bool> {
        // `;` cuts an entry and `%` starts a variable: such a folder cannot be written as is.
        let dir = match dir.to_str() {
            Some(dir) if !dir.contains([';', '%']) => dir,
            _ => return Err(io::ErrorKind::InvalidInput.into()),
        };
        let (path, vtype) = read(env)?.unwrap_or((Vec::new(), RegType::REG_EXPAND_SZ));
        match with_dir(&path, dir) {
            Some(new) => write(env, &new, vtype).map(|()| true),
            None => Ok(false),
        }
    }

    /// Returns whether the PATH changed. A PATH that held nothing else goes away with the entry.
    fn remove(env: &RegKey, dir: &Path) -> io::Result<bool> {
        let Some((path, vtype)) = read(env)? else {
            return Ok(false);
        };
        match without_dir(&path, &dir.to_string_lossy()) {
            Some(new) if new.is_empty() => env.delete_value(VALUE).map(|()| true),
            Some(new) => write(env, &new, vtype).map(|()| true),
            None => Ok(false),
        }
    }

    /// Tells the running programs (the Explorer first, which starts the terminals) that the
    /// environment changed: without it, the new PATH only counts from the next session.
    fn announce() {
        use windows::core::w;
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::UI::WindowsAndMessaging::{
            SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
        };
        // SAFETY: the string is static and NUL-terminated; the call returns once every window has
        // answered or timed out.
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                WPARAM(0),
                LPARAM(w!("Environment").as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                1000,
                None,
            );
        }
    }

    #[cfg(test)]
    mod tests {
        //! On a throwaway key of the registry: the real PATH is never touched.
        use super::*;

        struct Scratch {
            env: RegKey,
            name: String,
        }

        impl Scratch {
            fn new() -> Self {
                let name = format!(r"Software\tomi-test-{}", uuid::Uuid::new_v4());
                let (env, _) = RegKey::predef(HKEY_CURRENT_USER)
                    .create_subkey(&name)
                    .unwrap();
                Self { env, name }
            }
            fn set(&self, path: &str, vtype: RegType) {
                write(&self.env, &path.encode_utf16().collect::<Vec<_>>(), vtype).unwrap();
            }
            fn get(&self) -> Option<(String, RegType)> {
                read(&self.env)
                    .unwrap()
                    .map(|(p, t)| (String::from_utf16(&p).unwrap(), t))
            }
        }

        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(&self.name);
            }
        }

        const DIR: &str = r"C:\Users\Zoé\AppData\Local\Tomi\bin";

        #[test]
        fn adding_then_removing_gives_back_the_same_value_and_type() {
            for vtype in [RegType::REG_EXPAND_SZ, RegType::REG_SZ] {
                let s = Scratch::new();
                let before = r"%USERPROFILE%\.cargo\bin;C:\b;;C:\a;C:\b;";
                s.set(before, vtype.clone());
                assert!(add(&s.env, Path::new(DIR)).unwrap());
                assert!(!add(&s.env, Path::new(DIR)).unwrap(), "only once");
                assert_eq!(s.get(), Some((format!("{before}{DIR};"), vtype.clone())));
                assert!(remove(&s.env, Path::new(DIR)).unwrap());
                assert!(!remove(&s.env, Path::new(DIR)).unwrap());
                assert_eq!(s.get(), Some((before.to_string(), vtype)));
            }
        }

        #[test]
        fn a_long_path_is_not_cut() {
            let s = Scratch::new();
            let before = (0..600)
                .map(|i| format!(r"C:\tools\{i:05}"))
                .collect::<Vec<_>>()
                .join(";");
            assert!(before.len() > 8192);
            s.set(&before, RegType::REG_EXPAND_SZ);
            add(&s.env, Path::new(DIR)).unwrap();
            assert_eq!(s.get().unwrap().0, format!("{before};{DIR}"));
            remove(&s.env, Path::new(DIR)).unwrap();
            assert_eq!(s.get().unwrap().0, before);
        }

        #[test]
        fn a_user_without_a_path_gets_one_and_loses_it() {
            let s = Scratch::new();
            assert!(!remove(&s.env, Path::new(DIR)).unwrap());
            add(&s.env, Path::new(DIR)).unwrap();
            assert_eq!(s.get(), Some((DIR.to_string(), RegType::REG_EXPAND_SZ)));
            remove(&s.env, Path::new(DIR)).unwrap();
            assert_eq!(s.get(), None);
        }

        #[test]
        fn what_is_not_understood_is_left_alone() {
            let s = Scratch::new();
            s.env.set_value(VALUE, &7u32).unwrap();
            assert!(add(&s.env, Path::new(DIR)).is_err());
            assert!(remove(&s.env, Path::new(DIR)).is_err());
            assert_eq!(s.env.get_value::<u32, _>(VALUE).unwrap(), 7);

            s.set(r"C:\a", RegType::REG_SZ);
            for bad in [r"C:\a;b\bin", r"C:\%TEMP%\bin"] {
                assert!(add(&s.env, Path::new(bad)).is_err());
            }
            // Too long for Windows: refused, not cut.
            let long = "x".repeat(MAX_VALUE - 10);
            s.set(&long, RegType::REG_SZ);
            assert!(add(&s.env, Path::new(DIR)).is_err());
            assert_eq!(s.get().unwrap().0, long);
        }

        #[test]
        fn the_folder_is_next_to_the_app_and_carries_no_prefix() {
            let dir = tool_dir().unwrap();
            assert!(dir.ends_with("bin") && dir.is_absolute());
            assert!(!dir.to_string_lossy().starts_with(r"\\?\"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn added(path: &str, dir: &str) -> Option<String> {
        with_dir(&wide(path), dir).map(|p| String::from_utf16(&p).unwrap())
    }

    fn removed(path: &str, dir: &str) -> Option<String> {
        without_dir(&wide(path), dir).map(|p| String::from_utf16(&p).unwrap())
    }

    #[test]
    fn the_folder_goes_last_behind_any_other_tomi() {
        assert_eq!(
            added(r"C:\Users\a\.cargo\bin;C:\z", r"C:\Tomi\bin").as_deref(),
            Some(r"C:\Users\a\.cargo\bin;C:\z;C:\Tomi\bin")
        );
        assert_eq!(added("", r"C:\Tomi\bin").as_deref(), Some(r"C:\Tomi\bin"));
    }

    #[test]
    fn another_way_to_write_the_same_folder_is_not_a_second_one() {
        for same in [
            r"c:\tomi\BIN",
            r"C:\Tomi\bin\",
            r#""C:\Tomi\bin""#,
            r" C:\Tomi\bin ",
        ] {
            let path = format!(r"C:\a;{same};C:\b");
            assert_eq!(added(&path, r"C:\Tomi\bin"), None, "{same}");
            assert_eq!(
                removed(&path, r"C:\Tomi\bin").as_deref(),
                Some(r"C:\a;C:\b"),
                "{same}"
            );
        }
    }

    #[test]
    fn a_neighbour_is_not_taken_for_the_folder() {
        let path = r"C:\Tomi;C:\Tomi\bin2;D:\Tomi\bin;C:\Tomi\bin\sub";
        assert_eq!(removed(path, r"C:\Tomi\bin"), None);
        assert!(added(path, r"C:\Tomi\bin").is_some());
    }
}
