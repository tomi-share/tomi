//! `tomi`: the command line of Tomi.
//!
//! `send` and `status` talk to the Tomi app that is already running (the app owns the keys and
//! the database; this is not a second device of the space). They can **send** and ask the
//! **status**, nothing else: the channel is write-only, see `tomi-cli-protocol` and
//! `docs/threat-model.md`.
//!
//! `backup` is apart: it reads an encrypted backup offline with its recovery key, on any system,
//! without the app (`docs/encrypted-backup.md`).

mod args;
mod backup;
mod client;

use std::ffi::OsString;
use std::io::{Read, Write};
use std::process::ExitCode;

use tomi_cli_protocol::{ErrorCode, ErrorInfo, Request, Response, MAX_TEXT_BYTES};

use args::{Parsed, SendArgs, TextSource};
use client::ClientError;

const EXIT_OK: u8 = 0;
const EXIT_FAILED: u8 = 1;
const EXIT_USAGE: u8 = 2;

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let stdin = std::io::stdin();
    let code = run(
        args,
        &mut stdin.lock(),
        &mut std::io::stdout(),
        &mut std::io::stderr(),
        &client::exchange,
    );
    ExitCode::from(code)
}

type Transport<'a> = &'a dyn Fn(&Request) -> Result<Response, ClientError>;

fn run(
    args: Vec<OsString>,
    stdin: &mut dyn Read,
    out: &mut dyn Write,
    err: &mut dyn Write,
    transport: Transport<'_>,
) -> u8 {
    let parsed = match args::parse(args) {
        Ok(parsed) => parsed,
        Err(e) => {
            let _ = writeln!(err, "tomi: {}\nTry `tomi help`.", e.0);
            return EXIT_USAGE;
        }
    };
    match parsed {
        Parsed::Help => {
            let _ = write!(out, "{}", args::USAGE);
            EXIT_OK
        }
        Parsed::Version => {
            let _ = writeln!(
                out,
                "tomi {} (format {}..={}, api v{})",
                env!("CARGO_PKG_VERSION"),
                tomi_core::FORMAT_MIN,
                tomi_core::FORMAT_MAX,
                tomi_core::API_VERSION
            );
            EXIT_OK
        }
        Parsed::Status => status(out, err, transport),
        Parsed::Send(send) => send_command(send, stdin, out, err, transport),
        Parsed::Backup(command) => backup::run(command, stdin, out, err),
    }
}

fn status(out: &mut dyn Write, err: &mut dyn Write, transport: Transport<'_>) -> u8 {
    match transport(&Request::status()) {
        Ok(Response {
            ok: true,
            status: Some(s),
            ..
        }) => {
            let yes_no = |b| if b { "yes" } else { "no" };
            let _ = writeln!(out, "Tomi {} is running.", s.app_version);
            let _ = writeln!(out, "This PC belongs to a space: {}", yes_no(s.paired));
            let _ = writeln!(out, "Ready to send: {}", yes_no(s.can_send));
            if s.can_send {
                EXIT_OK
            } else {
                EXIT_FAILED
            }
        }
        Ok(response) => fail(err, response),
        Err(e) => fail_transport(err, &e),
    }
}

fn send_command(
    send: SendArgs,
    stdin: &mut dyn Read,
    out: &mut dyn Write,
    err: &mut dyn Write,
    transport: Transport<'_>,
) -> u8 {
    if send.secret && matches!(send.text, Some(TextSource::Inline(_))) {
        let _ = writeln!(
            err,
            "tomi: note: a text given with -t stays in your shell history; use `-` to read a secret from the standard input."
        );
    }
    let request = match build_request(send, stdin) {
        Ok(request) => request,
        Err(e) => {
            let _ = writeln!(err, "tomi: {e}");
            return EXIT_FAILED;
        }
    };
    match transport(&request) {
        Ok(Response {
            ok: true,
            sent: Some(s),
            ..
        }) => {
            let mut what = Vec::new();
            if s.has_text {
                what.push("a text".to_string());
            }
            if s.has_url {
                what.push("a link".to_string());
            }
            if s.files > 0 {
                what.push(format!(
                    "{} file{}",
                    s.files,
                    if s.files == 1 { "" } else { "s" }
                ));
            }
            let _ = writeln!(
                out,
                "Queued {}{}. It leaves in {} seconds; Tomi can still cancel it until then.",
                what.join(" and "),
                if s.secret { " (hidden)" } else { "" },
                s.send_in_secs
            );
            EXIT_OK
        }
        Ok(response) => fail(err, response),
        Err(e) => fail_transport(err, &e),
    }
}

/// The request for a `send`: the text read, the files made absolute and checked. Nothing of a
/// file is read here: the app opens the files itself.
fn build_request(send: SendArgs, stdin: &mut dyn Read) -> Result<Request, String> {
    let text = match send.text {
        None => None,
        Some(TextSource::Inline(t)) => Some(t),
        Some(TextSource::Stdin) => Some(read_stdin(stdin)?),
    };
    let mut files = Vec::with_capacity(send.files.len());
    for arg in &send.files {
        let absolute =
            std::path::absolute(arg).map_err(|e| format!("cannot use the path `{arg}`: {e}"))?;
        match std::fs::metadata(&absolute) {
            Ok(m) if m.is_file() => {}
            Ok(_) => return Err(format!("`{arg}` is not a file (folders cannot be sent).")),
            Err(e) => return Err(format!("cannot read `{arg}`: {e}")),
        }
        files.push(
            absolute
                .into_os_string()
                .into_string()
                .map_err(|_| format!("the path `{arg}` is not valid Unicode text."))?,
        );
    }
    let request = Request::send(send.secret, text, files).with_title(send.title);
    request.check_shape().map_err(|e| e.message)?;
    Ok(request)
}

/// The standard input as text, up to what one item can hold. The text stays in memory.
fn read_stdin(stdin: &mut dyn Read) -> Result<String, String> {
    let mut bytes = Vec::new();
    stdin
        .take(MAX_TEXT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("cannot read the standard input: {e}"))?;
    if bytes.len() > MAX_TEXT_BYTES {
        return Err(
            "the text on the standard input is too large for one item (1 MB at most); send it as a file instead."
                .to_string(),
        );
    }
    let mut text = String::from_utf8(bytes).map_err(|_| {
        "the standard input is not UTF-8 text; send it as a file instead.".to_string()
    })?;
    // `echo x |` adds a line ending that is not part of what was meant.
    if text.ends_with('\n') {
        text.pop();
        if text.ends_with('\r') {
            text.pop();
        }
    }
    Ok(text)
}

const HOW_TO_TURN_ON: &str =
    "Start Tomi on this PC and turn on \"Command line\" in its settings (off by default).";

fn fail(err: &mut dyn Write, response: Response) -> u8 {
    let info = response
        .error
        .unwrap_or_else(|| ErrorInfo::new(ErrorCode::Unknown, "Tomi's answer is not understood."));
    let hint = match info.code {
        ErrorCode::Disabled => format!("\n{HOW_TO_TURN_ON}"),
        ErrorCode::NotPaired => "\nOpen Tomi and add this PC to your space first.".to_string(),
        ErrorCode::Busy => "\nTry again in a moment.".to_string(),
        _ => String::new(),
    };
    let _ = writeln!(err, "tomi: {}{hint}", info.message);
    EXIT_FAILED
}

fn fail_transport(err: &mut dyn Write, e: &ClientError) -> u8 {
    let message = match e {
        ClientError::Unsupported => "this command works on Windows only.".to_string(),
        ClientError::Unreachable if cfg!(windows) => format!("cannot reach Tomi. {HOW_TO_TURN_ON}"),
        ClientError::Unreachable => {
            "cannot reach Tomi. No app for this system offers \"Command line\" yet (the Windows one does)."
                .to_string()
        }
        ClientError::Timeout => "Tomi did not answer in time. Nothing was confirmed.".to_string(),
        ClientError::BadAnswer => {
            "Tomi answered something this tool does not understand. Are Tomi and the tomi tool of the same version?"
                .to_string()
        }
        ClientError::Io(e) => format!("cannot talk to Tomi: {e}"),
    };
    let _ = writeln!(err, "tomi: {message}");
    EXIT_FAILED
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use tomi_cli_protocol::{SentInfo, StatusInfo};

    fn os(args: &[&str]) -> Vec<OsString> {
        args.iter().map(OsString::from).collect()
    }

    struct Run {
        code: u8,
        out: String,
        err: String,
        requests: Vec<Request>,
    }

    fn go(args: &[&str], stdin: &[u8], answer: Result<Response, ClientError>) -> Run {
        let seen = RefCell::new(Vec::new());
        let answer = RefCell::new(Some(answer));
        let transport = |r: &Request| {
            seen.borrow_mut().push(r.clone());
            answer.borrow_mut().take().expect("one request only")
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut stdin = stdin;
        let code = run(os(args), &mut stdin, &mut out, &mut err, &transport);
        Run {
            code,
            out: String::from_utf8(out).unwrap(),
            err: String::from_utf8(err).unwrap(),
            requests: seen.into_inner(),
        }
    }

    fn sent(files: usize, secret: bool) -> Response {
        Response::sent(SentInfo {
            id: "job".into(),
            secret,
            has_text: files == 0,
            has_url: false,
            files,
            send_in_secs: 3,
        })
    }

    fn temp_file(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("tomi-cli-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, b"x").unwrap();
        path
    }

    #[test]
    fn help_and_version_need_no_app() {
        let r = go(&["help"], b"", Err(ClientError::Unreachable));
        assert_eq!(r.code, EXIT_OK);
        assert!(r.out.contains("tomi send") && r.requests.is_empty());
        let r = go(&["version"], b"", Err(ClientError::Unreachable));
        assert_eq!(r.code, EXIT_OK);
        assert!(r.out.starts_with("tomi "));
    }

    #[test]
    fn a_usage_error_exits_with_2_and_sends_nothing() {
        let r = go(&["send"], b"", Err(ClientError::Unreachable));
        assert_eq!(r.code, EXIT_USAGE);
        assert!(r.requests.is_empty());
    }

    #[test]
    fn a_text_from_stdin_loses_its_final_line_ending_only() {
        let r = go(&["send", "-"], b"hello\r\nworld\r\n", Ok(sent(0, false)));
        assert_eq!(r.code, EXIT_OK, "{}", r.err);
        assert_eq!(r.requests[0].text.as_deref(), Some("hello\r\nworld"));
        assert!(!r.requests[0].secret);
    }

    #[test]
    fn a_secret_text_is_flagged_and_inline_text_warns_about_the_history() {
        let r = go(&["send", "--secret", "-t", "p4ss"], b"", Ok(sent(0, true)));
        assert_eq!(r.code, EXIT_OK);
        assert!(r.requests[0].secret);
        assert!(r.err.contains("shell history"));
        assert!(r.out.contains("(hidden)"));
        // The standard input does not warn.
        let r = go(&["send", "-s", "-"], b"p4ss", Ok(sent(0, true)));
        assert!(r.err.is_empty());
    }

    #[test]
    fn a_title_goes_with_the_text_of_the_standard_input() {
        let r = go(
            &["send", "--secret", "--title", "MCP", "-"],
            b"p4ss\n",
            Ok(sent(0, true)),
        );
        assert_eq!(r.code, EXIT_OK, "{}", r.err);
        assert_eq!(r.requests[0].title.as_deref(), Some("MCP"));
        assert_eq!(r.requests[0].text.as_deref(), Some("p4ss"));
        assert_eq!(r.requests[0].v, 2);
        assert!(r.err.is_empty() && !r.out.contains("MCP"));
    }

    #[test]
    fn a_bad_title_is_refused_before_asking_the_app() {
        let long = "t".repeat(301);
        for bad in ["", " ", "a\nb", long.as_str()] {
            let r = go(
                &["send", "--title", bad, "-t", "x"],
                b"",
                Err(ClientError::Unreachable),
            );
            assert_eq!(r.code, EXIT_FAILED);
            assert!(
                r.requests.is_empty() && r.err.contains("title"),
                "{}",
                r.err
            );
        }
    }

    #[test]
    fn files_are_sent_as_absolute_paths() {
        let f = temp_file("a.txt");
        let r = go(&["send", f.to_str().unwrap()], b"", Ok(sent(1, false)));
        assert_eq!(r.code, EXIT_OK, "{}", r.err);
        let sent_path = &r.requests[0].files[0];
        assert!(std::path::Path::new(sent_path).is_absolute());
        assert!(r.out.contains("1 file."), "{}", r.out);
    }

    #[test]
    fn a_missing_file_or_a_folder_is_refused_before_asking_the_app() {
        let f = temp_file("b.txt");
        let dir = f.parent().unwrap().to_str().unwrap().to_string();
        for bad in ["definitely-not-here.bin".to_string(), dir] {
            let r = go(&["send", &bad], b"", Err(ClientError::Unreachable));
            assert_eq!(r.code, EXIT_FAILED);
            assert!(r.requests.is_empty(), "{bad}");
        }
    }

    #[test]
    fn a_stdin_text_over_the_limit_or_not_utf8_is_refused() {
        let big = vec![b'a'; MAX_TEXT_BYTES + 1];
        let r = go(&["send", "-"], &big, Err(ClientError::Unreachable));
        assert_eq!(r.code, EXIT_FAILED);
        assert!(r.requests.is_empty() && r.err.contains("too large"));
        let r = go(
            &["send", "-"],
            &[0xff, 0xfe, 0x00],
            Err(ClientError::Unreachable),
        );
        assert_eq!(r.code, EXIT_FAILED);
        assert!(r.err.contains("UTF-8"));
        // An empty standard input is nothing to send.
        let r = go(&["send", "-"], b"", Err(ClientError::Unreachable));
        assert_eq!(r.code, EXIT_FAILED);
        assert!(r.requests.is_empty());
    }

    #[test]
    fn an_unreachable_app_says_where_to_turn_the_command_line_on() {
        let r = go(&["send", "-t", "x"], b"", Err(ClientError::Unreachable));
        assert_eq!(r.code, EXIT_FAILED);
        assert!(r.err.contains("Command line"), "{}", r.err);
    }

    #[test]
    fn the_apps_refusal_is_shown_without_inventing_anything() {
        let refusal =
            Response::failure(ErrorInfo::new(ErrorCode::NotPaired, "No space on this PC."));
        let r = go(&["send", "-t", "x"], b"", Ok(refusal));
        assert_eq!(r.code, EXIT_FAILED);
        assert!(r.err.contains("No space on this PC."));
    }

    #[test]
    fn status_reports_and_fails_when_it_cannot_send() {
        let ready = |can_send| {
            Ok(Response::status(StatusInfo {
                app_version: "0.1.0".into(),
                paired: true,
                can_send,
            }))
        };
        let r = go(&["status"], b"", ready(true));
        assert_eq!(r.code, EXIT_OK);
        assert!(r.out.contains("Ready to send: yes"));
        let r = go(&["status"], b"", ready(false));
        assert_eq!(r.code, EXIT_FAILED);
        assert!(r.out.contains("Ready to send: no"));
    }
}
