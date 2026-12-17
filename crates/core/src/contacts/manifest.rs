//! The manifest of an offer and its message (`spec/contacts-v1.md` §6.6).
//!
//! The manifest is written by the **sender** and read by a recipient that has no reason to trust it:
//! [`read_manifest`] is an **allowlist** reader. It reads `files[{blob_id, name, size, key,
//! nonce_prefix}]`, the optional `keep_secs`, and the optional `message{blob_id, key, nonce_prefix,
//! size}`: the blob that carries the message ([`MessageBlob`]). A **hidden offer** (§7.6) names the same
//! things `hidden_files` and `hidden_message`, with an empty `files` and no `message`: a reader that does
//! not know these names finds nothing to show and refuses the offer. Nothing else. Every other field, at
//! any depth, is ignored and never copied anywhere (`mime`, `thumbnail`, `html`, `source_device`,
//! `audience`, `expires_at`, `read_policy`, a `title`, `text` or `url` at the root...), whatever
//! its value. The one field that is looked at without being read as data is `secret`: it must be
//! absent, `null` or `false`, any other value refuses the whole offer
//! ([`ContactError::OfferSecretRefused`]).
//!
//! The message itself travels in its own blob, like a file, so that it has the room of an item:
//! the padded JSON `{text{plain, markdown, source_format}, title, url}` of an item without its HTML,
//! at most 1 MiB ([`encode_message`], [`decode_message`]).
//!
//! A repeated object key at any depth rejects the offer (or the message), so that two readers cannot
//! disagree on which value wins (the same walk as an item payload, `format-v1.md` §5.4).

use std::collections::BTreeSet;
use std::fmt;

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine as _;
use serde_json::Value;
use zeroize::Zeroizing;

use crate::crypto::{format_uuid, parse_uuid, KEY_LEN, NONCE_PREFIX_LEN};
use crate::envelope::{pad_payload, unpad_payload};
use crate::error::{ContactError, CoreError, Result};
use crate::format::{MAX_PAYLOAD_LEN, PAYLOAD_PAD_BLOCK};
use crate::item::reject_duplicate_keys;
use crate::stream::FinalizedAttachment;

use super::names::{is_hidden_in_link, sanitize_text, sanitize_title};
use super::{MAX_OFFER_BYTES, MAX_OFFER_FILES, MAX_OFFER_FILE_BYTES};

/// Largest `keep_secs` a manifest may suggest: 30 days (§6.6).
pub const KEEP_SECS_MAX: u64 = 2_592_000;
/// Longest file name of a manifest, in UTF-8 bytes (§6.1).
pub const MANIFEST_NAME_MAX_BYTES: usize = 255;
/// The message an offer may carry with its files, or alone (§6.6): the title, the text and the link
/// of an item, written as an item writes them (`format-v1.md` §5.4), without HTML. It travels in its
/// own blob ([`encode_message`]): like an item, the only bound is 1 MiB for the whole of it, padded.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct OfferMessage {
    /// Not empty.
    pub title: Option<String>,
    /// The text, as the `text` object of an item without `html`.
    pub text: Option<OfferText>,
    /// An `http` or `https` link ([`is_message_url`]).
    pub url: Option<String>,
}

impl OfferMessage {
    /// No title, no text, no link.
    pub fn is_empty(&self) -> bool {
        self.title.is_none() && self.text.is_none() && self.url.is_none()
    }

    /// The text a screen shows by default, and whether it is Markdown ([`OfferText::shown`]).
    pub fn shown_text(&self) -> (Option<String>, bool) {
        match &self.text {
            Some(t) => {
                let (text, markdown) = t.shown();
                (Some(text.to_owned()), markdown)
            }
            None => (None, false),
        }
    }

    /// A message from a screen: a text that is Markdown or plain ([`OfferText::markdown`]).
    pub fn from_shown(
        title: Option<String>,
        text: Option<String>,
        markdown: bool,
        url: Option<String>,
    ) -> Self {
        OfferMessage {
            title,
            text: text.map(|t| {
                if markdown {
                    OfferText::markdown(t)
                } else {
                    OfferText::plain(t)
                }
            }),
            url,
        }
    }
}

// Never prints the message (content, `AGENTS.md` golden rule 3).
impl fmt::Debug for OfferMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OfferMessage")
            .field("has_title", &self.title.is_some())
            .field("text", &self.text)
            .field("has_url", &self.url.is_some())
            .finish()
    }
}

/// The text of an offer: the `text` object of an item (`format-v1.md` §5.4.1) without `html`.
#[derive(Clone, PartialEq, Eq)]
pub struct OfferText {
    /// Always there (the display fallback), not empty.
    pub plain: String,
    /// The Markdown representation, if any, not empty.
    pub markdown: Option<String>,
    /// `source_format: "markdown"`: shown as Markdown by default. Never without `markdown`.
    pub markdown_by_default: bool,
}

impl OfferText {
    /// A plain text.
    pub fn plain(text: impl Into<String>) -> Self {
        OfferText {
            plain: text.into(),
            markdown: None,
            markdown_by_default: false,
        }
    }

    /// A Markdown text, written as the composer writes an item: the source is also its plain text.
    pub fn markdown(text: impl Into<String>) -> Self {
        let text = text.into();
        OfferText {
            plain: text.clone(),
            markdown: Some(text),
            markdown_by_default: true,
        }
    }

    /// What a screen shows by default, and whether it is Markdown.
    pub fn shown(&self) -> (&str, bool) {
        match (&self.markdown, self.markdown_by_default) {
            (Some(m), true) => (m, true),
            _ => (&self.plain, false),
        }
    }
}

// Never prints the text (content, `AGENTS.md` golden rule 3).
impl fmt::Debug for OfferText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OfferText")
            .field("plain_len", &self.plain.len())
            .field("has_markdown", &self.markdown.is_some())
            .field("markdown_by_default", &self.markdown_by_default)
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

/// Checks the parts of a message against the rules of §6.6 (the reader's and the sender's): no empty
/// part, Markdown by default only with Markdown, an http(s) link that hides nothing. There is no limit
/// per part: the whole message is bounded by its padded size, like an item.
fn message_ok(m: &OfferMessage) -> bool {
    m.title.as_ref().is_none_or(|t| !t.is_empty())
        && m.text.as_ref().is_none_or(|t| {
            !t.plain.is_empty()
                && t.markdown.as_deref().is_none_or(|m| !m.is_empty())
                && (t.markdown.is_some() || !t.markdown_by_default)
        })
        && m.url.as_deref().is_none_or(is_message_url)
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

/// The blob that carries the message of an offer, as the manifest names it (§6.6): the last blob of
/// the signed list, encrypted like a file under its own key, with the chunk AAD of index
/// `files.len()`. Its plaintext is the padded message ([`encode_message`]).
#[derive(Clone)]
pub struct MessageBlob {
    /// Identifier of the encrypted blob at the relay.
    pub blob_id: [u8; 16],
    /// Plaintext size in bytes: the padded message, a multiple of 256 from 256 to 1 MiB.
    pub size: u64,
    /// The STREAM key of the blob.
    pub key: Zeroizing<[u8; KEY_LEN]>,
    /// The STREAM nonce prefix of the blob.
    pub nonce_prefix: [u8; NONCE_PREFIX_LEN],
}

// Never prints a key.
impl fmt::Debug for MessageBlob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MessageBlob")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl MessageBlob {
    /// The manifest entry of a message the sender has just encrypted with an offer chunk encryptor.
    pub fn from_finalized(blob_id: [u8; 16], finalized: &FinalizedAttachment) -> Result<Self> {
        let key = crate::crypto::to_array::<KEY_LEN>(&finalized.file_key, "message key")?;
        let nonce_prefix =
            crate::crypto::to_array::<NONCE_PREFIX_LEN>(&finalized.nonce_prefix, "nonce prefix")?;
        Ok(Self {
            blob_id,
            size: finalized.size,
            key: Zeroizing::new(key),
            nonce_prefix,
        })
    }
}

/// Whether `size` is the plaintext size of a message blob: a padded message, 256 to 1 MiB.
fn message_size_ok(size: u64) -> bool {
    (PAYLOAD_PAD_BLOCK as u64..=MAX_PAYLOAD_LEN as u64).contains(&size)
        && size.is_multiple_of(PAYLOAD_PAD_BLOCK as u64)
}

/// What a recipient reads from a manifest.
#[derive(Debug, Clone)]
pub struct Manifest {
    /// A hidden offer (§7.6): `files` and `message` came from `hidden_files` and `hidden_message`. The
    /// item it becomes is hidden, and nothing of it is shown before it is accepted.
    pub hidden: bool,
    /// 0 to 32 files, in the order of the signed blob list. None only with a message.
    pub files: Vec<ManifestFile>,
    /// The blob of the message, if there is one: the last of the signed list.
    pub message: Option<MessageBlob>,
    /// The sender's **suggestion** to keep the files, in seconds (1 to 30 days). Never applied
    /// without the recipient's choice (§7.5).
    pub keep_secs: Option<u64>,
}

impl Manifest {
    /// The blobs of the offer in the order of the signed list, with their plaintext sizes: the
    /// files, then the message.
    pub fn blobs(&self) -> Vec<([u8; 16], u64)> {
        blob_list(&self.files, self.message.as_ref())
    }
}

/// The signed blob list of an offer (§6.5): the files in order, then the message.
pub(crate) fn blob_list(
    files: &[ManifestFile],
    message: Option<&MessageBlob>,
) -> Vec<([u8; 16], u64)> {
    files
        .iter()
        .map(|f| (f.blob_id, f.size))
        .chain(message.map(|m| (m.blob_id, m.size)))
        .collect()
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
/// offer above the limits, a message reference that is not an object or whose size is not that of a
/// padded message, no file and no message, a hidden offer that also has a `files` entry or a `message`).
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
    let message = read_message_ref(root, "message")?;
    // `null` and an empty list are absent.
    let hidden_files = match root.get("hidden_files") {
        None | Some(Value::Null) => None,
        Some(Value::Array(f)) => Some(f).filter(|f| !f.is_empty()),
        Some(_) => return Err(malformed()),
    };
    let hidden_message = read_message_ref(root, "hidden_message")?;
    // Hidden as a whole or not at all (§6.6).
    let hidden = hidden_files.is_some() || hidden_message.is_some();
    if hidden && (!files.is_empty() || message.is_some()) {
        return Err(malformed());
    }
    let files = hidden_files.unwrap_or(files);
    let message = hidden_message.or(message);
    if files.len() > MAX_OFFER_FILES {
        return Err(malformed());
    }
    if files.is_empty() && message.is_none() {
        return Err(malformed());
    }
    let mut out = Vec::with_capacity(files.len());
    let mut total = 0u64;
    let mut seen: BTreeSet<[u8; 16]> = message.iter().map(|m| m.blob_id).collect();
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
        hidden,
        files: out,
        message,
        keep_secs,
    })
}

/// The optional reference to the blob of the message (§6.6), under `name` (`message`, or
/// `hidden_message`): `null` is absent. Only that object: a `title`, `text` or `url` at the root is
/// ignored like any other field the manifest does not define.
fn read_message_ref(
    root: &serde_json::Map<String, Value>,
    name: &str,
) -> Result<Option<MessageBlob>> {
    let o = match root.get(name) {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Object(o)) => o,
        Some(_) => return Err(malformed()),
    };
    let blob_id = o
        .get("blob_id")
        .and_then(Value::as_str)
        .and_then(|t| parse_uuid(t, "blob_id").ok())
        .ok_or_else(malformed)?;
    let size = o
        .get("size")
        .and_then(Value::as_u64)
        .filter(|s| message_size_ok(*s))
        .ok_or_else(malformed)?;
    let key = o
        .get("key")
        .and_then(b64_canonical::<KEY_LEN>)
        .ok_or_else(malformed)?;
    let nonce_prefix = o
        .get("nonce_prefix")
        .and_then(b64_canonical::<NONCE_PREFIX_LEN>)
        .ok_or_else(malformed)?;
    Ok(Some(MessageBlob {
        blob_id,
        size,
        key: Zeroizing::new(key),
        nonce_prefix,
    }))
}

/// The padded plaintext of the blob of a message (§6.6): the JSON `{"text": {...}, "title", "url"}`,
/// keys in alphabetical order and only the parts there are, padded as an item payload
/// (`format-v1.md` §5.3). The message must not be empty and its parts follow the rules of
/// [`decode_message`]; like an item, the padded text is at most 1 MiB (`invalid_input`, "payload
/// exceeds 1 MiB", the answer an item gets).
pub fn encode_message(m: &OfferMessage) -> Result<Zeroizing<Vec<u8>>> {
    if m.is_empty() {
        return Err(CoreError::input("an empty message"));
    }
    if !message_ok(m) {
        return Err(CoreError::input(
            "message: no empty part, and a link that is http or https",
        ));
    }
    let json = |s: &str| {
        serde_json::to_string(s).map_err(|_| CoreError::Internal {
            reason: "json serialization failed".into(),
        })
    };
    let mut parts: Vec<Zeroizing<String>> = Vec::new();
    if let Some(t) = &m.text {
        let mut text = Zeroizing::new(String::from("\"text\":{"));
        if let Some(md) = &t.markdown {
            text.push_str("\"markdown\":");
            text.push_str(&json(md)?);
            text.push(',');
        }
        text.push_str("\"plain\":");
        text.push_str(&json(&t.plain)?);
        text.push_str(if t.markdown_by_default && t.markdown.is_some() {
            ",\"source_format\":\"markdown\"}"
        } else {
            ",\"source_format\":\"plain\"}"
        });
        parts.push(text);
    }
    if let Some(t) = &m.title {
        parts.push(Zeroizing::new(format!("\"title\":{}", json(t)?)));
    }
    if let Some(u) = &m.url {
        parts.push(Zeroizing::new(format!("\"url\":{}", json(u)?)));
    }
    let mut out = Zeroizing::new(String::from("{"));
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(p);
    }
    out.push('}');
    let padded = Zeroizing::new(pad_payload(out.as_bytes()));
    if padded.len() > MAX_PAYLOAD_LEN {
        return Err(CoreError::input("payload exceeds 1 MiB"));
    }
    Ok(padded)
}

/// Reads the padded plaintext of the blob of a message (§6.6) through an allowlist: `title`,
/// `text{plain, markdown, source_format}` and `url`, read as an item reads them (`format-v1.md`
/// §5.4.1). `null` is absent; `html` and every other field are ignored, and a `source_format` other
/// than `"markdown"` (or Markdown that is not there) is plain. A repeated key, a bad padding, a part
/// of the wrong type or empty, a link that is not http(s) or hides text, or a message that sanitising
/// empties is [`ContactError::OfferMalformed`]. The title and the text come out sanitised
/// (`sanitize_title`, `sanitize_text`): they are shown before any consent and written into an item.
pub fn decode_message(padded: &[u8]) -> Result<OfferMessage> {
    if padded.len() > MAX_PAYLOAD_LEN {
        return Err(malformed());
    }
    let plain = unpad_payload(padded).map_err(|_| malformed())?;
    let text = std::str::from_utf8(plain).map_err(|_| malformed())?;
    reject_duplicate_keys(text.as_bytes()).map_err(|_| malformed())?;
    let root: Value = serde_json::from_str(text).map_err(|_| malformed())?;
    let root = root.as_object().ok_or_else(malformed)?;
    let string = |key: &str| -> Result<Option<String>> {
        match root.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(_) => Err(malformed()),
        }
    };
    let text = match root.get("text") {
        None | Some(Value::Null) => None,
        Some(Value::Object(o)) => {
            let plain = o
                .get("plain")
                .and_then(Value::as_str)
                .ok_or_else(malformed)?;
            let markdown = match o.get("markdown") {
                None | Some(Value::Null) => None,
                Some(Value::String(m)) => Some(m.clone()),
                Some(_) => return Err(malformed()),
            };
            let by_default = match o.get("source_format") {
                None | Some(Value::Null) => false,
                Some(Value::String(f)) => f == "markdown",
                Some(_) => return Err(malformed()),
            };
            Some(OfferText {
                plain: plain.to_owned(),
                markdown_by_default: by_default && markdown.is_some(),
                markdown,
            })
        }
        Some(_) => return Err(malformed()),
    };
    let m = OfferMessage {
        title: string("title")?,
        text,
        url: string("url")?,
    };
    if !message_ok(&m) {
        return Err(malformed());
    }
    let m = OfferMessage {
        title: m.title.as_deref().and_then(sanitize_title),
        text: m.text.and_then(sanitized_text),
        url: m.url,
    };
    // A blob of a message that says nothing is not a message.
    if m.is_empty() {
        return Err(malformed());
    }
    Ok(m)
}

/// The text with `sanitize_text` applied to its plain text and its Markdown. A plain text that it
/// empties leaves no text (an item's text always has one); a Markdown that it empties is dropped.
pub(crate) fn sanitized_text(t: OfferText) -> Option<OfferText> {
    let plain = sanitize_text(&t.plain)?;
    let markdown = t.markdown.as_deref().and_then(sanitize_text);
    Some(OfferText {
        plain,
        markdown_by_default: t.markdown_by_default && markdown.is_some(),
        markdown,
    })
}

/// Checks what a sender is about to write against the same limits the reader enforces, so that an
/// offer this device builds is never refused by the reader of another.
pub(crate) fn check_manifest_input(
    files: &[ManifestFile],
    message: Option<&MessageBlob>,
    keep_secs: Option<u64>,
) -> Result<()> {
    if files.len() > MAX_OFFER_FILES {
        return Err(CoreError::input("an offer carries at most 32 files"));
    }
    if files.is_empty() && message.is_none() {
        return Err(CoreError::input("an offer carries files or a message"));
    }
    if message.is_some_and(|m| !message_size_ok(m.size)) {
        return Err(CoreError::input(
            "the blob of a message is a padded message of 256 bytes to 1 MiB",
        ));
    }
    let mut seen: BTreeSet<[u8; 16]> = message.iter().map(|m| m.blob_id).collect();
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
/// is the same on every platform (the vectors pin it); the reference to the blob of a message comes
/// after `keep_secs`, only when there is one, so an offer of files alone is written as before.
/// `hidden` (§7.6) writes the same entries as `hidden_files` (only when there are some, after an empty
/// `files`) and `hidden_message`. The text holds the base64 keys, so it is wiped when dropped.
pub(crate) fn write_manifest(
    files: &[ManifestFile],
    message: Option<&MessageBlob>,
    keep_secs: Option<u64>,
    hidden: bool,
) -> Result<Zeroizing<String>> {
    let mut out = Zeroizing::new(String::from(if hidden && !files.is_empty() {
        "{\"files\":[],\"hidden_files\":["
    } else {
        "{\"files\":["
    }));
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
    // The blob of the message, under its own key: the root keys `title`, `text` and `url` are
    // hostile fields that a reader ignores (the frozen vectors say so).
    if let Some(m) = message {
        let key = Zeroizing::new(B64.encode(*m.key));
        out.push_str(&format!(
            ",\"{}\":{{\"blob_id\":\"{}\",\"key\":\"",
            if hidden { "hidden_message" } else { "message" },
            format_uuid(&m.blob_id)
        ));
        out.push_str(&key);
        out.push_str(&format!(
            "\",\"nonce_prefix\":\"{}\",\"size\":{}}}",
            B64.encode(m.nonce_prefix),
            m.size
        ));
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

#[cfg(test)]
mod message_tests {
    use super::{
        decode_message, encode_message, read_manifest, write_manifest, MessageBlob, OfferMessage,
        OfferText,
    };
    use crate::format::MAX_PAYLOAD_LEN;
    use zeroize::Zeroizing;

    fn decode(json: &str) -> crate::error::Result<OfferMessage> {
        decode_message(&crate::envelope::pad_payload(json.as_bytes()))
    }

    fn text_of(json: &str) -> Option<OfferText> {
        decode(json).unwrap().text
    }

    fn blob(size: u64) -> MessageBlob {
        MessageBlob {
            blob_id: [7; 16],
            size,
            key: Zeroizing::new([1; 32]),
            nonce_prefix: [2; 19],
        }
    }

    #[test]
    fn the_manifest_names_the_blob_of_the_message() {
        let written = write_manifest(&[], Some(&blob(512)), None, false).unwrap();
        assert_eq!(
            written.as_str(),
            r#"{"files":[],"message":{"blob_id":"07070707-0707-0707-0707-070707070707","key":"AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=","nonce_prefix":"AgICAgICAgICAgICAgICAgICAg==","size":512}}"#
        );
        let read = read_manifest(written.as_bytes()).unwrap();
        let m = read.message.unwrap();
        assert_eq!(
            (m.blob_id, m.size, *m.key, m.nonce_prefix),
            ([7; 16], 512, [1; 32], [2; 19])
        );
        // The size is that of a padded message: a multiple of 256, from 256 to 1 MiB.
        for bad in [0, 255, 257, MAX_PAYLOAD_LEN as u64 + 256] {
            let text = write_manifest(&[], Some(&blob(512)), None, false)
                .unwrap()
                .replace("\"size\":512", &format!("\"size\":{bad}"));
            assert!(read_manifest(text.as_bytes()).is_err(), "{bad}");
        }
        // No file and no message is not an offer.
        assert!(read_manifest(br#"{"files":[]}"#).is_err());
        assert!(read_manifest(br#"{"files":[],"message":{"text":{"plain":"a"}}}"#).is_err());
    }

    #[test]
    fn a_hidden_manifest_has_names_of_its_own_and_is_hidden_as_a_whole() {
        let file = super::ManifestFile {
            blob_id: [9; 16],
            name: "card.jpg".into(),
            size: 3,
            key: Zeroizing::new([3; 32]),
            nonce_prefix: [4; 19],
        };
        let files = std::slice::from_ref(&file);
        let read = |text: &str| read_manifest(text.as_bytes());
        for (files, message) in [
            (files, None),
            (&[][..], Some(blob(512))),
            (files, Some(blob(512))),
        ] {
            let written = write_manifest(files, message.as_ref(), Some(60), true).unwrap();
            assert!(written.starts_with("{\"files\":[]"), "{}", *written);
            let m = read(&written).unwrap();
            assert!(m.hidden);
            assert_eq!(m.files.len(), files.len());
            assert_eq!(m.message.is_some(), message.is_some());
            assert_eq!(m.keep_secs, Some(60));
            // What a build that does not know the names reads: nothing, so it refuses the offer.
            let old = written
                .replace("hidden_files", "unknown_files")
                .replace("hidden_message", "unknown_message");
            assert!(read(&old).is_err());
            // An ordinary part beside it, whatever it is.
            let plain = write_manifest(std::slice::from_ref(&file), None, None, false).unwrap();
            let entry = &plain["{\"files\":[".len()..plain.len() - 2];
            assert!(
                read(&written.replacen("\"files\":[]", &format!("\"files\":[{entry}]"), 1))
                    .is_err()
            );
            // `secret` is refused as ever.
            assert!(read(&written.replacen('{', "{\"secret\":true,", 1)).is_err());
        }
        // Ordinary and hidden messages together.
        let both = write_manifest(&[], Some(&blob(512)), None, false)
            .unwrap()
            .replacen('{', "{\"hidden_message\":null,", 1);
        assert!(!read(&both).unwrap().hidden, "null is absent");
        let m = write_manifest(&[], Some(&blob(512)), None, true).unwrap();
        let m = m
            .trim_start_matches("{\"files\":[],")
            .trim_end_matches('}')
            .to_owned()
            + "}";
        assert!(read(&format!(
            "{{\"files\":[],{m},{}}}",
            m.replace("hidden_message", "message")
        ))
        .is_err());
        // Wrong types; an empty list is absent.
        for bad in [
            r#"{"files":[],"hidden_files":{}}"#,
            r#"{"files":[],"hidden_files":true}"#,
            r#"{"files":[],"hidden_files":[]}"#,
            r#"{"files":[],"hidden_files":null}"#,
            r#"{"files":[],"hidden_message":"a"}"#,
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
        assert!(
            read(&format!("{{\"files\":[],\"hidden_files\":[],{m}}}"))
                .unwrap()
                .hidden
        );
        assert!(
            read(&format!("{{\"hidden_files\":[],{m}}}")).is_err(),
            "`files` stays required"
        );
    }

    #[test]
    fn the_text_of_a_message_is_written_and_read_as_the_text_of_an_item() {
        // Keys in alphabetical order; `markdown` only when there is some.
        let m = OfferMessage {
            title: Some("T".into()),
            text: Some(OfferText {
                plain: "Bonjour".into(),
                markdown: Some("**Bonjour**".into()),
                markdown_by_default: true,
            }),
            url: Some("https://example.org".into()),
        };
        let padded = encode_message(&m).unwrap();
        assert_eq!(padded.len() % 256, 0);
        let json = crate::envelope::unpad_payload(&padded).unwrap();
        assert_eq!(
            std::str::from_utf8(json).unwrap(),
            r#"{"text":{"markdown":"**Bonjour**","plain":"Bonjour","source_format":"markdown"},"title":"T","url":"https://example.org"}"#
        );
        assert_eq!(decode_message(&padded).unwrap(), m);
        let plain = OfferMessage::from_shown(None, Some("a note".into()), false, None);
        let padded = encode_message(&plain).unwrap();
        assert_eq!(
            std::str::from_utf8(crate::envelope::unpad_payload(&padded).unwrap()).unwrap(),
            r#"{"text":{"plain":"a note","source_format":"plain"}}"#
        );
    }

    #[test]
    fn a_message_has_the_room_of_an_item() {
        // Close to 1 MiB padded: it goes, and one byte more does not (the answer an item gets).
        let room = MAX_PAYLOAD_LEN - 1 - r#"{"text":{"plain":"","source_format":"plain"}}"#.len();
        let fits = OfferMessage::from_shown(None, Some("x".repeat(room)), false, None);
        let padded = encode_message(&fits).unwrap();
        assert_eq!(padded.len(), MAX_PAYLOAD_LEN);
        assert_eq!(decode_message(&padded).unwrap(), fits);
        let over = OfferMessage::from_shown(None, Some("x".repeat(room + 1)), false, None);
        let e = encode_message(&over).unwrap_err();
        assert_eq!(e.code(), "invalid_input");
        assert!(encode_message(&OfferMessage::default()).is_err());
    }

    #[test]
    fn a_text_is_read_like_an_item_text_and_never_as_html() {
        // No `source_format`: plain, the Markdown kept for whoever wants it.
        let t = text_of(r#"{"text":{"plain":"a","markdown":"*a*"}}"#).unwrap();
        assert_eq!(t.shown(), ("a", false));
        assert_eq!(t.markdown.as_deref(), Some("*a*"));
        // `"html"` (or anything else unknown) is plain, and the HTML itself is never read.
        let t = text_of(
            r#"{"text":{"plain":"a","html":"<b>a</b>","source_format":"html"},"html":"x"}"#,
        )
        .unwrap();
        assert_eq!(t, OfferText::plain("a"));
        // Markdown asked for but not there: plain.
        let t = text_of(r#"{"text":{"plain":"a","source_format":"markdown"}}"#).unwrap();
        assert_eq!(t.shown(), ("a", false));
        // `plain` is required, as in an item; the shape of the first betas is not a text.
        for bad in [
            r#"{"text":{"markdown":"*a*","source_format":"markdown"}}"#,
            r#"{"text":{"body":"a","format":"plain"}}"#,
            r#"{"text":{"plain":1}}"#,
            r#"{"text":{"plain":"a","markdown":2}}"#,
            r#"{"text":"a"}"#,
            r#"{"title":"a","title":"b"}"#,
            r#"{"title":""}"#,
            r#"{"url":"javascript:alert(1)"}"#,
            "{\"url\":\"https://example.org/\\u202efdp.exe\"}",
            r#"{}"#,
            "{\"title\":\"\\u202e\"}",
            r#"[]"#,
        ] {
            assert!(decode(bad).is_err(), "{bad}");
        }
        // Not padded, or not UTF-8.
        assert!(decode_message(br#"{"title":"a"}"#).is_err());
        assert!(decode_message(&crate::envelope::pad_payload(&[0xff, 0xfe])).is_err());
    }
}
