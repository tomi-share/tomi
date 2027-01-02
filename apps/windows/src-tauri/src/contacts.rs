//! Contacts and direct sharing, as the app sees them (`spec/contacts-v1.md`,
//! `docs/contacts-direct-sharing.md`): the exchange of two people, their contacts, and the files
//! they send each other. Reached through [`crate::core_api::TomiCore::contacts`].
//!
//! A contact is ANOTHER person's space, not a device of this person's: what is sent to one is a
//! file offer that the recipient accepts or not. The core owns everything that matters (keys,
//! codes, sealed offers, relay); nothing here is cryptography or protocol, and this module does
//! not even name a type of `tomi-core`: the adapter that does is `real_core/contacts.rs`, and a
//! test keeps it the only one ([`tests::only_the_adapter_names_the_contacts_of_the_core`]).
//!
//! Mirrors the Kotlin `ContactsCore` (`apps/android/.../core/ContactsCore.kt`) and the Swift
//! `ContactsCore` (`apps/apple/Packages/TomiKit`): the same operations, the same contract notes
//! and the same failures. What differs on purpose, to fit a desktop host whose webview is not
//! trusted:
//!
//! * the exchange is driven by calls of the window, like on Android, but the session itself stays
//!   in Rust and the window holds an opaque id ([`ExchangeView::id`]). One exchange runs at a time;
//!   starting another ends the first;
//! * a device of a contact is named by its [`ContactDevice::fingerprint`] and never by its key: the
//!   key does not cross to the webview, and the confirmation finds the device again in Rust;
//! * the files of an offer are paths the app itself vouches for ([`crate::paths::PathRegistry`]),
//!   never a path the webview names ([`offer_files`]);
//! * an offer carries files, a message (title, text, link) or both. Hidden content goes only when the
//!   caller says so (`secret`, `hidden`), after a confirmation that names the contact and an
//!   authentication (`commands.rs`), and it arrives hidden: the core checks the flag of an item of the
//!   feed itself, and never sends one the other way. A file that comes from a hidden item is refused
//!   here in an ordinary offer: the copy "Open" made of one (`real_core/contacts.rs`) and one copied
//!   from Tomi or marked as sensitive, then pasted ([`crate::paths::PathRegistry::is_hidden`]). A copy
//!   the person saved elsewhere is an ordinary file: nothing tells it apart.
//!
//! Every name here is content (AGENTS.md, golden rule 3): the name this person gave a contact, the
//! name the contact presents, the names of the files. The `Debug` of every type that holds one is
//! redacted, so that a log line, a failed assertion or a `{:?}` cannot leak it. The codes of an
//! exchange (the verification code and the pairing code are [`SecretText`], the safety code is
//! [`SafetyCode`]) are shown on a screen excluded from capture and never logged, copied or shared.
//! Nothing here carries a key.

use std::path::Path;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::{AppError, AppResult};
use crate::ingest;
use crate::model::Attachment;
use crate::paths::PathRegistry;
use crate::qr::Qr;
use crate::secret::SecretText;

/// How many files one offer carries at most: as many as an item (`spec/contacts-v1.md` §6.1).
pub const MAX_OFFER_FILES: usize = crate::limits::MAX_FILES_PER_ITEM;

/// The message an offer carries with its files, or alone: what an item calls its title, its text and
/// its link. The text is plain or Markdown (`markdown`), never HTML. Content (golden rule 3): its
/// `Debug` says what is there, never what it says.
#[derive(Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfferMessage {
    pub title: Option<String>,
    pub text: Option<String>,
    /// The text is Markdown; otherwise it is plain text.
    pub markdown: bool,
    /// An `http` or `https` link.
    pub url: Option<String>,
}

impl OfferMessage {
    /// No title, no text, no link.
    pub fn is_empty(&self) -> bool {
        self.title.is_none() && self.text.is_none() && self.url.is_none()
    }

    /// The message fits the budget of an item (`limits::MAX_PAYLOAD_BYTES`, 1 MiB once padded), the
    /// only limit of a message: the title, the text and the link have none of their own, as for the
    /// person's own devices. An upper bound of what the core writes (a Markdown text goes twice, as
    /// its source and as its plain text); the core refuses more on its own (`invalid_input`).
    pub fn fits_payload(&self) -> bool {
        // The keys, the braces and `source_format`. Rounded up.
        const OVERHEAD: usize = 100;
        let json_len = |s: &Option<String>| s.as_deref().map_or(0, crate::limits::json_len);
        let text = json_len(&self.text) * if self.markdown { 2 } else { 1 };
        crate::limits::payload_fits(OVERHEAD + json_len(&self.title) + text + json_len(&self.url))
    }
}

impl std::fmt::Debug for OfferMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OfferMessage")
            .field("has_title", &self.title.is_some())
            .field("has_text", &self.text.is_some())
            .field("markdown", &self.markdown)
            .field("has_url", &self.url.is_some())
            .finish()
    }
}

/// The message of a draft of the composer, for a contact: the title and the link trimmed, the text as
/// typed, blank parts left out. The text is never HTML: a pasted HTML flavour is dropped and its plain
/// text goes, and it is Markdown only when the composer said so (`source_format` Markdown, or a
/// Markdown representation). A link that is not a single `http(s)` address is
/// `error.invalid_url`, as for the person's own devices. The size is not checked here
/// ([`OfferMessage::fits_payload`]).
pub fn offer_message(input: &crate::draft::DraftInput) -> AppResult<OfferMessage> {
    let trimmed = |s: &Option<String>| {
        s.as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    };
    let url = trimmed(&input.url);
    if let Some(u) = &url {
        if crate::detect::single_url(u).is_none() {
            return Err(AppError::new("error.invalid_url"));
        }
    }
    let (text, markdown) = match input.text.as_ref().filter(|t| !t.plain.trim().is_empty()) {
        None => (None, false),
        Some(t) => {
            let markdown = input.source_format == Some(crate::model::SourceFormat::Markdown)
                || t.markdown.as_deref().is_some_and(|m| !m.trim().is_empty());
            // Trimmed, as the core and the other apps count it against the limit.
            let text = match t.markdown.as_deref().filter(|m| !m.trim().is_empty()) {
                Some(m) => m.trim().to_owned(),
                None => t.plain.trim().to_owned(),
            };
            (Some(text), markdown)
        }
    };
    Ok(OfferMessage {
        title: trimmed(&input.title),
        text,
        markdown,
        url,
    })
}

/// How a link was verified: face to face, or by a live call. A link takes the weaker of the two
/// people's declarations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VerificationLevel {
    InPerson,
    Remote,
}

/// State of a link with a contact. A removed link is never listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ContactLinkState {
    /// Files can be sent to this contact (when [`Contact::can_send`]).
    Active,
    /// Nothing is sent to or accepted from this contact until a new exchange (or a newer device
    /// set of theirs) cures it.
    Suspended,
}

/// The 20 digits of the two pins in five groups of four, compared by the two people (and, in a
/// remote re-verification, read aloud in full). Shown, never logged: `Debug` is redacted.
/// Serialised as its groups.
#[derive(Clone, PartialEq, Eq)]
pub struct SafetyCode(String);

impl SafetyCode {
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// The groups of digits as the core wrote them (`"9257"`, `"6426"`...), whatever the
    /// separator.
    pub fn groups(&self) -> Vec<String> {
        self.0
            .split([' ', '\u{a0}', '\u{202f}', '-'])
            .filter(|g| !g.is_empty())
            .map(str::to_owned)
            .collect()
    }
}

impl std::fmt::Debug for SafetyCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SafetyCode(<redacted>)")
    }
}

impl Serialize for SafetyCode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.groups().serialize(serializer)
    }
}

/// A device of a contact, as the link trusts it; the key stays in Rust. No window shows it: a
/// contact's devices are not this person's business, and the core trusts every device of the
/// contact's accepted device set (`confirmed` is always true now).
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactDevice {
    /// Four groups of four hexadecimal digits: the short name of the device.
    pub fingerprint: String,
    pub capable: bool,
    pub confirmed: bool,
}

impl std::fmt::Debug for ContactDevice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContactDevice")
            .field("capable", &self.capable)
            .field("confirmed", &self.confirmed)
            .finish_non_exhaustive()
    }
}

/// A contact, for a list or a sheet. `peer_space_id` is what every call about a contact names it
/// by.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Contact {
    pub peer_space_id: String,
    /// What this person calls the contact.
    pub petname: String,
    /// What the contact presented itself as: not verified by anything.
    pub presented_name: String,
    pub state: ContactLinkState,
    /// How the link was verified last; `None` for a link that carries no level.
    pub level: Option<VerificationLevel>,
    pub favourite: bool,
    /// Local only: a new exchange with this contact is refused.
    pub blocked: bool,
    /// Local only: when this device last sent to the contact (ms since the Unix epoch).
    pub last_used: Option<i64>,
    pub safety_code: SafetyCode,
    pub devices: Vec<ContactDevice>,
    /// The link shows "needs verification": show it and offer a new exchange.
    pub needs_verification: bool,
    /// Files can be sent right now: active, with a confirmed contact-capable device.
    pub can_send: bool,
    /// Hidden content can be sent too: one of those devices reads it.
    pub can_send_hidden: bool,
}

impl Contact {
    /// The contact without its safety code (it serialises as `[]`): what every call that is not "Show"
    /// hands to a window. The code is read on its own, by the big window only.
    pub fn without_code(mut self) -> Self {
        self.safety_code = SafetyCode::new("");
        self
    }
}

impl std::fmt::Debug for Contact {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Contact")
            .field("state", &self.state)
            .field("favourite", &self.favourite)
            .field("blocked", &self.blocked)
            .field("devices", &self.devices.len())
            .finish_non_exhaustive()
    }
}

/// Where an exchange is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ExchangePhase {
    AwaitPeer,
    Verify,
    AwaitConfirmation,
    Completing,
    Done,
    Cancelled,
    Failed,
}

/// What the person who started an exchange sees, and what drives it from then on. The code and the
/// QR code are secrets ([`SecretText`] and [`Qr`] hide themselves from `Debug`); `link` of the core
/// is baked into `qr` and never leaves Rust.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExchangeView {
    /// Names the session in every call that follows. Opaque, not secret.
    pub id: String,
    /// The level this side declared.
    pub mode: VerificationLevel,
    pub phase: ExchangePhase,
    /// The code to show (`4821-crayon-renard`): the inviter only, and until the exchange is over.
    /// Read aloud in a remote exchange. Never copied.
    pub code: Option<SecretText>,
    /// What to draw as a QR code, exactly as it is: in person only (never in a remote exchange),
    /// for the inviter, and until the exchange is over.
    pub qr: Option<Qr>,
    /// When the relay drops the channel if nobody used the code, in ms since the Unix epoch on the
    /// clock of this PC. With `code`.
    pub expires_at: Option<i64>,
}

/// What the user compares and decides on, from the moment the other person said hello.
/// `display_name` is what they CLAIM to be called, not verified by anything: it is checked with the
/// person. `full_code_required`: a remote re-verification, where all 20 digits of `safety_code` are
/// read aloud and compared, and the confirmation needs `full_code_compared`.
#[derive(Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExchangePrompt {
    /// The 6 digits of this session, `482 913`.
    pub verification_code: SecretText,
    pub safety_code: SafetyCode,
    pub display_name: String,
    /// The level the link will have if confirmed: the weaker of the two declared modes.
    pub level: VerificationLevel,
    /// One side re-verifies an existing link (suspended, or a new anchor).
    pub reverify: bool,
    pub full_code_required: bool,
    pub peer_space_id: String,
    /// Devices of theirs that their first statement lists.
    pub peer_device_count: u32,
}

impl std::fmt::Debug for ExchangePrompt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExchangePrompt")
            .field("level", &self.level)
            .field("reverify", &self.reverify)
            .field("full_code_required", &self.full_code_required)
            .finish_non_exhaustive()
    }
}

/// One file of a received offer, as the user is shown it before consenting.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestFile {
    pub name: String,
    pub size: u64,
}

impl std::fmt::Debug for RequestFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RequestFile(<redacted>)")
    }
}

/// What the user is shown before consenting: the message (title, text, link) and the names and sizes
/// of the files; no file is downloaded yet. A request may carry no file at all. For a hidden one,
/// only how many files and their total size: nothing else is known before the person accepts.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestPreview {
    pub message: OfferMessage,
    pub files: Vec<RequestFile>,
    pub file_count: u32,
    pub total_bytes: u64,
    /// The sender's suggestion to keep the files, in seconds; applied only if the user accepts with
    /// `keep`. Never an expiry the sender imposes.
    pub keep_suggestion_secs: Option<u64>,
    /// Hidden content: `message` and `files` are empty.
    pub hidden: bool,
    /// One of the files is a program by its name (said by the core, which knows the names of a hidden
    /// request).
    pub has_executable: bool,
}

impl std::fmt::Debug for RequestPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RequestPreview")
            .field("files", &self.file_count)
            .field("total_bytes", &self.total_bytes)
            .field("hidden", &self.hidden)
            .finish_non_exhaustive()
    }
}

/// The contact an attributed request comes from.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestSender {
    pub peer_space_id: String,
    /// What this person calls the contact, now.
    pub petname: String,
    pub level: Option<VerificationLevel>,
}

impl std::fmt::Debug for RequestSender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RequestSender")
            .field("level", &self.level)
            .finish_non_exhaustive()
    }
}

/// Where a received request stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RequestStatus {
    Pending,
    Accepting,
    Accepted,
    Refused,
    Rejected,
    Expired,
}

/// A received offer, for a list or a sheet.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactRequest {
    pub offer_id: String,
    /// The contact it comes from; `None` when it was refused before its signature verified: shown
    /// as an unknown sender.
    pub from: Option<RequestSender>,
    pub status: RequestStatus,
    pub received_at: i64,
    pub expires_at: i64,
    /// Another device of the person is accepting it.
    pub handled_elsewhere: bool,
    /// A stable code: why this device refused it without asking, or how the relay closed it.
    pub reason: Option<String>,
    /// The item the files became, once accepted.
    pub item_id: Option<String>,
    /// Present while the request is open.
    pub preview: Option<RequestPreview>,
}

impl std::fmt::Debug for ContactRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContactRequest")
            .field("offer_id", &self.offer_id)
            .field("status", &self.status)
            .field("attributed", &self.from.is_some())
            .finish_non_exhaustive()
    }
}

/// Status of an offer this person sent. `NotAccepted` is one answer for a refusal and for an offer
/// that ended: the sender never learns which.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum OfferState {
    Uploading,
    Pending,
    Accepted,
    NotAccepted,
    Withdrawn,
    Failed,
}

/// An offer this person sent, from any of their devices.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutgoingOffer {
    pub offer_id: String,
    pub peer_space_id: String,
    pub state: OfferState,
    pub created_at: i64,
    /// Time of the last change of state.
    pub changed_at: i64,
    /// When the relay drops the offer.
    pub expires_at: i64,
    pub file_count: u32,
    pub total_bytes: u64,
    /// The file names, in order. For an offer another device made, only the first is known (the
    /// others are empty).
    pub names: Vec<String>,
    /// The size of each file, in the order of `names`; empty when not known (another device sent it).
    pub sizes: Vec<u64>,
    /// The message sent with it. On the device that sent it, all of it; for an offer another device
    /// made, only the title.
    pub message: OfferMessage,
    /// It carried a title, a text or a link (known on the device that sent it).
    pub has_message: bool,
    /// [`ContactsCore::withdraw`] can still take it back.
    pub withdrawable: bool,
    /// [`ContactsCore::dismiss_offer`] clears it now. False while it is uploading or waiting for an
    /// answer, and for a withdrawn offer whose withdrawal the core has not settled at the relay yet
    /// (shown as "being withdrawn"): clearing it would be refused with
    /// [`ContactFailure::NotFinished`].
    pub dismissable: bool,
    /// Hidden content (known on the device that sent it): no name, no size and no message here.
    pub hidden: bool,
}

impl std::fmt::Debug for OutgoingOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutgoingOffer")
            .field("offer_id", &self.offer_id)
            .field("state", &self.state)
            .field("file_count", &self.file_count)
            .finish_non_exhaustive()
    }
}

/// What one read of the inbox did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxReport {
    pub new_requests: u32,
    pub rejected: u32,
    pub replayed: u32,
    pub closed: u32,
    /// The relay could not be reached: nothing changed.
    pub offline: bool,
    pub failed: u32,
}

/// Where an accepted item came from. `petname` is what this person called the contact when they
/// ACCEPTED: it does not follow a rename. A hidden item has one too when a contact sent it hidden.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provenance {
    pub peer_space_id: String,
    pub petname: String,
    pub level: VerificationLevel,
    /// When the offer was accepted (ms since the Unix epoch).
    pub accepted_at: i64,
}

impl std::fmt::Debug for Provenance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Provenance")
            .field("level", &self.level)
            .finish_non_exhaustive()
    }
}

/// A file to send: where it is, and the name the recipient sees. Built only by [`offer_files`], so
/// the path is one the app vouches for. The path and the name are not printed.
#[derive(Clone, PartialEq, Eq)]
pub struct OfferFile {
    pub path: String,
    pub name: String,
}

impl std::fmt::Debug for OfferFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("OfferFile(<redacted>)")
    }
}

/// The files of an offer, from what the window declared: each path must be one the app vouches for
/// (staged, dropped, picked, sent to), is read again from the disk and checked against the limits
/// of an item; the name is the one of the file on the disk. At most [`MAX_OFFER_FILES`]; none is
/// fine (an offer may be a message alone: the caller checks that something is sent). The window is
/// not trusted for a path, a size or a name, and never names a file of the core's own store: those
/// are not in the registry.
///
/// **All or nothing** (the cases of Android's `ContactOfferCoordinator`): a file that cannot be
/// handed over is never dropped quietly, because an offer is what the person chose, all of it or none.
/// A file that is too large, or too many files, is [`ContactFailure::TooLarge`]; one that cannot be
/// read (gone, moved, not a regular file, not a path the app vouched for) is
/// [`ContactFailure::FileInvalid`], whose sentence says so and does not blame the size. One that was
/// copied from a hidden item of Tomi, or marked as sensitive, then pasted, goes in a hidden offer
/// only (`secret`): else it is [`ContactFailure::HiddenNotAllowed`].
pub fn offer_files(
    registry: &PathRegistry,
    declared: &[Attachment],
    secret: bool,
) -> AppResult<Vec<OfferFile>> {
    if declared.is_empty() {
        return Ok(Vec::new());
    }
    if declared.len() > MAX_OFFER_FILES {
        return Err(ContactFailure::TooLarge.into());
    }
    if !secret
        && declared
            .iter()
            .filter_map(|a| a.path.as_deref())
            .any(|p| registry.is_hidden(Path::new(p)))
    {
        return Err(ContactFailure::HiddenNotAllowed.into());
    }
    let described = ingest::validate_attachments_with(registry, declared, false).map_err(|e| {
        match e.code.as_str() {
            "error.file_too_large" | "error.item_too_large" => ContactFailure::TooLarge,
            _ => ContactFailure::FileInvalid,
        }
    })?;
    // An offer keeps its own limit, whatever the space takes (`spec/contacts-v1.md`).
    if described
        .iter()
        .any(|a| a.size > crate::limits::MAX_OFFER_FILE_BYTES)
    {
        return Err(ContactFailure::TooLarge.into());
    }
    described
        .into_iter()
        .map(|a| {
            let path = a
                .path
                .filter(|p| Path::new(p).is_file())
                .ok_or(ContactFailure::FileInvalid)?;
            Ok(OfferFile { path, name: a.name })
        })
        .collect::<Result<Vec<_>, ContactFailure>>()
        .map_err(AppError::from)
}

/// Why a contacts call did not go through. Each value has a message in the window
/// ([`ContactFailure::app_code`]); none of them names a contact, a file or a code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContactFailure {
    /// The relay does not offer contacts (or this is the demo, or this PC is in no space): hide
    /// them.
    Unavailable,
    /// This person has not set the name they present yet.
    PresentedNameRequired,
    /// Another exchange is already running on this device.
    ExchangeBusy,
    /// The code ran out.
    Expired,
    /// Another device already used this code.
    Taken,
    /// The other person (or this one) cancelled.
    Cancelled,
    /// The key exchange failed: indistinguishable from a wrong code.
    WrongCode,
    /// The other side needs a newer app, or the relay requires one: update Tomi.
    UpdateRequired,
    /// The code is one of this person's own spaces.
    SelfLink,
    /// One of the two people has more devices than a link can carry.
    TooManyDevices,
    /// This person blocked that contact.
    ContactBlocked,
    /// A remote re-verification: all 20 digits must be compared first. The exchange stays usable.
    FullCodeRequired,
    /// The recipient did not accept (removed, blocked or unknown contact, or the offer ended): one
    /// answer for all.
    NotAccepted,
    /// The link is suspended: a new exchange cures it.
    Suspended,
    /// The contact has no device that can receive yet ("not ready").
    NoConfirmedRecipient,
    /// No device of the contact can receive files yet (an older app).
    RecipientNotCapable,
    /// More than 32 files, a file above 25 MiB, an offer above 100 MiB (`offer_too_large`). A message
    /// has the limit of an item (1 MiB), refused as for an item (`error.payload_too_large`).
    TooLarge,
    /// Too many offers already wait for this contact.
    OfferLimit,
    /// The contact's inbox is full.
    InboxFull,
    /// Hidden content never goes by an ordinary send, and an "after reading" item by none.
    HiddenNotAllowed,
    /// No device of the contact reads hidden content yet (an older Tomi). Never sent unhidden instead.
    HiddenNotSupported,
    /// The contact's Tomi (their devices or their relay) can only receive files for now (an older
    /// version): the message cannot go.
    FilesOnly,
    /// The recipient is accepting this offer right now: it cannot be withdrawn.
    Claimed,
    /// The offer already ended.
    Closed,
    /// A sent offer is not finished: it is still uploading or waiting for an answer, or its
    /// withdrawal is not settled yet. Withdraw it first, or wait for the next sync.
    NotFinished,
    /// The offer reached its 7 days.
    OfferExpired,
    /// The offer is not known (any more).
    OfferNotFound,
    /// A file of the offer cannot be imported.
    FileInvalid,
    /// The contact is not known (any more).
    ContactNotFound,
    /// The upload could not go on (its staged files or its slot at the relay are gone): send again.
    SendInterrupted,
    /// The relay could not be reached, or answered with a temporary error. Try again.
    Network,
    /// Two exchanges are already open at the relay.
    ChannelLimit,
    /// This device can no longer use the relay (removed from the space...).
    DeviceBlocked,
    /// The code or the link cannot be read. Nothing was consumed: the user can fix the typo and
    /// retry.
    InvalidCode,
    /// Storage failure, internal error or a refusal the app has no message for.
    Unexpected,
}

impl ContactFailure {
    /// Every failure, for the tests that walk them all.
    #[cfg(test)]
    pub const ALL: [ContactFailure; 35] = [
        Self::Unavailable,
        Self::PresentedNameRequired,
        Self::ExchangeBusy,
        Self::Expired,
        Self::Taken,
        Self::Cancelled,
        Self::WrongCode,
        Self::UpdateRequired,
        Self::SelfLink,
        Self::TooManyDevices,
        Self::ContactBlocked,
        Self::FullCodeRequired,
        Self::NotAccepted,
        Self::Suspended,
        Self::NoConfirmedRecipient,
        Self::RecipientNotCapable,
        Self::TooLarge,
        Self::OfferLimit,
        Self::InboxFull,
        Self::HiddenNotAllowed,
        Self::HiddenNotSupported,
        Self::FilesOnly,
        Self::Claimed,
        Self::Closed,
        Self::NotFinished,
        Self::OfferExpired,
        Self::OfferNotFound,
        Self::FileInvalid,
        Self::ContactNotFound,
        Self::SendInterrupted,
        Self::Network,
        Self::ChannelLimit,
        Self::DeviceBlocked,
        Self::InvalidCode,
        Self::Unexpected,
    ];

    /// A stable name, for the window to tell two failures that share a sentence apart. Never carries
    /// a name, a path or a code.
    pub fn code(self) -> &'static str {
        match self {
            Self::Unavailable => "unavailable",
            Self::PresentedNameRequired => "presented_name_required",
            Self::ExchangeBusy => "exchange_busy",
            Self::Expired => "expired",
            Self::Taken => "taken",
            Self::Cancelled => "cancelled",
            Self::WrongCode => "wrong_code",
            Self::UpdateRequired => "update_required",
            Self::SelfLink => "self_link",
            Self::TooManyDevices => "too_many_devices",
            Self::ContactBlocked => "contact_blocked",
            Self::FullCodeRequired => "full_code_required",
            Self::NotAccepted => "not_accepted",
            Self::Suspended => "suspended",
            Self::NoConfirmedRecipient => "no_confirmed_recipient",
            Self::RecipientNotCapable => "recipient_not_capable",
            Self::TooLarge => "too_large",
            Self::OfferLimit => "offer_limit",
            Self::InboxFull => "inbox_full",
            Self::HiddenNotAllowed => "hidden_not_allowed",
            Self::HiddenNotSupported => "hidden_not_supported",
            Self::FilesOnly => "files_only",
            Self::Claimed => "claimed",
            Self::Closed => "closed",
            Self::NotFinished => "not_finished",
            Self::OfferExpired => "offer_expired",
            Self::OfferNotFound => "offer_not_found",
            Self::FileInvalid => "file_invalid",
            Self::ContactNotFound => "contact_not_found",
            Self::SendInterrupted => "send_interrupted",
            Self::Network => "network",
            Self::ChannelLimit => "channel_limit",
            Self::DeviceBlocked => "device_blocked",
            Self::InvalidCode => "invalid_code",
            Self::Unexpected => "unexpected",
        }
    }

    /// The key of the sentence the window shows (`error.contact_*` in `src/lib/i18n`). One sentence
    /// per cause the person can act on, none that names a contact, a file or a code.
    ///
    /// The sender never learns why an offer did not arrive: a refusal, an offer that reached its end,
    /// a removed or a blocked contact all read "Not accepted" ([`Self::NotAccepted`],
    /// [`Self::OfferExpired`]). Do not add a sentence that tells them apart.
    pub fn app_code(self) -> &'static str {
        match self {
            Self::Unavailable => "error.contact_unavailable",
            Self::PresentedNameRequired => "error.contact_name_required",
            Self::ExchangeBusy | Self::ChannelLimit => "error.contact_exchange_busy",
            Self::Expired => "error.contact_expired",
            Self::Taken => "error.contact_taken",
            Self::Cancelled => "error.contact_cancelled",
            Self::WrongCode => "error.contact_wrong_code",
            Self::UpdateRequired => "error.contact_update_required",
            Self::SelfLink => "error.contact_self_link",
            Self::TooManyDevices => "error.contact_too_many_devices",
            Self::ContactBlocked => "error.contact_blocked",
            Self::FullCodeRequired => "error.contact_full_code",
            Self::NotAccepted | Self::OfferExpired => "error.contact_not_accepted",
            Self::Suspended => "error.contact_suspended",
            Self::NoConfirmedRecipient => "error.contact_no_confirmed_device",
            Self::RecipientNotCapable => "error.contact_not_capable",
            Self::TooLarge => "error.contact_too_large",
            Self::OfferLimit => "error.contact_offer_limit",
            Self::InboxFull => "error.contact_inbox_full",
            Self::HiddenNotAllowed => "error.contact_hidden",
            Self::HiddenNotSupported => "error.contact_hidden_not_supported",
            Self::FilesOnly => "error.contact_files_only",
            Self::Claimed => "error.contact_claimed",
            Self::Closed | Self::OfferNotFound => "error.contact_offer_over",
            Self::NotFinished => "error.contact_not_finished",
            Self::FileInvalid => "error.contact_file_invalid",
            Self::ContactNotFound => "error.contact_not_found",
            Self::SendInterrupted => "error.contact_interrupted",
            // The sentences the app already has for these two.
            Self::Network => "error.offline",
            Self::DeviceBlocked => "error.blocked",
            Self::InvalidCode => "error.contact_invalid_code",
            Self::Unexpected => "error.contact_unexpected",
        }
    }
}

/// A failure goes to the window as the key of its sentence (`error.contact_*`), like an `AppError`.
impl Serialize for ContactFailure {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.app_code())
    }
}

impl std::fmt::Display for ContactFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "contacts failed: {}", self.code())
    }
}

impl std::error::Error for ContactFailure {}

impl From<ContactFailure> for AppError {
    fn from(f: ContactFailure) -> Self {
        AppError::with(f.app_code(), serde_json::json!({ "reason": f.code() }))
    }
}

/// The contacts of the core, as the window uses them. Every call may fail with a
/// [`ContactFailure`]; the calls that create something at the relay (an exchange, an offer, an
/// acceptance) run to their end even if the window goes away.
///
/// Contract notes (as on Android and Apple):
/// * The recipient accepts every transfer: nothing is imported before [`accept`](Self::accept),
///   and a sender only ever reads "not accepted" ([`OfferState::NotAccepted`]), never whether it
///   was a refusal.
/// * Offers carry files, a message (title, text, link) or both. Hidden content goes by the two calls
///   that say it is hidden, never by an ordinary one ([`ContactFailure::HiddenNotAllowed`]), and only
///   to a contact who can read it ([`ContactFailure::HiddenNotSupported`]). A contact whose Tomi is
///   older receives files only ([`ContactFailure::FilesOnly`] for an offer with a message).
/// * [`available`](Self::available) is `false` on a relay without the feature, before a session
///   told, on the demo and on a PC that is in no space: hide the contacts then. The lists are empty
///   meanwhile and every other call fails with [`ContactFailure::Unavailable`].
#[async_trait]
pub trait ContactsCore: Send + Sync {
    /// Whether the relay offers contacts. Answers at once, no network.
    fn available(&self) -> bool;

    /// The contacts, ordered as the core gives them (a removed link is never listed). Empty while
    /// not available.
    async fn list(&self) -> Result<Vec<Contact>, ContactFailure>;

    /// The offers this device holds, newest first (waiting, being accepted, answered). Empty while
    /// not available.
    async fn requests(&self) -> Result<Vec<ContactRequest>, ContactFailure>;

    /// The offers this person sent, newest first, from any of their devices. Empty while not
    /// available.
    async fn outgoing_offers(&self) -> Result<Vec<OutgoingOffer>, ContactFailure>;

    /// The name this person presents in an exchange, `None` until one is set (an exchange does not
    /// start without it). Never the name of a device.
    async fn presented_name(&self) -> Result<Option<String>, ContactFailure>;

    /// Sets the name this person presents (1 to 64 characters, no control character).
    async fn set_presented_name(&self, name: &str) -> Result<(), ContactFailure>;

    /// Starts an exchange as the inviter: this PC shows a code (and, in person, a QR code) that the
    /// other person types or scans. A remote exchange shows no QR code. Ends any exchange that was
    /// still open here.
    async fn start_invite(&self, mode: VerificationLevel) -> Result<ExchangeView, ContactFailure>;

    /// Joins the exchange of the person who shows `code_or_link` (a typed code or a link). A link
    /// never starts anything by itself: call this when the user pressed "Add".
    /// [`ContactFailure::InvalidCode`] for a code or link that cannot be read (nothing consumed).
    /// Ends any exchange that was still open here.
    async fn join(
        &self,
        code_or_link: &str,
        mode: VerificationLevel,
    ) -> Result<ExchangeView, ContactFailure>;

    /// The exchange as it is now. No network. [`ContactFailure::Cancelled`] for an exchange that is
    /// not (or no longer) there.
    fn exchange_view(&self, id: &str) -> Result<ExchangeView, ContactFailure>;

    /// Waits until the codes can be compared. [`ContactFailure::Expired`] when the code ran out.
    async fn exchange_await_peer(&self, id: &str) -> Result<ExchangePrompt, ContactFailure>;

    /// The user compared the codes and confirmed. `petname` is what this person calls the contact
    /// (`None`: the name they present). `full_code_compared`: the user compared all 20 digits,
    /// required when [`ExchangePrompt::full_code_required`] ([`ContactFailure::FullCodeRequired`]
    /// otherwise, and the exchange stays usable). Nothing is sent but this side's confirmation: the
    /// link exists only when both confirmed ([`exchange_await_done`](Self::exchange_await_done)).
    async fn exchange_confirm(
        &self,
        id: &str,
        petname: Option<&str>,
        full_code_compared: bool,
    ) -> Result<(), ContactFailure>;

    /// Waits until the link is stored, and returns the contact.
    async fn exchange_await_done(&self, id: &str) -> Result<Contact, ContactFailure>;

    /// The user refused or left the screen. Closes the channel at the relay and wipes the session.
    /// Safe to call at any time, more than once, with an id that is not there.
    async fn exchange_cancel(&self, id: &str);

    /// One contact by its space ([`ContactFailure::ContactNotFound`]).
    async fn contact(&self, peer: &str) -> Result<Contact, ContactFailure>;

    /// The contacts last sent to, most recent first, at most `limit`.
    async fn recent(&self, limit: usize) -> Result<Vec<Contact>, ContactFailure>;

    /// Renames a contact (1 to 255 bytes, no control character). Shared with the other devices of
    /// this person.
    async fn rename(&self, peer: &str, petname: &str) -> Result<Contact, ContactFailure>;

    /// Marks or unmarks a favourite. Local only.
    async fn set_favourite(&self, peer: &str, favourite: bool) -> Result<Contact, ContactFailure>;

    /// Reads the device sets of the contacts that need it again (a "refresh" gesture).
    async fn refresh_all(&self) -> Result<(), ContactFailure>;

    /// Reads the device set of one contact again.
    async fn refresh_devices(&self, peer: &str) -> Result<Contact, ContactFailure>;

    /// Removes a contact: the link is closed at the relay, its pending offers withdrawn and its open
    /// requests closed. Needs the network.
    async fn remove(&self, peer: &str) -> Result<(), ContactFailure>;

    /// Removes a contact AND refuses every new exchange with it (a local flag). The flag is set
    /// first, so a block that cannot reach the relay fails with the contact still listed and
    /// [`Contact::blocked`] true: blocking again retries the removal at the relay.
    async fn block(&self, peer: &str) -> Result<(), ContactFailure>;

    /// Lifts the block: a new exchange is allowed again (the link itself is not restored).
    async fn unblock(&self, peer: &str) -> Result<(), ContactFailure>;

    /// Sends `files` and `message` to a contact (either may be empty, not both) and returns the id of
    /// the offer. The files are read before this returns; the recipient is asked once the upload is
    /// done. `keep_secs` is a suggestion the recipient may follow (1 second to 30 days): it never
    /// expires or erases their copy. Runs to its end even if the window goes away. After a network
    /// failure the offer stays [`OfferState::Uploading`] and goes on at the next sync. `secret`: the
    /// content is hidden and arrives hidden; a draft is not an item yet, so only the caller can tell
    /// the core. Call it so only after a confirmation that names the contact and an authentication.
    async fn send_offer(
        &self,
        peer: &str,
        files: Vec<OfferFile>,
        message: OfferMessage,
        keep_secs: Option<u64>,
        secret: bool,
    ) -> Result<String, ContactFailure>;

    /// Forwards an item of the feed to a contact: its title, text, link and files (same rules as
    /// [`send_offer`](Self::send_offer)). `hidden`: the item is hidden, and was confirmed as such; a
    /// hidden item forwarded without it is [`ContactFailure::HiddenNotAllowed`].
    async fn forward_item(
        &self,
        peer: &str,
        item_id: &str,
        hidden: bool,
    ) -> Result<String, ContactFailure>;

    /// Takes an offer back while the recipient has not accepted it ([`ContactFailure::Claimed`],
    /// [`ContactFailure::Closed`]).
    async fn withdraw(&self, offer_id: &str) -> Result<(), ContactFailure>;

    /// Clears a finished sent offer (accepted, not accepted, withdrawn, failed) from this device's
    /// list. Local only: nothing is sent to the relay or the recipient, whose copy is never touched.
    /// An offer still uploading or waiting for an answer is [`ContactFailure::NotFinished`]
    /// ([`OutgoingOffer::dismissable`] says in advance).
    async fn dismiss_offer(&self, offer_id: &str) -> Result<(), ContactFailure>;

    /// Reads the inbox and applies it (a "refresh" gesture or a wake). No file is downloaded. An
    /// unreachable relay is not an error (`offline`).
    async fn sync_inbox(&self) -> Result<InboxReport, ContactFailure>;

    /// Accepts a request: imports its files as an ordinary item of this person's space and returns
    /// the id of that item. `keep` applies the sender's suggested keep time as an expiry; without it
    /// the item never expires. Runs to its end even if the window goes away. After a network failure
    /// the request is pending again and nothing is left behind.
    async fn accept(&self, offer_id: &str, keep: bool) -> Result<String, ContactFailure>;

    /// Refuses a request: the sender reads "not accepted" and nothing else.
    async fn refuse(&self, offer_id: &str) -> Result<(), ContactFailure>;

    /// Forgets an answered request (accepted, refused, expired).
    async fn dismiss_request(&self, offer_id: &str) -> Result<(), ContactFailure>;

    /// Where an item came from, `None` for an item that came from no contact.
    /// Needs neither the relay nor the feature: an item accepted earlier keeps it. The feed already
    /// carries it ([`crate::model::Item::provenance`]).
    async fn item_provenance(&self, item_id: &str) -> Result<Option<Provenance>, ContactFailure>;
}

/// The contacts of a core that has none: the stand-in core of the demo and the test doubles. The
/// lists are empty and every other call fails with [`ContactFailure::Unavailable`].
pub struct NoContacts;

/// The one instance the default [`crate::core_api::TomiCore::contacts`] hands out.
pub static NO_CONTACTS: NoContacts = NoContacts;

#[async_trait]
impl ContactsCore for NoContacts {
    fn available(&self) -> bool {
        false
    }
    async fn list(&self) -> Result<Vec<Contact>, ContactFailure> {
        Ok(Vec::new())
    }
    async fn requests(&self) -> Result<Vec<ContactRequest>, ContactFailure> {
        Ok(Vec::new())
    }
    async fn outgoing_offers(&self) -> Result<Vec<OutgoingOffer>, ContactFailure> {
        Ok(Vec::new())
    }
    async fn presented_name(&self) -> Result<Option<String>, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn set_presented_name(&self, _name: &str) -> Result<(), ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn start_invite(&self, _mode: VerificationLevel) -> Result<ExchangeView, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn join(
        &self,
        _code_or_link: &str,
        _mode: VerificationLevel,
    ) -> Result<ExchangeView, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    fn exchange_view(&self, _id: &str) -> Result<ExchangeView, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn exchange_await_peer(&self, _id: &str) -> Result<ExchangePrompt, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn exchange_confirm(
        &self,
        _id: &str,
        _petname: Option<&str>,
        _full_code_compared: bool,
    ) -> Result<(), ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn exchange_await_done(&self, _id: &str) -> Result<Contact, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn exchange_cancel(&self, _id: &str) {}
    async fn contact(&self, _peer: &str) -> Result<Contact, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn recent(&self, _limit: usize) -> Result<Vec<Contact>, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn rename(&self, _peer: &str, _petname: &str) -> Result<Contact, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn set_favourite(
        &self,
        _peer: &str,
        _favourite: bool,
    ) -> Result<Contact, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn refresh_all(&self) -> Result<(), ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn refresh_devices(&self, _peer: &str) -> Result<Contact, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn remove(&self, _peer: &str) -> Result<(), ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn block(&self, _peer: &str) -> Result<(), ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn unblock(&self, _peer: &str) -> Result<(), ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn send_offer(
        &self,
        _peer: &str,
        _files: Vec<OfferFile>,
        _message: OfferMessage,
        _keep_secs: Option<u64>,
        _secret: bool,
    ) -> Result<String, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn forward_item(
        &self,
        _peer: &str,
        _item_id: &str,
        _hidden: bool,
    ) -> Result<String, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn withdraw(&self, _offer_id: &str) -> Result<(), ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn dismiss_offer(&self, _offer_id: &str) -> Result<(), ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn sync_inbox(&self) -> Result<InboxReport, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn accept(&self, _offer_id: &str, _keep: bool) -> Result<String, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn refuse(&self, _offer_id: &str) -> Result<(), ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn dismiss_request(&self, _offer_id: &str) -> Result<(), ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn item_provenance(&self, _item_id: &str) -> Result<Option<Provenance>, ContactFailure> {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn contact() -> Contact {
        Contact {
            peer_space_id: "11111111-1111-4111-8111-111111111111".into(),
            petname: "Lea Durand".into(),
            presented_name: "Lea D.".into(),
            state: ContactLinkState::Active,
            level: Some(VerificationLevel::InPerson),
            favourite: true,
            blocked: false,
            last_used: Some(1_700_000_000_000),
            safety_code: SafetyCode::new("4821 7390 1156 0942 6638"),
            devices: vec![ContactDevice {
                fingerprint: "A1B2 C3D4 E5F6 0718".into(),
                capable: true,
                confirmed: true,
            }],
            needs_verification: false,
            can_send: true,
            can_send_hidden: true,
        }
    }

    /// Whatever a name or a code is made of, none of it is in a `Debug`.
    #[test]
    fn debug_never_prints_a_name_a_code_or_a_file() {
        let secrets = [
            "Lea Durand",
            "Lea D.",
            "4821",
            "7390",
            "6638",
            "A1B2",
            "482 913",
            "devis-mars.pdf",
            "C:\\Users\\x\\devis-mars.pdf",
            "crayon-renard",
        ];
        let c = contact();
        let prompt = ExchangePrompt {
            verification_code: SecretText::new("482 913"),
            safety_code: c.safety_code.clone(),
            display_name: "Lea Durand".into(),
            level: VerificationLevel::Remote,
            reverify: true,
            full_code_required: true,
            peer_space_id: c.peer_space_id.clone(),
            peer_device_count: 2,
        };
        let view = ExchangeView {
            id: "x".into(),
            mode: VerificationLevel::InPerson,
            phase: ExchangePhase::AwaitPeer,
            code: Some(SecretText::new("4821-crayon-renard")),
            qr: crate::qr::encode("https://relay.example.org/l/contact#4821-crayon-renard"),
            expires_at: Some(1),
        };
        let request = ContactRequest {
            offer_id: "o".into(),
            from: Some(RequestSender {
                peer_space_id: c.peer_space_id.clone(),
                petname: "Lea Durand".into(),
                level: None,
            }),
            status: RequestStatus::Pending,
            received_at: 1,
            expires_at: 2,
            handled_elsewhere: false,
            reason: None,
            item_id: None,
            preview: Some(RequestPreview {
                message: OfferMessage {
                    title: Some("Lea Durand".into()),
                    text: Some("devis-mars.pdf".into()),
                    markdown: false,
                    url: None,
                },
                files: vec![RequestFile {
                    name: "devis-mars.pdf".into(),
                    size: 3,
                }],
                file_count: 1,
                total_bytes: 3,
                keep_suggestion_secs: Some(60),
                hidden: false,
                has_executable: false,
            }),
        };
        let offer = OutgoingOffer {
            offer_id: "o".into(),
            peer_space_id: c.peer_space_id.clone(),
            state: OfferState::Pending,
            created_at: 1,
            changed_at: 2,
            expires_at: 3,
            file_count: 1,
            total_bytes: 3,
            names: vec!["devis-mars.pdf".into()],
            sizes: vec![3],
            message: OfferMessage {
                title: Some("devis-mars.pdf".into()),
                text: Some("Lea Durand".into()),
                markdown: true,
                url: Some("https://example.org/crayon-renard".into()),
            },
            has_message: true,
            withdrawable: true,
            dismissable: false,
            hidden: false,
        };
        let provenance = Provenance {
            peer_space_id: c.peer_space_id.clone(),
            petname: "Lea Durand".into(),
            level: VerificationLevel::InPerson,
            accepted_at: 1,
        };
        let file = OfferFile {
            path: "C:\\Users\\x\\devis-mars.pdf".into(),
            name: "devis-mars.pdf".into(),
        };
        let all = [
            format!("{c:?}"),
            format!("{:?}", c.devices),
            format!("{:?}", c.safety_code),
            format!("{prompt:?}"),
            format!("{view:?}"),
            format!("{request:?}"),
            format!("{:?}", request.preview),
            format!("{:?}", request.from),
            format!("{offer:?}"),
            format!("{provenance:?}"),
            format!("{file:?}"),
            format!("{:?}", vec![file.clone()]),
            format!("{:?}", offer.message),
        ];
        for text in &all {
            for secret in secrets {
                assert!(!text.contains(secret), "{secret} in {text}");
            }
        }
        // The shape is still there, for a log that needs to know what it saw.
        assert!(all[0].contains("favourite: true"), "{}", all[0]);
        assert!(all[10] == "OfferFile(<redacted>)");
    }

    #[test]
    fn the_safety_code_leaves_as_its_groups_and_nothing_else() {
        for raw in [
            "4821 7390 1156 0942 6638",
            "4821-7390-1156-0942-6638",
            "4821\u{a0}7390\u{a0}1156\u{a0}0942\u{a0}6638",
            " 4821  7390 1156 0942 6638 ",
        ] {
            let code = SafetyCode::new(raw);
            assert_eq!(
                code.groups(),
                ["4821", "7390", "1156", "0942", "6638"],
                "{raw:?}"
            );
            assert_eq!(
                serde_json::to_string(&code).unwrap(),
                r#"["4821","7390","1156","0942","6638"]"#
            );
        }
    }

    #[test]
    fn a_contact_reaches_the_webview_in_camel_case_with_no_key() {
        let json = serde_json::to_value(contact()).unwrap();
        let obj = json.as_object().unwrap();
        for key in [
            "peerSpaceId",
            "petname",
            "presentedName",
            "state",
            "level",
            "favourite",
            "blocked",
            "lastUsed",
            "safetyCode",
            "devices",
            "needsVerification",
            "canSend",
        ] {
            assert!(obj.contains_key(key), "{key}");
        }
        assert_eq!(obj["state"], "active");
        assert_eq!(obj["level"], "inPerson");
        let device = json["devices"][0].as_object().unwrap();
        let mut keys: Vec<_> = device.keys().map(String::as_str).collect();
        keys.sort_unstable();
        // A fingerprint to show, never a key.
        assert_eq!(keys, ["capable", "confirmed", "fingerprint"]);
    }

    #[test]
    fn the_exchange_serialises_its_secrets_only_where_the_screen_shows_them() {
        let view = ExchangeView {
            id: "x".into(),
            mode: VerificationLevel::InPerson,
            phase: ExchangePhase::AwaitPeer,
            code: Some(SecretText::new("4821-crayon-renard")),
            qr: crate::qr::encode("https://relay.example.org/l/contact#4821-crayon-renard"),
            expires_at: Some(1),
        };
        let json = serde_json::to_value(&view).unwrap();
        assert_eq!(json["code"], "4821-crayon-renard");
        assert_eq!(json["phase"], "awaitPeer");
        assert!(json["qr"]["path"].as_str().is_some_and(|p| !p.is_empty()));
        // The link the QR code carries is not a field: it is baked into the drawing.
        assert!(json.get("link").is_none());
        assert!(!json.to_string().contains("https://"));
    }

    #[test]
    fn every_failure_has_a_distinct_name_and_a_sentence_the_app_has() {
        let mut names = HashSet::new();
        for f in ContactFailure::ALL {
            assert!(names.insert(f.code()), "{f:?}");
            assert!(f.app_code().starts_with("error."), "{f:?}");
            // The message of an error never carries more than the name of the failure.
            assert_eq!(f.to_string(), format!("contacts failed: {}", f.code()));
        }
        // The match of `code` is exhaustive: a new failure breaks the build there, and the list
        // above must grow with it.
        assert_eq!(names.len(), ContactFailure::ALL.len());
    }

    #[test]
    fn the_sentences_of_the_failures_exist_in_every_language() {
        // Every `error.contact_*` the failures can produce is in the English dictionary and in
        // the 14 others: `npm run check` types the dictionaries by the English one, this checks
        // that the Rust side asks for keys that exist.
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../src/lib/i18n");
        let mut locales = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(lang) = name.strip_suffix(".ts").filter(|l| *l != "index") {
                locales.push((
                    lang.to_owned(),
                    std::fs::read_to_string(entry.path()).unwrap(),
                ));
            }
        }
        assert_eq!(
            locales.len(),
            15,
            "{:?}",
            locales.iter().map(|l| &l.0).collect::<Vec<_>>()
        );
        for f in ContactFailure::ALL {
            let key = format!("\"{}\"", f.app_code());
            for (lang, text) in &locales {
                assert!(text.contains(&key), "{key} is missing in {lang}.ts");
            }
        }
    }

    #[test]
    fn the_sentence_of_a_request_another_device_accepts_exists_in_every_language() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../src/lib/i18n");
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".ts") && name != "index.ts" {
                let text = std::fs::read_to_string(entry.path()).unwrap();
                assert!(text.contains("\"error.request_claimed\""), "{name}");
            }
        }
    }

    #[test]
    fn the_failures_the_sender_must_not_tell_apart_read_the_same() {
        let same = |a: ContactFailure, b: ContactFailure| assert_eq!(a.app_code(), b.app_code());
        // Refused, ended, removed, blocked, unknown: one answer (`contacts-v1.md` §7.5).
        same(ContactFailure::NotAccepted, ContactFailure::OfferExpired);
        same(ContactFailure::ExchangeBusy, ContactFailure::ChannelLimit);
        same(ContactFailure::Closed, ContactFailure::OfferNotFound);
    }

    #[test]
    fn a_failure_becomes_an_error_of_the_app_with_its_name_and_nothing_else() {
        let e = AppError::from(ContactFailure::Claimed);
        assert_eq!(e.code, "error.contact_claimed");
        assert_eq!(e.params, serde_json::json!({ "reason": "claimed" }));
        // The two failures the app already had a sentence for keep it.
        assert_eq!(
            AppError::from(ContactFailure::Network).code,
            "error.offline"
        );
        assert_eq!(
            AppError::from(ContactFailure::DeviceBlocked).code,
            "error.blocked"
        );
    }

    #[tokio::test]
    async fn a_core_without_contacts_hides_them_and_refuses_everything() {
        let c: &dyn ContactsCore = &NO_CONTACTS;
        assert!(!c.available());
        assert!(c.list().await.unwrap().is_empty());
        assert!(c.requests().await.unwrap().is_empty());
        assert!(c.outgoing_offers().await.unwrap().is_empty());
        assert_eq!(c.item_provenance("x").await, Ok(None));
        fn refused<T: std::fmt::Debug>(r: Result<T, ContactFailure>) {
            assert_eq!(r.unwrap_err(), ContactFailure::Unavailable);
        }
        refused(c.presented_name().await);
        refused(c.set_presented_name("Lea").await);
        refused(c.start_invite(VerificationLevel::InPerson).await);
        refused(c.join("x", VerificationLevel::Remote).await);
        refused(c.sync_inbox().await);
        refused(c.accept("o", true).await);
        refused(c.forward_item("p", "i", false).await);
        refused(
            c.send_offer("p", Vec::new(), OfferMessage::default(), None, false)
                .await,
        );
        refused(c.contact("p").await);
        refused(c.exchange_view("x"));
        // Cancelling what is not there is fine.
        c.exchange_cancel("x").await;
    }

    #[test]
    fn a_pasted_copy_of_a_hidden_file_goes_in_a_hidden_offer_only() {
        let dir = tempfile::tempdir().unwrap();
        let registry = PathRegistry::new(dir.path());
        let ordinary = ingest::stage_bytes(&registry, "capture.png", b"png", false).unwrap();
        let hidden = ingest::stage_bytes(&registry, "code.png", b"png", true).unwrap();
        assert_eq!(
            offer_files(&registry, std::slice::from_ref(&ordinary), false)
                .unwrap()
                .len(),
            1
        );
        let both = [ordinary, hidden.clone()];
        let e = offer_files(&registry, &both, false).unwrap_err();
        assert_eq!(e.code, "error.contact_hidden");
        assert_eq!(offer_files(&registry, &both, true).unwrap().len(), 2);
        // Nothing is deleted by the refusal: the draft can still go to the person's own devices.
        assert!(Path::new(hidden.path.as_deref().unwrap()).is_file());
    }

    #[test]
    fn the_files_of_an_offer_are_the_ones_the_app_vouches_for() {
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        let registry = PathRegistry::new(&staging);
        let known = dir.path().join("devis-mars.pdf");
        std::fs::write(&known, b"pdf").unwrap();
        let stranger = dir.path().join("secrets.txt");
        std::fs::write(&stranger, b"nope").unwrap();
        assert!(registry.register_user_file(&known));

        let declared = |p: &Path| Attachment {
            slot: None,
            thumbnail: None,
            name: "lie.exe".into(),
            mime: "application/x-msdownload".into(),
            size: 99,
            path: Some(p.to_string_lossy().into_owned()),
            available: true,
        };

        // The name and the size come from the disk, not from the window.
        let files = offer_files(&registry, &[declared(&known)], false).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "devis-mars.pdf");
        assert_eq!(Path::new(&files[0].path), known.as_path());

        // A path the app never vouched for, however real, is refused.
        let e = offer_files(&registry, &[declared(&stranger)], false).unwrap_err();
        assert_eq!(e.code, "error.contact_file_invalid");
        // All or nothing: one file that cannot go keeps the others from going.
        let e =
            offer_files(&registry, &[declared(&known), declared(&stranger)], false).unwrap_err();
        assert_eq!(e.code, "error.contact_file_invalid");
        // The core's own store is never in the registry.
        let store = dir.path().join("store");
        std::fs::create_dir_all(&store).unwrap();
        let sealed = store.join("blob");
        std::fs::write(&sealed, b"sealed").unwrap();
        assert!(offer_files(&registry, &[declared(&sealed)], false).is_err());
        // No path at all, none vouched through `..`.
        let mut bare = declared(&known);
        bare.path = None;
        assert!(offer_files(&registry, &[bare], false).is_err());
        let sneaky = staging.join("..").join("secrets.txt");
        assert!(offer_files(&registry, &[declared(&sneaky)], false).is_err());
    }

    #[test]
    fn a_file_that_cannot_be_read_is_invalid_and_one_that_is_too_large_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        let registry = PathRegistry::new(&staging);
        let gone = dir.path().join("gone.pdf");
        std::fs::write(&gone, b"pdf").unwrap();
        assert!(registry.register_user_file(&gone));
        let declared = |p: &Path| Attachment {
            slot: None,
            thumbnail: None,
            name: "x".into(),
            mime: String::new(),
            size: 0,
            path: Some(p.to_string_lossy().into_owned()),
            available: true,
        };
        // Vouched for, then moved away before the send: unreadable, not "too large".
        let kept = dir.path().join("kept.pdf");
        std::fs::write(&kept, b"pdf").unwrap();
        assert!(registry.register_user_file(&kept));
        std::fs::remove_file(&gone).unwrap();
        let e = offer_files(&registry, &[declared(&kept), declared(&gone)], false).unwrap_err();
        assert_eq!(e.code, "error.contact_file_invalid");
        // A directory is not a file either.
        let folder = dir.path().join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        let e = offer_files(&registry, &[declared(&folder)], false).unwrap_err();
        assert_eq!(e.code, "error.contact_file_invalid");
        // The one left alone goes.
        assert_eq!(
            offer_files(&registry, &[declared(&kept)], false)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn an_offer_may_have_no_file_and_has_at_most_thirty_two() {
        assert_eq!(MAX_OFFER_FILES, 32);
        let dir = tempfile::tempdir().unwrap();
        let registry = PathRegistry::new(dir.path());
        // A message alone: no file is fine here (the command checks that something is sent).
        assert!(offer_files(&registry, &[], false).unwrap().is_empty());
        let many: Vec<Attachment> = (0..=MAX_OFFER_FILES)
            .map(|i| Attachment {
                slot: None,
                thumbnail: None,
                name: format!("f{i}"),
                mime: String::new(),
                size: 0,
                path: Some(format!("f{i}")),
                available: true,
            })
            .collect();
        let e = offer_files(&registry, &many, false).unwrap_err();
        assert_eq!(e.code, "error.contact_too_large");
    }

    fn draft(
        title: Option<&str>,
        text: Option<crate::draft::TextInput>,
        url: Option<&str>,
        format: Option<crate::model::SourceFormat>,
    ) -> crate::draft::DraftInput {
        crate::draft::DraftInput {
            title: title.map(str::to_owned),
            url: url.map(str::to_owned),
            text,
            attachments: Vec::new(),
            secret: false,
            expiry: crate::expiry::ExpiryChoice::Never,
            source_format: format,
        }
    }

    fn text(plain: &str, html: Option<&str>, markdown: Option<&str>) -> crate::draft::TextInput {
        crate::draft::TextInput {
            plain: plain.into(),
            html: html.map(str::to_owned),
            markdown: markdown.map(str::to_owned),
        }
    }

    #[test]
    fn the_message_of_a_draft_is_trimmed_never_html_and_markdown_only_when_said() {
        use crate::model::SourceFormat;
        // Title and link trimmed, blank parts left out.
        let m = offer_message(&draft(
            Some("  Devis  "),
            Some(text("  ", None, None)),
            Some(" https://example.org/devis "),
            None,
        ))
        .unwrap();
        assert_eq!(m.title.as_deref(), Some("Devis"));
        assert_eq!(m.url.as_deref(), Some("https://example.org/devis"));
        assert!(m.text.is_none() && !m.markdown);
        // An HTML flavour never goes: its plain text does, as plain text.
        let m = offer_message(&draft(
            None,
            Some(text("Bonjour", Some("<b>Bonjour</b>"), None)),
            None,
            Some(SourceFormat::Html),
        ))
        .unwrap();
        assert_eq!(m.text.as_deref(), Some("Bonjour"));
        assert!(!m.markdown);
        // Markdown when the composer says so.
        let m = offer_message(&draft(
            None,
            Some(text("# Titre", None, Some("# Titre"))),
            None,
            Some(SourceFormat::Markdown),
        ))
        .unwrap();
        assert_eq!(m.text.as_deref(), Some("# Titre"));
        assert!(m.markdown);
        let m = offer_message(&draft(
            None,
            Some(text("# Titre", None, None)),
            None,
            Some(SourceFormat::Markdown),
        ))
        .unwrap();
        assert!(m.markdown);
        // Nothing at all is an empty message.
        assert!(offer_message(&draft(None, None, None, None))
            .unwrap()
            .is_empty());
        // A link that is not one is refused, as for the person's own devices.
        assert_eq!(
            offer_message(&draft(None, None, Some("javascript:alert(1)"), None))
                .unwrap_err()
                .code,
            "error.invalid_url"
        );
    }

    #[test]
    fn a_message_has_the_limit_of_an_item_and_none_per_part() {
        let text = |len: usize, markdown: bool| OfferMessage {
            title: Some("t".repeat(4_096)),
            text: Some("x".repeat(len)),
            markdown,
            url: Some(format!("https://e.org/{}", "u".repeat(8_000))),
        };
        // Far over the old limits of a contact (title 512, text 10 240, link 2 048 bytes): it goes.
        assert!(text(500_000, false).fits_payload());
        // Over the 1 MiB of an item: it does not.
        assert!(!text(crate::limits::MAX_PAYLOAD_BYTES, false).fits_payload());
        // A Markdown text goes twice (its source and its plain text).
        assert!(text(400_000, true).fits_payload());
        assert!(!text(600_000, true).fits_payload());
    }

    /// The source files of the app, for the tests that read the code (`src-tauri/src`).
    fn sources() -> Vec<(String, String)> {
        fn walk(dir: &Path, out: &mut Vec<(String, String)>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let rel = path
                        .strip_prefix(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/");
                    out.push((rel, std::fs::read_to_string(&path).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(
            Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src")),
            &mut out,
        );
        out
    }

    /// The code of a file, without its `#[cfg(test)]` module and without comments.
    fn code_of(text: &str) -> String {
        let end = text
            .find("#[cfg(test)]\nmod tests")
            .or_else(|| text.find("#[cfg(test)]\r\nmod tests"));
        text[..end.unwrap_or(text.len())]
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn only_the_adapter_names_the_contacts_of_the_core() {
        // What the engine calls its contacts: the views, the exchange, and the calls that make or
        // answer an offer. Only `real_core/contacts.rs` may name them (and the tests).
        let names = [
            // (Not `AddContactView`, the window's own view of the add flow.)
            "(^|[^A-Za-z])ContactView",
            "ContactExchange",
            "ContactConfirm",
            "ContactDeviceView",
            "OfferDraft",
            "OutgoingOfferView",
            "RequestView",
            "ContactError",
            "ContactPrompt",
            "ItemProvenance",
            "tomi_core::contacts",
            // The calls of the engine, as a method of an engine (our own trait has other names).
            "[.]list_contacts[(]",
            "[.]start_contact_invite[(]",
            "[.]join_contact[(]",
            "[.]send_item_to_contact[(]",
            "[.]send_hidden_offer[(]",
            "[.]send_hidden_item_to_contact[(]",
            "[.]accept_offer[(]",
            "[.]refuse_offer[(]",
            "[.]block_contact[(]",
            "[.]unblock_contact[(]",
            "[.]remove_contact[(]",
            "[.]refresh_contact_devices[(]",
            "[.]withdraw_offer[(]",
            "[.]dismiss_outgoing_offer[(]",
            "[.]list_outgoing_offers[(]",
            "[.]list_requests[(]",
        ];
        let re = regex::Regex::new(&names.join("|")).unwrap();
        for (file, text) in sources() {
            if file == "real_core/contacts.rs" {
                continue;
            }
            let code = code_of(&text);
            if let Some(m) = re.find(&code) {
                panic!("{} in {file}", m.as_str());
            }
            assert!(
                file != "contacts.rs" || !code.contains("tomi_core"),
                "the model names no type of the core"
            );
        }
    }

    #[test]
    fn every_command_of_the_contacts_is_registered_and_called_by_the_page() {
        let lib = include_str!("lib.rs");
        let api = include_str!("../../src/lib/api.ts");
        let commands = include_str!("commands.rs");
        let registered: Vec<&str> = lib
            .lines()
            .filter_map(|l| l.trim().strip_prefix("commands::contacts_"))
            .map(|l| l.trim_end_matches(','))
            .collect();
        assert_eq!(registered.len(), 51, "{registered:?}");
        for name in registered {
            let command = format!("contacts_{name}");
            assert!(
                commands.contains(&format!("pub async fn {command}(")),
                "{command} is registered and not written"
            );
            assert!(
                api.contains(&format!("\"{command}\"")),
                "{command} is not called by api.ts"
            );
        }
        // The event the bridge sends is the one the page listens to.
        assert!(include_str!("events.rs").contains("emit(\"contacts-changed\""));
        assert!(api.contains("listen(\"contacts-changed\""));
    }

    #[test]
    fn a_code_of_the_contacts_goes_to_the_big_window_only_and_no_contact_carries_one() {
        let commands = include_str!("commands.rs");
        let heading = "// ---------------------------------------------------------------- ";
        let start = commands.find(&format!("{heading}contacts")).unwrap();
        let end = commands[start + heading.len()..].find(heading).unwrap() + start + heading.len();
        let section = &commands[start..end];
        // One function per command, up to the next one.
        let body = |name: &str| -> &str {
            let from = section.find(&format!("pub async fn {name}(")).unwrap();
            let rest = &section[from + 1..];
            let to = rest.find("#[tauri::command]").unwrap_or(rest.len());
            &rest[..to]
        };
        // What shows a code (the safety code, the exchange: the code, the QR code, the 6 digits).
        for name in [
            "contacts_safety_code",
            "contacts_start_invite",
            "contacts_join",
            "contacts_exchange_view",
            "contacts_exchange_await_peer",
        ] {
            let text = body(name);
            assert!(
                text.contains("history_only(&window)"),
                "{name} answers the popover"
            );
        }
        // The whole of "Add a contact" is for the big window: its view holds every code.
        let add: Vec<&str> = section
            .lines()
            .filter_map(|l| l.strip_prefix("pub async fn contacts_add_"))
            .filter_map(|l| l.split('(').next())
            .collect();
        assert_eq!(add.len(), 14, "{add:?}");
        for name in add {
            let name = format!("contacts_add_{name}");
            assert!(
                body(&name).contains("history_only(&window)"),
                "{name} answers the popover"
            );
        }
        // What a request holds (who asks, the names of the files) is content: the Requests screen and its
        // answers are for the big window too. The popover has a count, nothing else.
        for name in [
            "contacts_requests_view",
            "contacts_requests_seen",
            "contacts_request_accept",
            "contacts_request_refuse",
            "contacts_request_block",
            "contacts_request_dismiss",
        ] {
            assert!(
                body(name).contains("history_only(&window)"),
                "{name} answers the popover"
            );
        }
        assert!(
            !body("contacts_pending_count").contains("WebviewWindow"),
            "a count has no window to ask"
        );
        assert!(body("contacts_pending_count").contains("pending_count"));
        // The old commands that returned a request, or answered one, with no rule of the screen, are gone.
        for gone in [
            "contacts_requests(",
            "contacts_accept(",
            "contacts_refuse(",
            "contacts_dismiss_request(",
            // A contact's devices are not this person's business: nothing confirms one any more.
            "contacts_confirm_device(",
        ] {
            assert!(!section.contains(&format!("pub async fn {gone}")), "{gone}");
        }
        // Every command that hands a contact to a window strips its safety code first.
        for name in [
            "contacts_list",
            "contacts_recent",
            "contacts_get",
            "contacts_rename",
            "contacts_set_favourite",
            "contacts_refresh_devices",
            "contacts_exchange_await_done",
        ] {
            assert!(
                body(name).contains("without_code"),
                "{name} sends a safety code"
            );
        }
        // The list and the page are built from views that have no code at all.
        for name in ["contacts_list_view", "contacts_sheet"] {
            assert!(!body(name).contains("safety_code"), "{name}");
        }
        // The one command that reads a code protects the window against capture first.
        assert!(body("contacts_safety_code").contains("set_content_protected(true)"));
    }

    #[test]
    fn the_contacts_never_print_or_log_anything() {
        for (file, text) in sources() {
            if file != "contacts.rs" && file != "real_core/contacts.rs" && file != "add_contact.rs"
            {
                continue;
            }
            let code = code_of(&text);
            // The flow holds the codes: nothing of it is formatted either (the manual `Debug` of its state
            // prints the shape only).
            if file == "add_contact.rs" {
                for fmt in ["{:?}", "{e:?}", "{s:?}", "{state:?}", "format!("] {
                    assert!(!code.contains(fmt), "{fmt} in {file}");
                }
            }
            for call in [
                "println!",
                "eprintln!",
                "print!",
                "eprint!",
                "dbg!",
                "log::",
                "tracing::",
                "write_all",
            ] {
                assert!(!code.contains(call), "{call} in {file}");
            }
        }
        // Nor do the commands that carry them: the only `eprintln!` of the file is not about contacts.
        let commands = sources()
            .into_iter()
            .find(|(f, _)| f == "commands.rs")
            .unwrap()
            .1;
        let heading = "// ---------------------------------------------------------------- ";
        let start = commands.find(&format!("{heading}contacts")).unwrap();
        let end = commands[start + heading.len()..].find(heading).unwrap() + start + heading.len();
        let section = code_of(&commands[start..end]);
        assert!(
            section.contains("contacts_send_item"),
            "the section is the right one"
        );
        for call in ["println!", "eprintln!", "dbg!", "{:?}", "{e:?}"] {
            assert!(!section.contains(call), "{call} in the contacts commands");
        }
    }
}
