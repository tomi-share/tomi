//! The command line of `tomi`, parsed by hand (no argument-parsing dependency for a few commands).

use std::ffi::OsString;

/// Where the text of a `send` comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextSource {
    /// `-t TEXT`.
    Inline(String),
    /// `-`: the standard input.
    Stdin,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SendArgs {
    pub secret: bool,
    /// `--title T`, as typed: `tomi-cli-protocol` checks it.
    pub title: Option<String>,
    pub text: Option<TextSource>,
    pub files: Vec<String>,
}

/// Where the recovery key of a backup is read from. There is no way to give the key itself:
/// arguments show in the shell history and in the process list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeySource {
    /// `--key-file -`: one line of the standard input.
    Stdin,
    /// `--key-file PATH`.
    File(OsString),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackupArgs {
    Verify {
        dir: OsString,
        key: KeySource,
    },
    Decrypt {
        dir: OsString,
        out: OsString,
        key: KeySource,
        include_secrets: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed {
    Help,
    Version,
    Status,
    Send(SendArgs),
    Backup(BackupArgs),
}

/// A command line the tool does not understand: the message says what to fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageError(pub String);

fn usage(message: impl Into<String>) -> UsageError {
    UsageError(message.into())
}

fn text_of(arg: OsString) -> Result<String, UsageError> {
    arg.into_string()
        .map_err(|_| usage("An argument is not valid Unicode text."))
}

fn set_text(slot: &mut Option<TextSource>, source: TextSource) -> Result<(), UsageError> {
    if slot.is_some() {
        return Err(usage(
            "Give the text once: either -t TEXT or - (standard input), not both.",
        ));
    }
    *slot = Some(source);
    Ok(())
}

fn set_title(slot: &mut Option<String>, title: String) -> Result<(), UsageError> {
    if slot.replace(title).is_some() {
        return Err(usage("Give the title once."));
    }
    Ok(())
}

/// `args` without the program name.
pub fn parse(args: Vec<OsString>) -> Result<Parsed, UsageError> {
    let mut it = args.into_iter();
    let Some(first) = it.next() else {
        return Ok(Parsed::Help);
    };
    match text_of(first)?.as_str() {
        "help" | "--help" | "-h" => Ok(Parsed::Help),
        "version" | "--version" | "-V" => Ok(Parsed::Version),
        "status" => match it.next() {
            None => Ok(Parsed::Status),
            Some(_) => Err(usage("`tomi status` takes no argument.")),
        },
        "send" => parse_send(it),
        "backup" => parse_backup(it),
        other => Err(usage(format!("Unknown command `{other}`."))),
    }
}

fn parse_send(it: impl Iterator<Item = OsString>) -> Result<Parsed, UsageError> {
    let mut send = SendArgs::default();
    let mut options_over = false;
    let mut it = it.peekable();
    while let Some(arg) = it.next() {
        let arg = text_of(arg)?;
        if options_over || !arg.starts_with('-') || arg == "-" {
            if arg == "-" && !options_over {
                set_text(&mut send.text, TextSource::Stdin)?;
            } else {
                send.files.push(arg);
            }
            continue;
        }
        match arg.as_str() {
            "--" => options_over = true,
            "--secret" | "-s" => send.secret = true,
            "-t" | "--text" => {
                let value = it
                    .next()
                    .ok_or_else(|| usage(format!("`{arg}` needs the text that follows it.")))?;
                set_text(&mut send.text, TextSource::Inline(text_of(value)?))?;
            }
            "--title" => {
                let value = it
                    .next()
                    .ok_or_else(|| usage("`--title` needs the title that follows it."))?;
                set_title(&mut send.title, text_of(value)?)?;
            }
            _ => {
                if let Some(value) = arg.strip_prefix("--title=") {
                    set_title(&mut send.title, value.to_string())?;
                } else if let Some(value) = arg.strip_prefix("--text=") {
                    set_text(&mut send.text, TextSource::Inline(value.to_string()))?;
                } else {
                    return Err(usage(format!("Unknown option `{arg}`.")));
                }
            }
        }
    }
    if send.text.is_none() && send.files.is_empty() {
        return Err(usage(
            "Nothing to send: give some files, -t TEXT, or - to read the text from the standard input.",
        ));
    }
    Ok(Parsed::Send(send))
}

/// The arguments of `tomi backup`. **No message here repeats an argument**: one of them could be
/// the recovery key, typed where it does not belong.
fn parse_backup(mut it: impl Iterator<Item = OsString>) -> Result<Parsed, UsageError> {
    fn once(
        slot: &mut Option<OsString>,
        value: Option<OsString>,
        what: &str,
    ) -> Result<(), UsageError> {
        let value = value.ok_or_else(|| usage(format!("`{what}` needs what follows it.")))?;
        match slot.replace(value) {
            None => Ok(()),
            Some(_) => Err(usage(format!("Give `{what}` once."))),
        }
    }
    const NEVER_AN_ARGUMENT: &str = "The recovery key is never an argument: use --key-file.";

    let decrypt = match it.next().as_ref().and_then(|a| a.to_str()) {
        Some("verify") => false,
        Some("decrypt") => true,
        _ => return Err(usage("`tomi backup` takes `verify` or `decrypt`.")),
    };
    let mut dir = None;
    let mut out = None;
    let mut key = None;
    let mut include_secrets = false;
    while let Some(arg) = it.next() {
        match arg.to_str() {
            Some("--key-file") => once(&mut key, it.next(), "--key-file")?,
            Some("--out") if decrypt => once(&mut out, it.next(), "--out")?,
            Some("--include-secrets") if decrypt => include_secrets = true,
            Some(t) if t.starts_with("--key-file=") => {
                let value = OsString::from(&t["--key-file=".len()..]);
                once(&mut key, Some(value), "--key-file")?;
            }
            Some(t) if decrypt && t.starts_with("--out=") => {
                let value = OsString::from(&t["--out=".len()..]);
                once(&mut out, Some(value), "--out")?;
            }
            Some(t) if t.starts_with('-') => {
                return Err(usage(format!("Unknown option. {NEVER_AN_ARGUMENT}")));
            }
            _ => {
                if dir.replace(arg).is_some() {
                    return Err(usage(format!("Too many arguments. {NEVER_AN_ARGUMENT}")));
                }
            }
        }
    }
    let dir = dir.ok_or_else(|| usage("Give the directory of the backup."))?;
    let key = match key {
        None => {
            return Err(usage(
                "Give the recovery key with --key-file PATH, or --key-file - to read it from the standard input.",
            ))
        }
        Some(k) if k == "-" => KeySource::Stdin,
        Some(k) => KeySource::File(k),
    };
    Ok(Parsed::Backup(if decrypt {
        BackupArgs::Decrypt {
            dir,
            out: out.ok_or_else(|| usage("Give the output directory with --out DIR."))?,
            key,
            include_secrets,
        }
    } else {
        BackupArgs::Verify { dir, key }
    }))
}

pub const USAGE: &str = "\
tomi - the command line of Tomi

Usage:
  tomi send [--secret] [--title TITLE] [-t TEXT | -] [FILE...]
  tomi status
  tomi backup verify DIR --key-file PATH|-
  tomi backup decrypt DIR --out OUT --key-file PATH|- [--include-secrets]
  tomi version
  tomi help

send:
  FILE...        one or more files, sent together as one item
  -t, --text T   a text to send (alone, or next to the files)
  -              read the text from the standard input (echo hello | tomi send -)
  -s, --secret   send a hidden item (its title, text and file names are part of the secret)
  --title T      a title for the item: one line, 300 characters at most. It does not replace the
                 content. On a hidden item it is hidden too, and shows once the item is revealed

Tomi has to be running, with \"Command line\" turned on in its settings. The command can only
send: nothing of your space can be read through it. An item leaves after a few seconds, during
which Tomi can still cancel it. A secret given with -t stays in your shell history and in the
process list: prefer the standard input for it. A title always stays in both, hidden item or not:
put no secret value in it.

backup (offline: needs the backup directory and its recovery key, not the app):
  verify DIR           check every part and file of the backup; writes nothing
  decrypt DIR          write its content into OUT: items.jsonl and files/, IN CLEAR
  --key-file PATH      read the recovery key from a file, or from one line of the
                       standard input with -. It is never given as an argument.
  --out OUT            an empty or new directory (decrypt)
  --include-secrets    also write the hidden items and their files (left out otherwise)
";

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Parsed, UsageError> {
        parse(args.iter().map(OsString::from).collect())
    }

    fn send(args: &[&str]) -> SendArgs {
        match p(args).unwrap() {
            Parsed::Send(s) => s,
            other => panic!("not a send: {other:?}"),
        }
    }

    #[test]
    fn the_simple_commands() {
        assert_eq!(p(&[]).unwrap(), Parsed::Help);
        for h in ["help", "--help", "-h"] {
            assert_eq!(p(&[h]).unwrap(), Parsed::Help);
        }
        for v in ["version", "--version", "-V"] {
            assert_eq!(p(&[v]).unwrap(), Parsed::Version);
        }
        assert_eq!(p(&["status"]).unwrap(), Parsed::Status);
        assert!(p(&["status", "x"]).is_err());
        assert!(p(&["list"]).is_err());
    }

    #[test]
    fn files_text_and_stdin() {
        let s = send(&["send", "a.zip", "b c.txt"]);
        assert_eq!(s.files, ["a.zip", "b c.txt"]);
        assert!(!s.secret && s.text.is_none());

        let s = send(&["send", "-t", "hello world"]);
        assert_eq!(s.text, Some(TextSource::Inline("hello world".into())));
        let s = send(&["send", "--text=a=b", "f"]);
        assert_eq!(s.text, Some(TextSource::Inline("a=b".into())));
        assert_eq!(s.files, ["f"]);

        let s = send(&["send", "--secret", "-"]);
        assert!(s.secret);
        assert_eq!(s.text, Some(TextSource::Stdin));
        let s = send(&["send", "-s", "-t", "x"]);
        assert!(s.secret);
    }

    #[test]
    fn a_title_is_given_once_next_to_the_content() {
        let s = send(&["send", "--secret", "--title", "MCP d'un site", "-"]);
        assert_eq!(s.title.as_deref(), Some("MCP d'un site"));
        assert_eq!(s.text, Some(TextSource::Stdin));
        let s = send(&["send", "--title=-a=b", "f"]);
        assert_eq!(s.title.as_deref(), Some("-a=b"));
        for bad in [
            &["send", "--title", "t"][..],
            &["send", "f", "--title"],
            &["send", "--title", "a", "--title=b", "f"],
        ] {
            assert!(p(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_file_that_starts_with_a_dash_goes_after_double_dash() {
        let s = send(&["send", "--", "-weird", "-"]);
        assert_eq!(s.files, ["-weird", "-"]);
        assert!(s.text.is_none());
    }

    #[test]
    fn the_backup_commands() {
        assert_eq!(
            p(&["backup", "verify", "d", "--key-file", "k"]).unwrap(),
            Parsed::Backup(BackupArgs::Verify {
                dir: "d".into(),
                key: KeySource::File("k".into())
            })
        );
        assert_eq!(
            p(&["backup", "decrypt", "--key-file=-", "d", "--out", "o"]).unwrap(),
            Parsed::Backup(BackupArgs::Decrypt {
                dir: "d".into(),
                out: "o".into(),
                key: KeySource::Stdin,
                include_secrets: false
            })
        );
        assert!(matches!(
            p(&[
                "backup",
                "decrypt",
                "d",
                "--out=o",
                "--key-file",
                "-",
                "--include-secrets"
            ]),
            Ok(Parsed::Backup(BackupArgs::Decrypt {
                include_secrets: true,
                ..
            }))
        ));
    }

    #[test]
    fn a_recovery_key_on_the_command_line_is_refused_and_never_repeated() {
        const KEY: &str = "ABCDE-FGHJK";
        for bad in [
            &["backup"][..],
            &["backup", KEY],
            &["backup", "verify"],
            &["backup", "verify", "d"],
            &["backup", "verify", "d", KEY],
            &["backup", "verify", "d", "--key", KEY],
            &["backup", "verify", "d", "--key=ABCDE-FGHJK"],
            &["backup", "verify", "d", "--key-file"],
            &["backup", "verify", "d", "--key-file", "k", "--out", "o"],
            &[
                "backup",
                "verify",
                "d",
                "--key-file",
                "k",
                "--include-secrets",
            ],
            &[
                "backup",
                "verify",
                "d",
                "--key-file",
                "k",
                "--key-file",
                KEY,
            ],
            &["backup", "decrypt", "d", "--key-file", "k"],
            &["backup", "decrypt", "d", "--out", "o"],
        ] {
            let e = p(bad).unwrap_err();
            assert!(!e.0.is_empty() && !e.0.contains(KEY), "{bad:?}: {}", e.0);
        }
    }

    #[test]
    fn mistakes_are_refused_with_a_reason() {
        for bad in [
            &["send"][..],
            &["send", "--secret"],
            &["send", "-t"],
            &["send", "-t", "a", "-"],
            &["send", "-t", "a", "--text", "b"],
            &["send", "--nope", "f"],
            &["send", "-x", "f"],
        ] {
            let e = p(bad).unwrap_err();
            assert!(!e.0.is_empty(), "{bad:?}");
        }
    }
}
