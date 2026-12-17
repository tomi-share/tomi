//! The wire contract between the `tomi` command-line tool and the Tomi Windows app.
//!
//! One place for both sides, so that they cannot drift. The app listens on a named pipe only
//! while the person has turned the command line on in its settings (`docs/threat-model.md`); the
//! pipe is reserved to the current Windows user. A connection carries ONE request, a JSON object
//! on one line, and ONE response, a JSON object on one line, then it is closed.
//!
//! On Unix the same lines go over a socket only its user can open (`socket_path`). No app
//! listens on it yet.
//!
//! The channel is **write-only on purpose**: a program can ask the app to send an item, or ask its
//! state, and that is all. Nothing the space holds can be read back through it, and no response
//! carries any content.
//!
//! Compatibility: the protocol version changes only for a change the other side cannot ignore.
//! Unknown fields are ignored on both sides, and a response carries the newest version the app
//! speaks ([`PROTOCOL_VERSION`]). A request carries the OLDEST version that says all of it: an app
//! that would silently drop a part refuses the request instead. Version 2 is a send with a title.

use std::fmt;

use serde::{Deserialize, Serialize};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::{socket_path, SOCKET_MODE};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{current_user_sid, pipe_name};

/// The newest version of this contract. Requests of a newer one are refused.
pub const PROTOCOL_VERSION: u32 = 2;
/// The version of a request without a title, which an app of any version understands.
pub const BASE_VERSION: u32 = 1;
/// Longest title of an item, in characters (`draft::MAX_TITLE_CHARS` of the app).
pub const MAX_TITLE_CHARS: usize = 300;

/// Longest request or response line (without its newline). The text of an item is at most
/// [`MAX_TEXT_BYTES`] but JSON escaping may multiply it (a control character is six bytes).
pub const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
/// Largest text one item can carry: the payload budget of an item (`spec/format-v1.md` 5.3).
/// The app checks the exact payload again.
pub const MAX_TEXT_BYTES: usize = 1_048_576;
/// Most files in one item (`limits::MAX_FILES_PER_ITEM` of the app, the relay's `max_blobs_per_item`).
pub const MAX_FILES: usize = 32;
/// Longest file path accepted, in bytes (Windows extended-length paths stop at 32 767 characters).
pub const MAX_PATH_BYTES: usize = 32_768 * 3;

/// What a request asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Command {
    /// The state of the app: can it send now?
    Status,
    /// Send one item: a text, files, or both.
    Send,
}

/// One request line.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub v: u32,
    pub cmd: Command,
    /// A hidden ("masqué") item: its title, text and file names are part of the secret.
    #[serde(default)]
    pub secret: bool,
    /// The title of the item, hidden with it when it is hidden. Present only from version 2.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The text of the item. May be a secret value: kept in memory only, never logged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Absolute paths of the files to send. The app opens them itself: the tool sends no content.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

// The text may be a secret value and the title of a hidden item is part of it: never print them.
impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Request")
            .field("v", &self.v)
            .field("cmd", &self.cmd)
            .field("secret", &self.secret)
            .field("has_title", &self.title.is_some())
            .field("has_text", &self.text.is_some())
            .field("files", &self.files.len())
            .finish()
    }
}

impl Request {
    pub fn status() -> Self {
        Self {
            v: BASE_VERSION,
            cmd: Command::Status,
            secret: false,
            title: None,
            text: None,
            files: Vec::new(),
        }
    }

    pub fn send(secret: bool, text: Option<String>, files: Vec<String>) -> Self {
        Self {
            v: BASE_VERSION,
            cmd: Command::Send,
            secret,
            title: None,
            text,
            files,
        }
    }

    /// The same request with a title, which moves it to version 2; without one it is unchanged.
    pub fn with_title(mut self, title: Option<String>) -> Self {
        if title.is_some() {
            self.v = PROTOCOL_VERSION;
        }
        self.title = title;
        self
    }

    /// The request as one line (with its newline).
    pub fn to_line(&self) -> Vec<u8> {
        let mut line = serde_json::to_vec(self).unwrap_or_default();
        line.push(b'\n');
        line
    }

    /// Checks the shape of a `send`: counts and sizes, not the files themselves (the app does
    /// that against the disk). Both sides call it, so that the tool refuses early with the same
    /// words the app would use.
    pub fn check_shape(&self) -> Result<(), ErrorInfo> {
        if self.cmd != Command::Send {
            return Ok(());
        }
        if let Some(title) = &self.title {
            check_title(title)?;
        }
        let has_text = self.text.as_deref().is_some_and(|t| !t.trim().is_empty());
        if !has_text && self.files.is_empty() {
            return Err(ErrorInfo::new(
                ErrorCode::Empty,
                "There is nothing to send: give a text or at least one file.",
            ));
        }
        if self
            .text
            .as_deref()
            .is_some_and(|t| t.len() > MAX_TEXT_BYTES)
        {
            return Err(ErrorInfo::new(
                ErrorCode::TooLarge,
                "The text is too large for one item (1 MB at most). Send it as a file instead.",
            ));
        }
        if self.files.len() > MAX_FILES {
            return Err(ErrorInfo::new(
                ErrorCode::TooLarge,
                format!("An item holds {MAX_FILES} files at most."),
            ));
        }
        for path in &self.files {
            if path.is_empty() || path.len() > MAX_PATH_BYTES || path.contains('\0') {
                return Err(ErrorInfo::new(
                    ErrorCode::BadFile,
                    "A file path is empty, too long or invalid.",
                ));
            }
        }
        Ok(())
    }
}

/// A title is one line of at most [`MAX_TITLE_CHARS`] characters, and not empty. The messages
/// never repeat it.
fn check_title(title: &str) -> Result<(), ErrorInfo> {
    // Line and tab breaks are control characters, except the two Unicode separators.
    if title
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err(ErrorInfo::new(
            ErrorCode::Rejected,
            "The title must be a single line, without line breaks, tabs or control characters.",
        ));
    }
    let title = title.trim();
    if title.is_empty() {
        return Err(ErrorInfo::new(ErrorCode::Rejected, "The title is empty."));
    }
    if title.chars().count() > MAX_TITLE_CHARS {
        return Err(ErrorInfo::new(
            ErrorCode::TooLarge,
            format!("The title is too long ({MAX_TITLE_CHARS} characters at most)."),
        ));
    }
    Ok(())
}

/// Why a request was refused. A new app may add codes; an old tool shows them as `Unknown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    /// The command line is turned off in the app (it normally is not even listening then).
    Disabled,
    /// Not a request this app understands (not JSON, unknown command, line too long).
    BadRequest,
    /// The request speaks another protocol version.
    UnsupportedVersion,
    /// This PC does not belong to a space yet.
    NotPaired,
    /// The space cannot be used for now (this PC was removed from it, an update is required...).
    Blocked,
    /// The local store cannot be opened.
    StorageUnavailable,
    /// Nothing to send.
    Empty,
    /// The item is over a limit (size, number of files).
    TooLarge,
    /// A file is missing, is not a regular file, or is refused.
    BadFile,
    /// The app is handling other requests: try again.
    Busy,
    /// The item was refused for another reason (see the message).
    Rejected,
    /// The app failed. Nothing was sent.
    Internal,
    /// A code a newer app sends and this tool does not know.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorInfo {
    pub code: ErrorCode,
    /// One English sentence, never any content of the item.
    pub message: String,
}

impl ErrorInfo {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

/// The answer to `status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusInfo {
    pub app_version: String,
    /// This PC belongs to a space.
    pub paired: bool,
    /// An item can be sent now.
    pub can_send: bool,
}

/// The answer to an accepted `send`: the item is queued and leaves after the app's short
/// "Cancel" window (the same as an item composed in the app, which can cancel it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentInfo {
    /// The id of the queued item.
    pub id: String,
    pub secret: bool,
    pub has_text: bool,
    pub has_url: bool,
    pub files: usize,
    /// Seconds before the item leaves, during which the app can still cancel it.
    pub send_in_secs: u32,
}

/// One response line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    /// The protocol version of the app.
    pub v: u32,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<StatusInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<SentInfo>,
}

impl Response {
    pub fn failure(error: ErrorInfo) -> Self {
        Self {
            v: PROTOCOL_VERSION,
            ok: false,
            error: Some(error),
            status: None,
            sent: None,
        }
    }

    pub fn status(status: StatusInfo) -> Self {
        Self {
            v: PROTOCOL_VERSION,
            ok: true,
            error: None,
            status: Some(status),
            sent: None,
        }
    }

    pub fn sent(sent: SentInfo) -> Self {
        Self {
            v: PROTOCOL_VERSION,
            ok: true,
            error: None,
            status: None,
            sent: Some(sent),
        }
    }

    pub fn to_line(&self) -> Vec<u8> {
        let mut line = serde_json::to_vec(self).unwrap_or_default();
        line.push(b'\n');
        line
    }

    /// Reads a response line; `None` for anything that is not one (the tool then says the app
    /// answered something it does not understand).
    pub fn parse(line: &[u8]) -> Option<Self> {
        let line = trim_newline(line);
        if line.len() > MAX_LINE_BYTES {
            return None;
        }
        serde_json::from_slice(line).ok()
    }
}

fn trim_newline(mut line: &[u8]) -> &[u8] {
    while let [rest @ .., b'\n' | b'\r'] = line {
        line = rest;
    }
    line
}

/// Reads one request line: the size, the JSON, the version, the shape. Never panics, whatever
/// the bytes. The error never repeats anything of the input.
pub fn parse_request(line: &[u8]) -> Result<Request, ErrorInfo> {
    let line = trim_newline(line);
    if line.len() > MAX_LINE_BYTES {
        return Err(ErrorInfo::new(
            ErrorCode::BadRequest,
            "The request is too long.",
        ));
    }
    // The version first, from a request this app may not otherwise understand.
    #[derive(Deserialize)]
    struct VersionOnly {
        v: u32,
    }
    let v = serde_json::from_slice::<VersionOnly>(line)
        .map_err(|_| ErrorInfo::new(ErrorCode::BadRequest, "The request is not understood."))?
        .v;
    if !(BASE_VERSION..=PROTOCOL_VERSION).contains(&v) {
        return Err(ErrorInfo::new(
            ErrorCode::UnsupportedVersion,
            format!(
                "This tool speaks protocol {v}, the app speaks protocol {PROTOCOL_VERSION}. Update Tomi and the tomi tool to the same version."
            ),
        ));
    }
    let request: Request = serde_json::from_slice(line)
        .map_err(|_| ErrorInfo::new(ErrorCode::BadRequest, "The request is not understood."))?;
    request.check_shape()?;
    Ok(request)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_survives_its_line() {
        let r = Request::send(
            true,
            Some("hunter2\nline".into()),
            vec![r"C:\a b\c.txt".into()],
        );
        let line = r.to_line();
        assert!(line.ends_with(b"\n"));
        assert_eq!(line.iter().filter(|b| **b == b'\n').count(), 1);
        assert_eq!(parse_request(&line).unwrap(), r);
    }

    #[test]
    fn status_has_no_payload() {
        let r = parse_request(&Request::status().to_line()).unwrap();
        assert_eq!(r.cmd, Command::Status);
        assert!(!r.secret && r.text.is_none() && r.files.is_empty());
    }

    #[test]
    fn the_secret_text_never_shows_in_debug() {
        let r = Request::send(true, Some("correct horse battery".into()), vec![]);
        assert!(!format!("{r:?}").contains("horse"));
    }

    #[test]
    fn garbage_is_refused_without_panicking_and_without_echo() {
        for bad in [
            &b""[..],
            b"\n",
            b"not json",
            b"{",
            b"[]",
            b"null",
            b"{\"v\":1}",
            b"{\"v\":\"1\",\"cmd\":\"send\"}",
            b"{\"v\":1,\"cmd\":\"launch\"}",
            b"\xff\xfe\x00",
            b"{\"v\":1,\"cmd\":\"send\",\"files\":[1]}",
        ] {
            let e = parse_request(bad).unwrap_err();
            assert_eq!(e.code, ErrorCode::BadRequest, "{bad:?}");
        }
        let e = parse_request(b"{\"v\":1,\"cmd\":\"send\",\"text\":\"SECRETVALUE\",\"files\":[7]}")
            .unwrap_err();
        assert!(!e.message.contains("SECRETVALUE"));
    }

    #[test]
    fn another_version_is_refused_with_its_own_code() {
        let e = parse_request(b"{\"v\":3,\"cmd\":\"status\"}").unwrap_err();
        assert_eq!(e.code, ErrorCode::UnsupportedVersion);
        // Even a request of a future shape: only the version is read first.
        let e = parse_request(b"{\"v\":9,\"cmd\":\"teleport\",\"x\":[1,2]}").unwrap_err();
        assert_eq!(e.code, ErrorCode::UnsupportedVersion);
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let r = parse_request(b"{\"v\":1,\"cmd\":\"status\",\"future\":{\"a\":1}}").unwrap();
        assert_eq!(r.cmd, Command::Status);
    }

    #[test]
    fn a_line_over_the_limit_is_refused() {
        let mut line = vec![b' '; MAX_LINE_BYTES + 1];
        line.extend_from_slice(b"{\"v\":1,\"cmd\":\"status\"}");
        assert_eq!(
            parse_request(&line).unwrap_err().code,
            ErrorCode::BadRequest
        );
    }

    #[test]
    fn the_shape_of_a_send_is_checked() {
        let code = |r: Request| r.check_shape().unwrap_err().code;
        assert_eq!(code(Request::send(false, None, vec![])), ErrorCode::Empty);
        assert_eq!(
            code(Request::send(false, Some("  \n".into()), vec![])),
            ErrorCode::Empty
        );
        assert_eq!(
            code(Request::send(
                false,
                Some("x".repeat(MAX_TEXT_BYTES + 1)),
                vec![]
            )),
            ErrorCode::TooLarge
        );
        assert_eq!(
            code(Request::send(
                false,
                None,
                vec!["C:\\f".into(); MAX_FILES + 1]
            )),
            ErrorCode::TooLarge
        );
        for bad in ["", "a\0b"] {
            assert_eq!(
                code(Request::send(false, None, vec![bad.into()])),
                ErrorCode::BadFile
            );
        }
        assert!(
            Request::send(false, Some("x".repeat(MAX_TEXT_BYTES)), vec![])
                .check_shape()
                .is_ok()
        );
        assert!(Request::send(true, None, vec!["C:\\f".into(); MAX_FILES])
            .check_shape()
            .is_ok());
    }

    #[test]
    fn only_a_request_with_a_title_takes_version_2() {
        let plain = Request::send(true, Some("x".into()), vec![]);
        assert_eq!(plain.v, 1);
        assert_eq!(plain.clone().with_title(None), plain);
        assert_eq!(Request::status().v, 1);
        // An app of version 1 reads only the version first, so it refuses this one.
        assert!(!String::from_utf8(plain.to_line())
            .unwrap()
            .contains("title"));
        let titled = plain.with_title(Some("Site MCP".into()));
        assert_eq!(titled.v, 2);
        assert_eq!(parse_request(&titled.to_line()).unwrap(), titled);
        assert!(!format!("{titled:?}").contains("MCP"));
    }

    #[test]
    fn a_title_is_one_short_line() {
        let check = |title: &str| {
            Request::send(false, Some("x".into()), vec![])
                .with_title(Some(title.into()))
                .check_shape()
        };
        // Characters, not bytes.
        assert!(check(&"é".repeat(MAX_TITLE_CHARS)).is_ok());
        assert_eq!(
            check(&"é".repeat(MAX_TITLE_CHARS + 1)).unwrap_err().code,
            ErrorCode::TooLarge
        );
        for bad in ["", "   ", "a\nb", "a\r", "a\tb", "a\0", "a\u{2028}b"] {
            let e = check(bad).unwrap_err();
            assert_eq!(e.code, ErrorCode::Rejected, "{bad:?}");
        }
        // A title alone is not content.
        let alone = Request::send(false, None, vec![]).with_title(Some("t".into()));
        assert_eq!(alone.check_shape().unwrap_err().code, ErrorCode::Empty);
    }

    #[test]
    fn a_response_survives_its_line_and_an_unknown_code_is_tolerated() {
        let r = Response::failure(ErrorInfo::new(ErrorCode::NotPaired, "no space"));
        assert_eq!(Response::parse(&r.to_line()).unwrap(), r);
        let sent = Response::sent(SentInfo {
            id: "i".into(),
            secret: true,
            has_text: true,
            has_url: false,
            files: 2,
            send_in_secs: 3,
        });
        assert_eq!(Response::parse(&sent.to_line()).unwrap(), sent);
        let future = Response::parse(
            b"{\"v\":3,\"ok\":false,\"error\":{\"code\":\"something_new\",\"message\":\"m\"}}\n",
        )
        .unwrap();
        assert_eq!(future.error.unwrap().code, ErrorCode::Unknown);
        assert!(Response::parse(b"nope").is_none());
    }
}
