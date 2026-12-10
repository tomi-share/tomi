//! The manifest of an offer: the files and the message the sender sealed inside the payload
//! (`spec/contacts-v1.md` §6.6).
//!
//! The manifest is written by the **sender** and read by a recipient that has no reason to trust it:
//! [`read_manifest`] is an **allowlist** reader. It reads `files[{blob_id, name, size, key,
//! nonce_prefix}]`, the optional `keep_secs`, and the optional message: `title`,
//! `text{body, format}` and `url` ([`OfferMessage`]). Nothing else. Every other field, at any
//! depth, is ignored and never copied anywhere (`mime`, `thumbnail`, `html`, `source_device`,
//! `audience`, `expires_at`, `read_policy`, ...), whatever its value. The one field
//! that is looked at without being read as data is `secret`: it must be absent, `null` or `false`,
//! any other value refuses the whole offer ([`ContactError::OfferSecretRefused`]).
//!
//! A repeated object key at any depth rejects the offer, so that two readers cannot disagree on
//! which value wins (the same walk as an item payload, `format-v1.md` §5.4).

use std::collections::BTreeSet;
use std::fmt;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde_json::Value;
use zeroize::Zeroizing;

use crate::crypto::{format_uuid, parse_uuid, KEY_LEN, NONCE_PREFIX_LEN};
use crate::error::{ContactError, CoreError, Result};
use crate::item::reject_duplicate_keys;
use crate::stream::FinalizedAttachment;

use super::names::{is_hidden_in_link, sanitize_text, sanitize_title};
use super::{MAX_OFFER_BYTES, MAX_OFFER_FILES, MAX_OFFER_FILE_BYTES};

/// Largest `keep_secs` a manifest may suggest: 30 days (§6.6).
pub const KEEP_SECS_MAX: u64 = 2_592_000;
/// Longest file name of a manifest, in UTF-8 bytes (§6.1).
pub const MANIFEST_NAME_MAX_BYTES: usize = 255;
/// Longest title of an offer, in UTF-8 bytes (§6.6).
pub const MESSAGE_TITLE_MAX_BYTES: usize = 512;
/// Longest text of an offer, in UTF-8 bytes (§6.6). The whole manifest must still fit its
/// 12 288 padded bytes: a sender that cannot fit refuses (`offer_too_large`).
pub const MESSAGE_TEXT_MAX_BYTES: usize = 10_240;
/// Longest link of an offer, in UTF-8 bytes (§6.6).
pub const MESSAGE_URL_MAX_BYTES: usize = 2_048;

/// The message an offer may carry with its files, or alone (§6.6): what an item of the person's
/// own feed calls its title, its text and its link. No HTML: a text is plain or Markdown.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct OfferMessage {
    /// 1 to 512 bytes.
    pub title: Option<String>,
    /// 1 to 10 240 bytes.
    pub text: Option<String>,
    /// The text is Markdown (`format: "markdown"`); otherwise plain.
    pub markdown: bool,
    /// An `http` or `https` link, 1 to 2 048 bytes.
    pub url: Option<String>,
}

impl OfferMessage {
    /// No title, no text, no link.
    pub fn is_empty(&self) -> bool {
        self.title.is_none() && self.text.is_none() && self.url.is_none()
    }
}

// Never prints the message (content, `AGENTS.md` golden rule 3).
impl fmt::Debug for OfferMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OfferMessage")
            .field("has_title", &self.title.is_some())
            .field("has_text", &self.text.is_some())
            .field("markdown", &self.markdown)
            .field("has_url", &self.url.is_some())
            .finish()
    }
}

/// Whether `url` is a link a message may carry: `http://` or `https://` (any case), with
/// something after it, no white space, no control character and nothing that hides or reorders
/// text ([`is_hidden_in_link`]).
pub fn is_message_url(url: &str) -> bool {
    let b = url.as_bytes();
    let scheme = |s: &str| b.len() > s.len() && b[..s.len()].eq_ignore_ascii_case(s.as_bytes());
    if !(scheme("https://") || scheme("http://")) {
        return false;
    }
    !url.chars()
        .any(|c| c.is_whitespace() || c.is_control() || is_hidden_in_link(c))
}

/// Checks a message against the limits of §6.6 (the reader's and the sender's rules).
fn message_ok(m: &OfferMessage) -> bool {
    m.title
        .as_ref()
        .is_none_or(|t| !t.is_empty() && t.len() <= MESSAGE_TITLE_MAX_BYTES)
        && m.text
            .as_ref()
            .is_none_or(|t| !t.is_empty() && t.len() <= MESSAGE_TEXT_MAX_BYTES)
        && m.url
            .as_ref()
            .is_none_or(|u| u.len() <= MESSAGE_URL_MAX_BYTES && is_message_url(u))
}

/// One file of an offer, as the manifest describes it.
#[derive(Clone)]
pub struct ManifestFile {
    /// Identifier of the encrypted blob at the relay.
    pub blob_id: [u8; 16],
    /// The name the **sender** gave. It is shown only after `sanitize_name`.
    pub name: String,
    /// Plaintext size in bytes.
    pub size: u64,
    /// `FK`, the STREAM key of the blob.
    pub key: Zeroizing<[u8; KEY_LEN]>,
    /// The STREAM nonce prefix of the blob.
    pub nonce_prefix: [u8; NONCE_PREFIX_LEN],
}

// Never prints a name or a key (names are content, `AGENTS.md` golden rule 3).
impl fmt::Debug for ManifestFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ManifestFile")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl ManifestFile {
    /// The manifest entry of a file the sender has just encrypted with an offer chunk encryptor
    /// ([`offer_chunk_encryptor`](super::offer_chunk_encryptor)).
    pub fn from_finalized(
        blob_id: [u8; 16],
        name: impl Into<String>,
        finalized: &FinalizedAttachment,
    ) -> Result<Self> {
        let key = crate::crypto::to_array::<KEY_LEN>(&finalized.file_key, "file key")?;
        let nonce_prefix =
            crate::crypto::to_array::<NONCE_PREFIX_LEN>(&finalized.nonce_prefix, "nonce prefix")?;
        Ok(Self {
            blob_id,
            name: name.into(),
            size: finalized.size,
            key: Zeroizing::new(key),
            nonce_prefix,
        })
    }
}

/// What a recipient reads from a manifest.
#[derive(Debug, Clone)]
pub struct Manifest {
    /// 0 to 32 files, in the order of the signed blob list. None only with a message.
    pub files: Vec<ManifestFile>,
    /// The title, text and link, if any.
    pub message: OfferMessage,
    /// The sender's **suggestion** to keep the files, in seconds (1 to 30 days). Never applied
    /// without the recipient's choice (§7.5).
    pub keep_secs: Option<u64>,
}

fn malformed() -> CoreError {
    CoreError::Contact(ContactError::OfferMalformed)
}

/// Canonical base64 (`format-v1.md` §5.4.3) of exactly `N` bytes.
fn b64_canonical<const N: usize>(v: &Value) -> Option<[u8; N]> {
    let text = v.as_str()?;
    // The decoded bytes may be a file key: wiped when dropped.
    let bytes = Zeroizing::new(B64.decode(text).ok()?);
    if B64.encode(&bytes) != text {
        return None;
    }
    <[u8; N]>::try_from(bytes.as_slice()).ok()
}

/// Reads a manifest through the allowlist (§6.6).
///
/// Errors: [`ContactError::OfferSecretRefused`] if `secret` is anything but absent, `null` or
/// `false` (checked on the root object, once it is known to be one); [`ContactError::OfferMalformed`]
/// for everything else (not UTF-8 or not JSON, repeated key, not one root object, no or too many
/// files, a bad id, name, size, key, nonce prefix or `keep_secs`, a repeated blob id, a file or an
/// offer above the limits, a title, text or link of the wrong type or above its limit, a link that is
/// not `http` or `https`, no file and no message).
pub fn read_manifest(text: &[u8]) -> Result<Manifest> {
    let text = std::str::from_utf8(text).map_err(|_| malformed())?;
    reject_duplicate_keys(text.as_bytes()).map_err(|_| malformed())?;
    let root: Value = serde_json::from_str(text).map_err(|_| malformed())?;
    let root = root.as_object().ok_or_else(malformed)?;
    match root.get("secret") {
        None | Some(Value::Null) | Some(Value::Bool(false)) => {}
        Some(_) => return Err(CoreError::Contact(ContactError::OfferSecretRefused)),
    }
    let files = root
        .get("files")
        .and_then(Value::as_array)
        .ok_or_else(malformed)?;
    if files.len() > MAX_OFFER_FILES {
        return Err(malformed());
    }
    let message = read_message(root)?;
    // A message that sanitising emptied does not make an offer either.
    if files.is_empty() && message.is_empty() {
        return Err(malformed());
    }
    let mut out = Vec::with_capacity(files.len());
    let mut total = 0u64;
    let mut seen = BTreeSet::new();
    for entry in files {
        let o = entry.as_object().ok_or_else(malformed)?;
        let id_text = o
            .get("blob_id")
            .and_then(Value::as_str)
            .ok_or_else(malformed)?;
        let blob_id = parse_uuid(id_text, "blob_id").map_err(|_| malformed())?;
        if !seen.insert(blob_id) {
            return Err(malformed());
        }
        let name = o
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(malformed)?;
        if name.is_empty() || name.len() > MANIFEST_NAME_MAX_BYTES {
            return Err(malformed());
        }
        let size = o
            .get("size")
            .and_then(Value::as_u64)
            .ok_or_else(malformed)?;
        if size > MAX_OFFER_FILE_BYTES {
            return Err(malformed());
        }
        total += size;
        let key = o
            .get("key")
            .and_then(b64_canonical::<KEY_LEN>)
            .ok_or_else(malformed)?;
        let nonce_prefix = o
            .get("nonce_prefix")
            .and_then(b64_canonical::<NONCE_PREFIX_LEN>)
            .ok_or_else(malformed)?;
        out.push(ManifestFile {
            blob_id,
            name: name.to_owned(),
            size,
            key: Zeroizing::new(key),
            nonce_prefix,
        });
    }
    if total > MAX_OFFER_BYTES {
        return Err(malformed());
    }
    let keep_secs = match root.get("keep_secs") {
        None | Some(Value::Null) => None,
        Some(k) => match k.as_u64() {
            Some(n) if (1..=KEEP_SECS_MAX).contains(&n) => Some(n),
            _ => return Err(malformed()),
        },
    };
    Ok(Manifest {
        files: out,
        message,
        keep_secs,
    })
}

/// The optional `title`, `text{body, format}` and `url` of a manifest. `null` is absent; an
/// unknown `format` is plain (a text is never read as anything richer than it says).
fn read_message(root: &serde_json::Map<String, Value>) -> Result<OfferMessage> {
    // Only the `message` object: `title`, `text` or `url` at the root are ignored like any
    // other field the manifest does not define.
    let root = match root.get("message") {
        None | Some(Value::Null) => return Ok(OfferMessage::default()),
        Some(Value::Object(o)) => o,
        Some(_) => return Err(malformed()),
    };
    let string = |key: &str| -> Result<Option<String>> {
        match root.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(malformed()),
        }
    };
    let (text, markdown) = match root.get("text") {
        None | Some(Value::Null) => (None, false),
        Some(Value::Object(o)) => {
            let body = o
                .get("body")
                .and_then(Value::as_str)
                .ok_or_else(malformed)?;
            let markdown = match o.get("format") {
                None | Some(Value::Null) => false,
                Some(Value::String(f)) => f == "markdown",
                Some(_) => return Err(malformed()),
            };
            (Some(body.to_owned()), markdown)
        }
        Some(_) => return Err(malformed()),
    };
    let m = OfferMessage {
        title: string("title")?,
        text,
        markdown,
        url: string("url")?,
    };
    if !message_ok(&m) {
        return Err(malformed());
    }
    // What the sender wrote is shown before any consent and written into an item: the title and
    // the text are sanitised here, once, for both (`sanitize_title`, `sanitize_text`).
    Ok(OfferMessage {
        title: m.title.as_deref().and_then(sanitize_title),
        markdown: m.markdown,
        text: m.text.as_deref().and_then(sanitize_text),
        url: m.url,
    })
}

/// Checks what a sender is about to write against the same limits the reader enforces, so that an
/// offer this device builds is never refused by the reader of another.
pub(crate) fn check_manifest_input(
    files: &[ManifestFile],
    message: &OfferMessage,
    keep_secs: Option<u64>,
) -> Result<()> {
    if files.len() > MAX_OFFER_FILES {
        return Err(CoreError::input("an offer carries at most 32 files"));
    }
    if files.is_empty() && message.is_empty() {
        return Err(CoreError::input("an offer carries files or a message"));
    }
    if !message_ok(message) {
        return Err(CoreError::input(
            "message: a title of 1 to 512 bytes, a text of 1 to 10 240 bytes, an http(s) link",
        ));
    }
    let mut seen = BTreeSet::new();
    let mut total = 0u64;
    for f in files {
        if !seen.insert(f.blob_id) {
            return Err(CoreError::input("a blob id is listed twice"));
        }
        if f.name.is_empty() || f.name.len() > MANIFEST_NAME_MAX_BYTES {
            return Err(CoreError::input("file name: 1 to 255 bytes"));
        }
        if f.size > MAX_OFFER_FILE_BYTES {
            return Err(CoreError::input("file above 25 MiB"));
        }
        total += f.size;
    }
    if total > MAX_OFFER_BYTES {
        return Err(CoreError::input("offer above 100 MiB"));
    }
    if keep_secs.is_some_and(|k| !(1..=KEEP_SECS_MAX).contains(&k)) {
        return Err(CoreError::input("keep_secs: 1 to 2 592 000"));
    }
    Ok(())
}

/// The manifest text a sender signs and seals. Keys are written in alphabetical order, so the text
/// is the same on every platform (the vectors pin it); a message adds `text`, `title` and `url`
/// after `keep_secs`, only when present, so an offer of files alone is written as before.
/// The text holds the base64 file keys, so it is wiped when dropped.
pub(crate) fn write_manifest(
    files: &[ManifestFile],
    message: &OfferMessage,
    keep_secs: Option<u64>,
) -> Result<Zeroizing<String>> {
    let json = |s: &str| {
        serde_json::to_string(s).map_err(|_| CoreError::Internal {
            reason: "json serialization failed".into(),
        })
    };
    let mut out = Zeroizing::new(String::from("{\"files\":["));
    for (i, f) in files.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let name = serde_json::to_string(&f.name).map_err(|_| CoreError::Internal {
            reason: "json serialization failed".into(),
        })?;
        // The key goes straight into the buffer: no formatted temporary keeps a copy of it.
        let key = Zeroizing::new(B64.encode(*f.key));
        out.push_str(&format!(
            "{{\"blob_id\":\"{}\",\"key\":\"",
            format_uuid(&f.blob_id)
        ));
        out.push_str(&key);
        out.push_str(&format!(
            "\",\"name\":{},\"nonce_prefix\":\"{}\",\"size\":{}}}",
            name,
            B64.encode(f.nonce_prefix),
            f.size
        ));
    }
    out.push(']');
    if let Some(k) = keep_secs {
        out.push_str(&format!(",\"keep_secs\":{k}"));
    }
    // The message, only when there is one, under its own key: the root keys `title`, `text` and
    // `url` are hostile fields that a reader ignores (the frozen vectors say so).
    if !message.is_empty() {
        let mut parts: Vec<String> = Vec::new();
        if let Some(t) = &message.text {
            parts.push(format!(
                "\"text\":{{\"body\":{},\"format\":\"{}\"}}",
                json(t)?,
                if message.markdown {
                    "markdown"
                } else {
                    "plain"
                }
            ));
        }
        if let Some(t) = &message.title {
            parts.push(format!("\"title\":{}", json(t)?));
        }
        if let Some(u) = &message.url {
            parts.push(format!("\"url\":{}", json(u)?));
        }
        out.push_str(",\"message\":{");
        out.push_str(&parts.join(","));
        out.push('}');
    }
    out.push('}');
    Ok(out)
}

#[cfg(test)]
mod url_tests {
    use super::is_message_url;

    #[test]
    fn a_message_link_is_http_or_https_and_hides_nothing() {
        for ok in [
            "https://example.org",
            "HTTP://example.org/a?b=c#d",
            "http://é.fr",
            "https://fr.wikipedia.org/wiki/Éléphant",
        ] {
            assert!(is_message_url(ok), "{ok}");
        }
        for bad in [
            "https://",
            "http:/",
            "ftp://example.org",
            "javascript:alert(1)",
            "https://example.org/a b",
            "https://example.org/\u{202E}fdp.exe",
            "https://exa\u{200B}mple.org",
            "https://example.org/\u{2066}x",
            "https://example.org/\u{FEFF}",
            "https://example.org/\u{AD}x",
            "https://example.org/\u{7}",
        ] {
            assert!(!is_message_url(bad), "{bad:?}");
        }
    }
}
