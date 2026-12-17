//! The command line of `tomi`, parsed by hand (no argument-parsing dependency for three commands).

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Parsed {
    Help,
    Version,
    Status,
    Send(SendArgs),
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

pub const USAGE: &str = "\
tomi - send things to your Tomi space from the command line (Windows)

Usage:
  tomi send [--secret] [--title TITLE] [-t TEXT | -] [FILE...]
  tomi status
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
