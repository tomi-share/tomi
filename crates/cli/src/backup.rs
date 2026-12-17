//! `tomi backup`: the offline reading of an encrypted backup (`docs/encrypted-backup.md`). No app,
//! no network, no key on the command line.

use std::ffi::OsStr;
use std::io::{IsTerminal, Read, Write};
use std::path::Path;

use tomi_core::{extract_backup, verify_backup, BackupSummary, CoreError};
use zeroize::Zeroizing;

use crate::args::{BackupArgs, KeySource};
use crate::{EXIT_FAILED, EXIT_OK};

/// Far more than a recovery key, however it is spaced.
const MAX_KEY_BYTES: usize = 1_024;

pub fn run(
    command: BackupArgs,
    stdin: &mut dyn Read,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> u8 {
    let (BackupArgs::Verify { key, .. } | BackupArgs::Decrypt { key, .. }) = &command;
    let key = match read_key(key, stdin, err) {
        Ok(key) => key,
        Err(message) => {
            let _ = writeln!(err, "tomi: {message}");
            return EXIT_FAILED;
        }
    };
    let result = match &command {
        BackupArgs::Verify { dir, .. } => {
            verify_backup(Path::new(dir), &key).map(|s| report_verify(out, &s))
        }
        BackupArgs::Decrypt {
            dir,
            out: dest,
            include_secrets,
            ..
        } => {
            if *include_secrets {
                let _ = writeln!(
                    err,
                    "tomi: WARNING: --include-secrets writes your hidden items and their files IN CLEAR into the output directory. Delete them once you are done, and keep that directory out of synced folders."
                );
            }
            extract_backup(Path::new(dir), &key, Path::new(dest), *include_secrets)
                .map(|s| report_decrypt(out, dest, &s))
        }
    };
    match result {
        Ok(()) => EXIT_OK,
        Err(e) => {
            let _ = writeln!(err, "tomi: {}", explain(&e));
            EXIT_FAILED
        }
    }
}

/// The key as typed or saved. Messages never repeat it, nor the path given for it: that could be
/// the key, passed where the path of its file was expected.
fn read_key(
    source: &KeySource,
    stdin: &mut dyn Read,
    err: &mut dyn Write,
) -> Result<Zeroizing<String>, String> {
    // Sized once: no unwiped copy left by a reallocation.
    let mut bytes = Zeroizing::new(Vec::with_capacity(MAX_KEY_BYTES + 1));
    match source {
        KeySource::Stdin => {
            if std::io::stdin().is_terminal() {
                let _ = write!(err, "Recovery key: ");
                let _ = err.flush();
            }
            // One line, byte by byte: nothing after it is taken.
            let mut byte = [0u8; 1];
            while bytes.len() <= MAX_KEY_BYTES {
                match stdin.read(&mut byte) {
                    Ok(0) => break,
                    Ok(_) if byte[0] == b'\n' => break,
                    Ok(_) => bytes.push(byte[0]),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => return Err(format!("cannot read the standard input: {e}")),
                }
            }
        }
        KeySource::File(path) => {
            std::fs::File::open(path)
                .and_then(|f| f.take(MAX_KEY_BYTES as u64 + 1).read_to_end(&mut bytes))
                .map_err(|e| format!("cannot read the key file: {e}"))?;
        }
    }
    if bytes.len() > MAX_KEY_BYTES {
        return Err("that is too long to be a recovery key.".to_string());
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| "the recovery key is not text.")?;
    // Notepad and some shells put a byte order mark first.
    let text = text.trim_start_matches('\u{feff}').trim();
    if text.is_empty() {
        return Err("no recovery key was given.".to_string());
    }
    Ok(Zeroizing::new(text.to_owned()))
}

fn explain(e: &CoreError) -> String {
    match e {
        CoreError::DecryptionFailed => {
            "wrong recovery key, or the backup was altered or damaged.".to_string()
        }
        CoreError::StreamTruncated | CoreError::StreamTrailingData => {
            "the backup was altered or is incomplete (a file has the wrong length).".to_string()
        }
        CoreError::HistoryIncomplete => "the backup is incomplete.".to_string(),
        other => other.to_string(),
    }
}

/// A line of the report, only when there is something to count.
fn note(out: &mut dyn Write, what: &str, n: u64) {
    if n > 0 {
        let _ = writeln!(out, "{what}: {n}");
    }
}

fn counts(out: &mut dyn Write, s: &BackupSummary) {
    let _ = writeln!(
        out,
        "In the backup: items: {} (hidden: {}), files: {}",
        s.items, s.secrets, s.files
    );
    note(
        out,
        "Files no longer available when the backup was made",
        s.files_unavailable,
    );
    note(
        out,
        "Items the device could not read, not in the backup",
        s.unreadable_skipped,
    );
}

fn report_verify(out: &mut dyn Write, s: &BackupSummary) {
    let _ = writeln!(out, "The backup is complete and authentic.");
    counts(out, s);
}

fn report_decrypt(out: &mut dyn Write, dest: &OsStr, s: &BackupSummary) {
    counts(out, s);
    let _ = writeln!(
        out,
        "Written to {}: items: {}, files: {}",
        Path::new(dest).display(),
        s.items_extracted,
        s.files_extracted
    );
    note(
        out,
        "Hidden items left out (--include-secrets writes them)",
        s.secrets_skipped,
    );
    note(
        out,
        "Items left out because their expiry has passed",
        s.expired_skipped,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str =
        "00000-00000-00000-00000-00000-00000-00000-00000-00000-00000-00000-00000-00000";

    fn go(command: BackupArgs, stdin: &[u8]) -> (u8, String, String) {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut stdin = stdin;
        let code = run(command, &mut stdin, &mut out, &mut err);
        (
            code,
            String::from_utf8(out).unwrap(),
            String::from_utf8(err).unwrap(),
        )
    }

    fn nowhere() -> std::ffi::OsString {
        std::env::temp_dir()
            .join(format!("tomi-cli-no-backup-{}", std::process::id()))
            .into()
    }

    #[test]
    fn the_key_is_one_line_of_the_standard_input() {
        let mut stdin: &[u8] = b"  abc-def \r\nnot read";
        let key = read_key(&KeySource::Stdin, &mut stdin, &mut Vec::new()).unwrap();
        assert_eq!(&*key, "abc-def");
        assert_eq!(stdin, b"not read");
        for bad in [&b""[..], b"\n", &[0xff, 0xfe], &[b'A'; MAX_KEY_BYTES + 1]] {
            let mut stdin = bad;
            assert!(read_key(&KeySource::Stdin, &mut stdin, &mut Vec::new()).is_err());
        }
    }

    #[test]
    fn a_key_given_as_the_path_of_its_file_is_not_repeated() {
        let (code, out, err) = go(
            BackupArgs::Verify {
                dir: nowhere(),
                key: KeySource::File(KEY.into()),
            },
            b"",
        );
        assert_eq!(code, EXIT_FAILED);
        assert!(err.contains("key file") && !err.contains(KEY), "{err}");
        assert!(out.is_empty());
    }

    #[test]
    fn a_missing_backup_or_a_bad_key_fails_and_secrets_are_warned_about() {
        let verify = || BackupArgs::Verify {
            dir: nowhere(),
            key: KeySource::Stdin,
        };
        let (code, _, err) = go(verify(), format!("{KEY}\n").as_bytes());
        assert_eq!(code, EXIT_FAILED);
        assert!(err.contains("manifest.json"), "{err}");
        let (code, _, err) = go(verify(), b"nonsense\n");
        assert_eq!(code, EXIT_FAILED);
        assert!(
            err.contains("recovery key") && !err.contains("nonsense"),
            "{err}"
        );
        let (code, _, err) = go(
            BackupArgs::Decrypt {
                dir: nowhere(),
                out: nowhere(),
                key: KeySource::Stdin,
                include_secrets: true,
            },
            format!("{KEY}\n").as_bytes(),
        );
        assert_eq!(code, EXIT_FAILED);
        assert!(err.contains("WARNING"), "{err}");
    }
}
