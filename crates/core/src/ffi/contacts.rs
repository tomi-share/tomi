//! The contacts surface of the bindings (`spec/contacts-v1.md`, `docs/contacts-direct-sharing.md`):
//! the exchange of two people, their contacts, and the files they send each other.
//!
//! Everything runs in the core, over the relay, like the pairing flow of [`super`]: the keys, the
//! codes and the sealed offers never cross this boundary. The app gets handles and what it has to
//! show. Every method **blocks** (SQLite, network): call it off the main thread.
//!
//! | what | entry point |
//! |------|-------------|
//! | does the relay offer contacts? | [`RustTomiCore::contacts_available`] |
//! | the name this person presents | [`RustTomiCore::presented_name`], [`RustTomiCore::set_presented_name`] |
//! | the exchange (invite or join) | [`RustTomiCore::start_contact_invite`] / [`RustTomiCore::join_contact`] -> [`FfiContactExchange`] |
//! | the contacts | [`RustTomiCore::list_contacts`], [`RustTomiCore::contact`], [`RustTomiCore::rename_contact`]... |
//! | send files | [`RustTomiCore::send_offer`], [`RustTomiCore::send_item_to_contact`], [`RustTomiCore::withdraw_offer`] |
//! | receive files | [`RustTomiCore::sync_inbox`], [`RustTomiCore::list_requests`], [`RustTomiCore::accept_offer`], [`RustTomiCore::refuse_offer`] |
//! | where an item came from | [`RustTomiCore::item_provenance`] |
//!
//! ```text
//! A: start_contact_invite(mode) -> show code() and link() (QR, in person only) -> wait_for_peer
//!      -> show prompt: sas + safety_code + display_name -> [user compares] confirm -> wait_done
//! B: join_contact(code or link, mode) -> wait_for_peer -> same prompt -> confirm -> wait_done
//!                                                                [user: "Cancel": cancel]
//! ```
//!
//! ## Errors
//!
//! No error variant is new. Every contacts failure is a [`TomiError::Crypto`] whose `code` is the
//! stable string of [`ContactError::code`](crate::error::ContactError::code) (`contacts_unavailable`,
//! `not_accepted`, `offer_limit`, `secret_not_allowed`...); the failures of the network, the storage
//! and the relay keep their variants, as everywhere else.
//!
//! ## What the apps cannot do
//!
//! * **Send a hidden item by an ordinary send.** The core refuses a hidden item of the space
//!   (`secret_not_allowed`, `send_item_to_contact`) whatever the app says, and a new draft the app says is
//!   hidden ([`FfiOfferDraft::secret`]). A draft is not an item yet: if the app does not say it, the core
//!   cannot know. Hidden content goes by `send_hidden_offer` and `send_hidden_item_to_contact`
//!   (`contacts-v1.md` §7.6), after a confirmation that names the contact and an authentication: the core
//!   cannot check these two.
//! * **Read a contact's key, or a code that is not shown.** In a remote exchange `code()` is read
//!   aloud and `link()` / `qr()` are `None`.
//! * **Use contacts on the demo core**: every call answers `contacts_unavailable`, with no data.
//!
//! ## Secrets
//!
//! The code, the link, the verification code (SAS) and the safety code are shown, never logged: the
//! `Debug` of the records that carry them is redacted, and so is the one of every record that holds a
//! name (a contact's, a file's), since a name is content (golden rule 3). The Kotlin and Swift
//! records generated from them print every field in `toString()` / `description`: the adapters must
//! not print or log them.

use std::sync::Arc;

use zeroize::Zeroizing;

use super::{remaining_ms, FfiResult, RustTomiCore};
use crate::contacts::{ItemProvenance, OfferMessage, OfferState, VerificationLevel};
use crate::item::Thumbnail;
use crate::pairing::contact::ContactPrompt;
use crate::runtime::{
    ContactConfirm, ContactDeviceView, ContactExchange, ContactState, ContactView, DraftAttachment,
    Engine, ExchangePhase, InboxReport, OfferDraft, OutgoingOfferView, RequestContact,
    RequestPreview, RequestStatus, RequestView,
};

// ---------------------------------------------------------------------------
// Enums
// ---------------------------------------------------------------------------

/// State of a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ContactStateKind {
    /// Files can be sent to this contact.
    Active,
    /// Nothing is sent to or accepted from this contact until a new exchange (or a newer device
    /// set of theirs) cures it.
    Suspended,
    /// Removed by the user. [`RustTomiCore::list_contacts`] does not return it.
    Removed,
}

/// How a link was verified: face to face, or by a live call. A link takes the weaker of the two
/// people's declarations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum VerificationLevelKind {
    InPerson,
    Remote,
}

/// Where an exchange is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ExchangePhaseKind {
    /// The code is shown (or the channel claimed); the other person has not said hello yet.
    AwaitPeer,
    /// The codes can be compared ([`FfiContactExchange::prompt`]).
    Verify,
    /// This side confirmed; waiting for the other person.
    AwaitConfirmation,
    /// Both confirmed: the link is being registered and stored.
    Completing,
    /// The contact is linked ([`FfiContactExchange::wait_done`]).
    Done,
    /// Cancelled, here or by the other person, or the code ran out.
    Cancelled,
    /// Failed (wrong code, a refusal of the relay...). Read the error of the call that failed.
    Failed,
}

/// Where a received request stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum RequestStatusKind {
    /// Waiting for the user.
    Pending,
    /// The user accepted it and this device is importing the files.
    Accepting,
    /// Accepted: the files are an ordinary item ([`FfiRequest::item_id`]).
    Accepted,
    /// Refused by the user.
    Refused,
    /// Refused by this device without asking ([`FfiRequest::reason`] says why).
    Rejected,
    /// The offer reached its 7 days, or the relay dropped it, before it was answered.
    Expired,
}

/// Status of an offer this person sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum OfferStateKind {
    /// The files are being uploaded; the recipient is not asked yet.
    Uploading,
    /// The recipient was asked and has not answered.
    Pending,
    Accepted,
    /// The recipient did not accept (refused, or the offer ended): one answer for all, so that the
    /// sender never learns which.
    NotAccepted,
    Withdrawn,
    Failed,
}

// ---------------------------------------------------------------------------
// Records
// ---------------------------------------------------------------------------

/// A device of a contact, as the link trusts it.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiContactDevice {
    /// The device key, what [`RustTomiCore::confirm_contact_device`] takes (32 bytes). Not for
    /// display: show `fingerprint`.
    pub ed25519: Vec<u8>,
    /// Short name of the device: four groups of four hexadecimal digits.
    pub fingerprint: String,
    pub contact_capable: bool,
    /// The user (or the exchange) vouched for it. An unconfirmed one is "a new device of ...".
    pub confirmed: bool,
}

impl std::fmt::Debug for FfiContactDevice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FfiContactDevice")
            .field("fingerprint", &self.fingerprint)
            .field("contact_capable", &self.contact_capable)
            .field("confirmed", &self.confirmed)
            .finish_non_exhaustive()
    }
}

/// A contact, for a list or a sheet.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiContact {
    /// The other person's space: the identifier every contact call names a contact by.
    pub peer_space_id: String,
    /// What this person calls the contact.
    pub petname: String,
    /// What the contact presented itself as, sanitised for a screen.
    pub presented_name: String,
    pub state: ContactStateKind,
    /// How the link was verified last; null for a link that carries no level.
    pub level: Option<VerificationLevelKind>,
    pub favourite: bool,
    /// Local only: a new exchange with this contact is refused.
    pub blocked: bool,
    pub generation: u32,
    /// Local only: when this device last sent to the contact (ms); null if never.
    pub last_used_ms: Option<i64>,
    /// The 20 digits of the two pins in five groups of four, compared by the two people.
    pub safety_code: String,
    /// The devices the link trusts; empty while it is suspended.
    pub devices: Vec<FfiContactDevice>,
    /// The link shows "needs verification": show it and offer a new exchange.
    pub needs_verification: bool,
    /// Files can be sent right now: active, with a confirmed contact-capable device.
    pub can_send: bool,
    /// Hidden content can be sent too (`send_hidden_offer`): one of their devices reads it. Additive.
    #[uniffi(default = false)]
    pub can_send_hidden: bool,
}

// A name is content (golden rule 3), and the safety code is not for a log.
impl std::fmt::Debug for FfiContact {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FfiContact")
            .field("peer_space_id", &self.peer_space_id)
            .field("state", &self.state)
            .field("level", &self.level)
            .field("favourite", &self.favourite)
            .field("blocked", &self.blocked)
            .field("generation", &self.generation)
            .field("devices", &self.devices.len())
            .field("needs_verification", &self.needs_verification)
            .finish_non_exhaustive()
    }
}

/// What the user compares and decides on, from the moment the other person said hello.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiContactPrompt {
    /// The verification code in two groups of three digits (`"482 913"`). **Secret**: show it,
    /// never log it, never ask the user to type it.
    pub sas: String,
    /// The 20 digits of the two pins in five groups of four. In a remote re-verification
    /// (`full_code_required`) the whole code is read aloud and compared.
    pub safety_code: String,
    /// The name the other person presents, sanitised for a screen. **Not verified by anything**: it
    /// is what they claim, to be checked with the person.
    pub display_name: String,
    /// The level the link will have if confirmed: the weaker of the two declared modes.
    pub level: VerificationLevelKind,
    /// One side re-verifies an existing link (suspended, or a new anchor).
    pub reverify: bool,
    /// A remote re-verification: confirm with `full_code_compared` set, after comparing all 20
    /// digits; otherwise `confirm` fails with `full_code_required`.
    pub full_code_required: bool,
    /// The other person's space.
    pub peer_space_id: String,
    /// Devices of theirs that their first statement lists.
    pub peer_device_count: u32,
}

impl std::fmt::Debug for FfiContactPrompt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FfiContactPrompt")
            .field("sas", &"<redacted>")
            .field("safety_code", &"<redacted>")
            .field("display_name", &"<redacted>")
            .field("level", &self.level)
            .field("reverify", &self.reverify)
            .field("full_code_required", &self.full_code_required)
            .field("peer_space_id", &self.peer_space_id)
            .field("peer_device_count", &self.peer_device_count)
            .finish()
    }
}

/// What the user decides at the end of the comparison.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiContactConfirm {
    /// What this person calls the contact (1 to 255 bytes, no control character); the name the
    /// contact presented, when null.
    #[uniffi(default = None)]
    pub petname: Option<String>,
    /// The user compared the **full** safety code with the other person. Required when
    /// [`FfiContactPrompt::full_code_required`], ignored otherwise.
    #[uniffi(default = false)]
    pub full_code_compared: bool,
}

impl std::fmt::Debug for FfiContactConfirm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FfiContactConfirm")
            .field("has_petname", &self.petname.is_some())
            .field("full_code_compared", &self.full_code_compared)
            .finish()
    }
}

/// A file to send: where the app staged it, and the name it will show.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOfferFile {
    /// File staged by the app, read before `send_offer` returns. Never a path into the `files/`
    /// tree of the core (refused with `secret_not_allowed`: the decrypted copies of hidden items
    /// live there).
    pub path: String,
    /// The name the recipient sees; the core sanitises it.
    pub name: String,
}

impl std::fmt::Debug for FfiOfferFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FfiOfferFile").finish_non_exhaustive()
    }
}

/// What the user chose to send to a contact. One that is said to be hidden (`secret`) is refused by
/// `send_offer`; `send_hidden_offer` takes nothing else.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOfferDraft {
    /// 0 to 32 files (the apps send at most 20); none only with a title, a text or a link.
    pub files: Vec<FfiOfferFile>,
    /// The content is hidden ("Hide content", a copy marked as sensitive...): `send_offer` refuses the
    /// draft with `secret_not_allowed`. A new draft is not an item yet, so only the app can tell:
    /// there is **no default**, every caller has to say it.
    pub secret: bool,
    /// The suggestion to keep the files, in seconds (1 to 2 592 000). Only a suggestion the
    /// recipient may follow: it never expires or erases their copy.
    #[uniffi(default = None)]
    pub keep_secs: Option<u64>,
    /// The title (at most 512 bytes). Additive: a caller built before it sends files only.
    #[uniffi(default = None)]
    pub title: Option<String>,
    /// The text (at most 10 240 bytes), plain or Markdown (`markdown`). Never HTML.
    #[uniffi(default = None)]
    pub text: Option<String>,
    #[uniffi(default = false)]
    pub markdown: bool,
    /// An `http` or `https` link.
    #[uniffi(default = None)]
    pub url: Option<String>,
}

// The message is content (golden rule 3).
impl std::fmt::Debug for FfiOfferDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FfiOfferDraft")
            .field("files", &self.files.len())
            .field("secret", &self.secret)
            .field("keep_secs", &self.keep_secs)
            .field("has_title", &self.title.is_some())
            .field("has_text", &self.text.is_some())
            .field("has_url", &self.url.is_some())
            .finish()
    }
}

/// Implemented by the app: the thumbnail of an image a contact sent, made from its decrypted bytes
/// when the offer is accepted, the way the app makes those of the files it sends. `mime` comes from
/// the name of the file. `null`: no thumbnail. Called on the thread of the acceptance.
#[uniffi::export(with_foreign)]
pub trait ContactThumbnailer: Send + Sync {
    fn thumbnail(&self, mime: String, data: Vec<u8>) -> Option<FfiThumbnail>;
}

/// A thumbnail: PNG or JPEG bytes.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThumbnail {
    pub mime: String,
    pub data: Vec<u8>,
}

// An image is content.
impl std::fmt::Debug for FfiThumbnail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FfiThumbnail")
            .field("mime", &self.mime)
            .field("bytes", &self.data.len())
            .finish()
    }
}

/// An offer this person sent, from any of their devices.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOutgoingOffer {
    pub offer_id: String,
    /// Hidden content (known on the device that sent it): show "Hidden content", the contact, the state
    /// and, for files, `n_files` and `total_bytes`. There is no title, text, link or size of a file, and
    /// `names` are empty. Additive.
    #[uniffi(default = false)]
    pub hidden: bool,
    /// The contact's space.
    pub peer_space_id: String,
    pub state: OfferStateKind,
    pub created_at_ms: i64,
    /// Time of the last change of state (ms).
    pub at_ms: i64,
    /// When the relay drops the offer (ms): 7 days after it was posted.
    pub expires_at_ms: i64,
    pub n_files: u32,
    pub total_bytes: u64,
    /// The sanitised file names, in order. For an offer another device made, only the first is
    /// known (the others are empty).
    pub names: Vec<String>,
    /// The title sent with it (known on the device that sent it). Additive.
    #[uniffi(default = None)]
    pub title: Option<String>,
    /// It carried a title, a text or a link (known on the device that sent it). Additive.
    #[uniffi(default = false)]
    pub has_message: bool,
    /// The text sent with it (plain or Markdown, never HTML) and its link, for a detail screen;
    /// known on the device that sent it only.
    #[uniffi(default = None)]
    pub text: Option<String>,
    #[uniffi(default = false)]
    pub markdown: bool,
    #[uniffi(default = None)]
    pub url: Option<String>,
    /// The size of each file, in the order of `names`; empty when not known (another device sent it).
    #[uniffi(default = [])]
    pub sizes: Vec<u64>,
    /// [`RustTomiCore::withdraw_offer`] can still take it back.
    pub withdrawable: bool,
    /// [`RustTomiCore::dismiss_outgoing_offer`] clears it now. False while the offer is
    /// `uploading` or `pending`, and for a `withdrawn` one whose withdrawal this device has not
    /// settled at the relay yet ("being withdrawn": the call would answer `offer_not_finished`).
    /// Additive: a caller built before it sees `true`.
    #[uniffi(default = true)]
    pub dismissable: bool,
}

// File names are content (golden rule 3).
impl std::fmt::Debug for FfiOutgoingOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FfiOutgoingOffer")
            .field("offer_id", &self.offer_id)
            .field("state", &self.state)
            .field("n_files", &self.n_files)
            .finish_non_exhaustive()
    }
}

/// The contact an attributed request comes from.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRequestContact {
    pub peer_space_id: String,
    /// What this person calls the contact, now.
    pub petname: String,
    pub level: Option<VerificationLevelKind>,
    /// Always false since the devices of a contact are trusted without a confirmation (owner
    /// decision of 2026-12-09, `contacts-v1.md` §3.4); kept so that the record stays the same.
    pub from_new_device: bool,
}

impl std::fmt::Debug for FfiRequestContact {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FfiRequestContact")
            .field("peer_space_id", &self.peer_space_id)
            .field("level", &self.level)
            .field("from_new_device", &self.from_new_device)
            .finish_non_exhaustive()
    }
}

/// What the user is shown before consenting.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRequestPreview {
    /// Hidden content (`contacts-v1.md` §7.6): show "Hidden content" and, for files, `count` and
    /// `total_bytes`. `names` and `sizes` are empty and there is no title, text or link: nothing of it
    /// can be shown before the person accepts. Additive.
    #[uniffi(default = false)]
    pub hidden: bool,
    /// One of the files is a program by its name: the warning to show for a hidden request, whose names
    /// the app does not have. Additive.
    #[uniffi(default = false)]
    pub has_executable: bool,
    /// The sanitised title, if any. Additive.
    #[uniffi(default = None)]
    pub title: Option<String>,
    /// The sanitised text, if any: show it as text (Markdown only if `markdown`), never as HTML.
    #[uniffi(default = None)]
    pub text: Option<String>,
    #[uniffi(default = false)]
    pub markdown: bool,
    /// An `http` or `https` link, if any.
    #[uniffi(default = None)]
    pub url: Option<String>,
    /// The sanitised file names, in order (none for a message alone).
    pub names: Vec<String>,
    pub sizes: Vec<u64>,
    pub count: u32,
    pub total_bytes: u64,
    /// The sender's suggestion; applied only if the user accepts with `keep`.
    pub keep_secs: Option<u64>,
}

impl std::fmt::Debug for FfiRequestPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FfiRequestPreview")
            .field("hidden", &self.hidden)
            .field("count", &self.count)
            .field("total_bytes", &self.total_bytes)
            .finish_non_exhaustive()
    }
}

/// A received offer, for a list or a sheet.
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRequest {
    pub offer_id: String,
    /// The contact it comes from; null when it was refused before its signature verified: show it
    /// as coming from an unknown sender.
    pub contact: Option<FfiRequestContact>,
    pub status: RequestStatusKind,
    /// When this device read it (ms).
    pub received_at_ms: i64,
    /// When the relay drops the offer (ms).
    pub expires_at_ms: i64,
    /// Another device of the person is accepting it.
    pub handled_elsewhere: bool,
    /// A stable code: why this device refused it without asking, or how the relay closed it.
    pub reason: Option<String>,
    /// The item the files became, once accepted.
    pub item_id: Option<String>,
    /// Present while the request is open.
    pub preview: Option<FfiRequestPreview>,
}

// Names are content (golden rule 3): neither the contact's, nor the files'.
impl std::fmt::Debug for FfiRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FfiRequest")
            .field("offer_id", &self.offer_id)
            .field("status", &self.status)
            .field("attributed", &self.contact.is_some())
            .field("handled_elsewhere", &self.handled_elsewhere)
            .field("reason", &self.reason)
            .finish_non_exhaustive()
    }
}

/// What one read of the inbox did.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct FfiInboxReport {
    /// Offers that became requests waiting for the user.
    pub new_requests: u32,
    /// Offers kept as refused locally.
    pub rejected: u32,
    /// Offers already answered: nothing was created for them.
    pub replayed: u32,
    /// Requests closed because the relay says the offer ended.
    pub closed: u32,
    /// The relay could not be reached: nothing changed.
    pub offline: bool,
    pub failed: u32,
}

/// Where an accepted item came from (`item_provenance`).
#[derive(Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiProvenance {
    /// The contact's space (it may have been removed since).
    pub peer_space_id: String,
    /// What this person called the contact **when they accepted**; it does not follow a rename.
    pub petname: String,
    pub level: VerificationLevelKind,
    /// When the offer was accepted (ms).
    pub at_ms: i64,
}

impl std::fmt::Debug for FfiProvenance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FfiProvenance")
            .field("peer_space_id", &self.peer_space_id)
            .field("level", &self.level)
            .field("at_ms", &self.at_ms)
            .finish_non_exhaustive()
    }
}

// ---------------------------------------------------------------------------
// Conversions
// ---------------------------------------------------------------------------

/// A time of the core (`u64`, at most 2^53 - 1) as the `i64` of every other time of the bindings.
fn ms(t: u64) -> i64 {
    i64::try_from(t).unwrap_or(i64::MAX)
}

fn to_level(l: VerificationLevel) -> VerificationLevelKind {
    match l {
        VerificationLevel::InPerson => VerificationLevelKind::InPerson,
        VerificationLevel::Remote => VerificationLevelKind::Remote,
    }
}

fn from_level(l: VerificationLevelKind) -> VerificationLevel {
    match l {
        VerificationLevelKind::InPerson => VerificationLevel::InPerson,
        VerificationLevelKind::Remote => VerificationLevel::Remote,
    }
}

fn to_state(s: ContactState) -> ContactStateKind {
    match s {
        ContactState::Active => ContactStateKind::Active,
        ContactState::Suspended => ContactStateKind::Suspended,
        ContactState::Removed => ContactStateKind::Removed,
    }
}

fn to_phase(p: ExchangePhase) -> ExchangePhaseKind {
    match p {
        ExchangePhase::AwaitPeer => ExchangePhaseKind::AwaitPeer,
        ExchangePhase::Verify => ExchangePhaseKind::Verify,
        ExchangePhase::AwaitConfirmation => ExchangePhaseKind::AwaitConfirmation,
        ExchangePhase::Completing => ExchangePhaseKind::Completing,
        ExchangePhase::Done => ExchangePhaseKind::Done,
        ExchangePhase::Cancelled => ExchangePhaseKind::Cancelled,
        ExchangePhase::Failed => ExchangePhaseKind::Failed,
    }
}

fn to_request_status(s: RequestStatus) -> RequestStatusKind {
    match s {
        RequestStatus::Pending => RequestStatusKind::Pending,
        RequestStatus::Accepting => RequestStatusKind::Accepting,
        RequestStatus::Accepted => RequestStatusKind::Accepted,
        RequestStatus::Refused => RequestStatusKind::Refused,
        RequestStatus::Rejected => RequestStatusKind::Rejected,
        RequestStatus::Expired => RequestStatusKind::Expired,
    }
}

fn to_offer_state(s: OfferState) -> OfferStateKind {
    match s {
        OfferState::Uploading => OfferStateKind::Uploading,
        OfferState::Pending => OfferStateKind::Pending,
        OfferState::Accepted => OfferStateKind::Accepted,
        OfferState::NotAccepted => OfferStateKind::NotAccepted,
        OfferState::Withdrawn => OfferStateKind::Withdrawn,
        OfferState::Failed => OfferStateKind::Failed,
    }
}

fn to_contact_device(d: ContactDeviceView) -> FfiContactDevice {
    FfiContactDevice {
        ed25519: d.ed25519.to_vec(),
        fingerprint: d.fingerprint,
        contact_capable: d.contact_capable,
        confirmed: d.confirmed,
    }
}

pub(super) fn to_contact(v: ContactView) -> FfiContact {
    let can_send = v.can_send();
    let can_send_hidden = v.can_send_hidden();
    FfiContact {
        peer_space_id: v.peer_space_id,
        petname: v.petname,
        presented_name: v.presented_name,
        state: to_state(v.state),
        level: v.level.map(to_level),
        favourite: v.favourite,
        blocked: v.blocked,
        generation: v.generation,
        last_used_ms: v.last_used_ms.map(ms),
        safety_code: v.safety_code,
        devices: v.devices.into_iter().map(to_contact_device).collect(),
        needs_verification: v.needs_verification,
        can_send,
        can_send_hidden,
    }
}

fn to_contact_prompt(p: ContactPrompt) -> FfiContactPrompt {
    FfiContactPrompt {
        sas: p.sas.grouped(),
        display_name: p.display_name(),
        safety_code: p.safety_code,
        level: to_level(p.level),
        reverify: p.reverify,
        full_code_required: p.full_code_required,
        peer_space_id: crate::crypto::format_uuid(&p.peer_space_id),
        peer_device_count: u32::try_from(p.peer_device_count).unwrap_or(u32::MAX),
    }
}

fn from_confirm(c: FfiContactConfirm) -> ContactConfirm {
    ContactConfirm {
        petname: c.petname,
        full_code_compared: c.full_code_compared,
    }
}

/// The draft the engine takes. `secret` goes as the app said it: the engine refuses a hidden draft by an
/// ordinary send ([`ContactError::SecretNotAllowed`]).
fn from_offer_draft(d: FfiOfferDraft) -> OfferDraft {
    OfferDraft {
        files: d
            .files
            .into_iter()
            .map(|f| DraftAttachment {
                path: f.path,
                name: f.name,
                // An offer carries no MIME type and no thumbnail (`contacts-v1.md` §6.6).
                mime: "application/octet-stream".into(),
                thumbnail: None,
            })
            .collect(),
        message: OfferMessage::from_shown(d.title, d.text, d.markdown, d.url),
        keep_secs: d.keep_secs,
        secret: d.secret,
    }
}

fn to_outgoing_offer(o: OutgoingOfferView) -> FfiOutgoingOffer {
    FfiOutgoingOffer {
        offer_id: o.offer_id,
        hidden: o.hidden,
        peer_space_id: o.peer_space_id,
        state: to_offer_state(o.state),
        created_at_ms: ms(o.created_at_ms),
        at_ms: ms(o.at_ms),
        expires_at_ms: ms(o.expires_at_ms),
        n_files: o.n_files,
        total_bytes: o.total_bytes,
        names: o.names,
        title: o.title,
        has_message: o.has_message,
        text: o.text,
        markdown: o.markdown,
        url: o.url,
        sizes: o.sizes,
        withdrawable: o.withdrawable,
        dismissable: o.dismissable,
    }
}

fn to_request_contact(c: RequestContact) -> FfiRequestContact {
    FfiRequestContact {
        peer_space_id: c.peer_space_id,
        petname: c.petname,
        level: c.level.map(to_level),
        from_new_device: c.from_new_device,
    }
}

fn to_request_preview(p: RequestPreview) -> FfiRequestPreview {
    let (text, markdown) = p.message.shown_text();
    FfiRequestPreview {
        hidden: p.hidden,
        has_executable: p.has_executable,
        title: p.message.title,
        text,
        markdown,
        url: p.message.url,
        names: p.names,
        sizes: p.sizes,
        count: u32::try_from(p.count).unwrap_or(u32::MAX),
        total_bytes: p.total_bytes,
        keep_secs: p.keep_secs,
    }
}

fn to_request(r: RequestView) -> FfiRequest {
    FfiRequest {
        offer_id: r.offer_id,
        contact: r.contact.map(to_request_contact),
        status: to_request_status(r.status),
        received_at_ms: ms(r.received_at_ms),
        expires_at_ms: ms(r.expires_at_ms),
        handled_elsewhere: r.handled_elsewhere,
        reason: r.reason,
        item_id: r.item_id,
        preview: r.preview.map(to_request_preview),
    }
}

fn to_inbox_report(r: InboxReport) -> FfiInboxReport {
    FfiInboxReport {
        new_requests: r.new_requests,
        rejected: r.rejected,
        replayed: r.replayed,
        closed: r.closed,
        offline: r.offline,
        failed: r.failed,
    }
}

pub(super) fn to_provenance(p: ItemProvenance) -> FfiProvenance {
    FfiProvenance {
        peer_space_id: p.peer_space_id,
        petname: p.petname,
        level: to_level(p.level),
        at_ms: ms(p.at_ms),
    }
}

/// The error of a contacts call that cannot be served (the demo core).
#[cfg(feature = "demo")]
fn unavailable() -> super::TomiError {
    crate::error::CoreError::Contact(crate::error::ContactError::ContactsUnavailable).into()
}

// ---------------------------------------------------------------------------
// The exchange handle
// ---------------------------------------------------------------------------

/// One contact exchange, from the code to the link, for the inviter and the joiner alike. See the
/// module documentation for the sequence.
///
/// Driven like a pairing session: the core never spawns a thread, **the app drives it from a
/// background thread**. `poll(wait_secs)` is the single step; `wait_for_peer` and `wait_done` are
/// loops of it that block (long polls of 25 s); `phase`, `prompt`, `code` and `link` answer at once.
/// `cancel` can be called from any thread at any moment, even while a wait is blocked (which then
/// returns `pairing_cancelled`). One exchange runs on a device at a time (`exchange_busy`).
///
/// Call [`cancel`](Self::cancel) when the screen closes before the end, and release the handle
/// (Kotlin `close()`) once the exchange is over: dropping it closes nothing at the relay, and the
/// device only starts another exchange once this one is cancelled, over, or released.
#[derive(uniffi::Object)]
pub struct FfiContactExchange {
    inner: Arc<ContactExchange>,
    engine: Arc<Engine>,
}

impl std::fmt::Debug for FfiContactExchange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the code: the channel id is public.
        f.debug_struct("FfiContactExchange")
            .field("channel_id", &self.inner.channel_id())
            .field("phase", &self.inner.phase())
            .finish_non_exhaustive()
    }
}

#[uniffi::export]
impl FfiContactExchange {
    /// The code to show, `4821-crayon-renard`; null for the joiner and once the exchange is over.
    /// **Secret**: show it, never log it, never copy it. In a remote exchange it is read aloud.
    pub fn code(&self) -> Option<String> {
        self.inner.code()
    }

    /// The link of the QR code. **Null in a remote exchange** (no copy, no share, no QR), for the
    /// joiner and once the exchange is over. **Secret**: draw the QR code from exactly this string.
    pub fn link(&self) -> Option<String> {
        self.inner.link()
    }

    /// What to draw as a QR code: exactly [`link`](Self::link).
    pub fn qr(&self) -> Option<String> {
        self.inner.qr()
    }

    /// The mode this side declared.
    pub fn mode(&self) -> VerificationLevelKind {
        to_level(self.inner.mode())
    }

    /// Identifier of the channel (not secret).
    pub fn channel_id(&self) -> String {
        self.inner.channel_id().to_owned()
    }

    /// Milliseconds left before the relay drops the channel (never negative), by the estimate of
    /// the relay clock. Indicative on the joiner's side.
    pub fn expires_in_ms(&self) -> i64 {
        remaining_ms(&self.engine, self.inner.expires_at_ms())
    }

    /// Where the exchange is. Answers at once.
    pub fn phase(&self) -> ExchangePhaseKind {
        to_phase(self.inner.phase())
    }

    /// What to compare, from the moment the other person said hello; null before. Answers at
    /// once.
    pub fn prompt(&self) -> Option<FfiContactPrompt> {
        self.inner.prompt().map(to_contact_prompt)
    }

    /// One step: deposits what waits, reads the channel (waiting up to `wait_secs`, 0 to 25, for a
    /// frame: `0` never waits) and goes as far as it can. **Blocks.** Returns the phase after the
    /// step. A transient error (`Network`, `Storage`, `Relay` 429 or 5xx) leaves the exchange as it
    /// was: call again. Any other error ends it.
    pub fn poll(&self, wait_secs: u32) -> FfiResult<ExchangePhaseKind> {
        Ok(to_phase(self.inner.poll(wait_secs)?))
    }

    /// **Blocks** until the codes can be compared (long polls of 25 s); returns at once if that is
    /// already the case. Errors end the exchange, except a transient one: `pairing_expired` (the
    /// code ran out), `pairing_cancelled` (the other person closed the channel; a wrong code looks
    /// like that from here), `pairing_failed`, `pairing_unsupported`, `self_link`,
    /// `device_set_too_large`, `contact_blocked`.
    pub fn wait_for_peer(&self) -> FfiResult<FfiContactPrompt> {
        Ok(to_contact_prompt(self.inner.wait_for_peer()?))
    }

    /// The user compared the codes and confirmed. Valid once [`prompt`](Self::prompt) is available
    /// (`InvalidInput` before). Nothing is sent but this side's confirmation: the link exists only
    /// when both confirmed ([`wait_done`](Self::wait_done)). A remote re-verification fails with
    /// `full_code_required` and the exchange stays usable, unless `full_code_compared` is set.
    pub fn confirm(&self, confirm: FfiContactConfirm) -> FfiResult<()> {
        Ok(self.inner.confirm(from_confirm(confirm))?)
    }

    /// **Blocks** until the link is stored. Call after [`confirm`](Self::confirm): before it, fails
    /// at once with `InvalidInput`.
    pub fn wait_done(&self) -> FfiResult<FfiContact> {
        Ok(to_contact(self.inner.wait_done()?))
    }

    /// The contact once the phase is `Done`, null before. Answers at once.
    pub fn outcome(&self) -> Option<FfiContact> {
        if self.inner.phase() != ExchangePhase::Done {
            return None;
        }
        // `Done` means the link is stored: `wait_done` returns it without waiting.
        self.inner.wait_done().ok().map(to_contact)
    }

    /// The user refused (the codes differ, "Cancel", back) or left the screen. Closes the channel at
    /// the relay, wipes the secrets of the exchange and gives the device back. **Blocks** on the
    /// network: background thread. Callable from any thread, also while another call is blocked.
    pub fn cancel(&self) {
        self.inner.cancel();
    }
}

// ---------------------------------------------------------------------------
// The methods of the core
// ---------------------------------------------------------------------------

impl RustTomiCore {
    /// The engine a contacts call goes to. The demo core has no contacts: every call answers
    /// `contacts_unavailable` and nothing is made up.
    fn contacts_engine(&self) -> FfiResult<Arc<Engine>> {
        #[cfg(feature = "demo")]
        if self.demo_world().is_some() {
            return Err(unavailable());
        }
        Ok(self.engine())
    }
}

#[uniffi::export]
impl RustTomiCore {
    /// Whether the relay offers contacts (its `features` listed `contacts` at the last session).
    /// `false` until a session has told, on a relay without the feature, and on the demo core:
    /// hide the contacts then. Answers at once, no network.
    pub fn contacts_available(&self) -> bool {
        self.contacts_engine().is_ok_and(|e| e.contacts_available())
    }

    /// The name this person presents in an exchange (the one of [`set_presented_name`]). There is
    /// no default: `presented_name_required` until one is set, and an exchange does not start
    /// without it. Never the name of a device.
    ///
    /// [`set_presented_name`]: Self::set_presented_name
    pub fn presented_name(&self) -> FfiResult<String> {
        Ok(self.contacts_engine()?.presented_name()?)
    }

    /// Sets the name this person presents (1 to 64 characters, no control character).
    pub fn set_presented_name(&self, name: String) -> FfiResult<()> {
        Ok(self.contacts_engine()?.set_presented_name(&name)?)
    }

    /// Starts an exchange as the inviter: this device shows a code (and, in person, a link or QR
    /// code) that the other person types or scans on their own device, which belongs to a space on
    /// the same relay. `mode` is how the comparison is made: `Remote` (a live call) shows no link
    /// and no QR code.
    ///
    /// Errors: `contacts_unavailable`, `presented_name_required`, `exchange_busy`; `Blocked`,
    /// `Network`; `Relay { 409, "channel_limit" }` (two exchanges are already open). Nothing is
    /// stored on failure.
    pub fn start_contact_invite(
        &self,
        mode: VerificationLevelKind,
    ) -> FfiResult<Arc<FfiContactExchange>> {
        let engine = self.contacts_engine()?;
        let inner = engine.start_contact_invite(from_level(mode))?;
        Ok(Arc::new(FfiContactExchange { inner, engine }))
    }

    /// Joins the exchange of the person who shows `code_or_link`: a typed code
    /// (`4821-crayon-renard`) or a link (`https://<relay>/l/contact#...`,
    /// `tomi-share://contact#...`). The device keeps its own space and relay: a link that names
    /// another relay, or is not a contact link, is `InvalidInput` (nothing consumed).
    /// `pairing_expired` for a code that ran out, `pairing_taken` for one another device used.
    /// A link never starts anything by itself: call this when the user pressed "Add".
    pub fn join_contact(
        &self,
        code_or_link: String,
        mode: VerificationLevelKind,
    ) -> FfiResult<Arc<FfiContactExchange>> {
        // The two words of the code are the secret of the exchange: wiped when the call ends.
        let input = Zeroizing::new(code_or_link);
        let engine = self.contacts_engine()?;
        let inner = engine.join_contact(&input, from_level(mode))?;
        Ok(Arc::new(FfiContactExchange { inner, engine }))
    }

    /// Publishes this person's device set (the statement an exchange presents) and returns its
    /// number. The core does it by itself when the devices change; kept for the app that wants to
    /// force it.
    pub fn publish_device_set(&self) -> FfiResult<u64> {
        Ok(self.contacts_engine()?.publish_device_set()?)
    }

    /// Reads the device sets of the contacts that need it again. The core runs it after a sync, at
    /// most once an hour; call it for a "refresh" gesture.
    pub fn refresh_contacts(&self) -> FfiResult<()> {
        Ok(self.contacts_engine()?.refresh_contacts()?)
    }

    /// Reads the device set of one contact again (`contact_not_found`).
    pub fn refresh_contact_devices(&self, peer: String) -> FfiResult<FfiContact> {
        Ok(to_contact(
            self.contacts_engine()?.refresh_contact_devices(&peer)?,
        ))
    }

    /// The contacts, removed ones left out, ordered by name.
    pub fn list_contacts(&self) -> FfiResult<Vec<FfiContact>> {
        Ok(self
            .contacts_engine()?
            .list_contacts()?
            .into_iter()
            .map(to_contact)
            .collect())
    }

    /// One contact by the space id (`contact_not_found`).
    pub fn contact(&self, peer: String) -> FfiResult<FfiContact> {
        Ok(to_contact(self.contacts_engine()?.contact(&peer)?))
    }

    /// The contacts last sent to, most recent first, at most `limit`.
    pub fn recent_contacts(&self, limit: u32) -> FfiResult<Vec<FfiContact>> {
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        Ok(self
            .contacts_engine()?
            .recent_contacts(limit)?
            .into_iter()
            .map(to_contact)
            .collect())
    }

    /// Records that files were just sent to `peer` (the "recents" order). Local only.
    pub fn touch_contact(&self, peer: String) -> FfiResult<()> {
        Ok(self.contacts_engine()?.touch_contact(&peer)?)
    }

    /// Renames a contact (1 to 255 bytes, no control character). Shared with the other devices.
    pub fn rename_contact(&self, peer: String, petname: String) -> FfiResult<FfiContact> {
        Ok(to_contact(
            self.contacts_engine()?.rename_contact(&peer, &petname)?,
        ))
    }

    /// Marks or unmarks a contact as a favourite. Local only.
    pub fn set_favourite(&self, peer: String, favourite: bool) -> FfiResult<FfiContact> {
        Ok(to_contact(
            self.contacts_engine()?.set_favourite(&peer, favourite)?,
        ))
    }

    /// The user confirms a new device of a contact (`FfiContactDevice::ed25519`): files can be
    /// sent to it from then on.
    pub fn confirm_contact_device(&self, peer: String, ed25519: Vec<u8>) -> FfiResult<FfiContact> {
        Ok(to_contact(
            self.contacts_engine()?
                .confirm_contact_device(&peer, &ed25519)?,
        ))
    }

    /// Removes a contact: the link is closed at the relay, its pending offers are withdrawn and its
    /// open requests closed. Needs the network: nothing changes without it.
    pub fn remove_contact(&self, peer: String) -> FfiResult<()> {
        Ok(self.contacts_engine()?.remove_contact(&peer)?)
    }

    /// Removes a contact **and** refuses every new exchange with it (a local flag).
    pub fn block_contact(&self, peer: String) -> FfiResult<()> {
        Ok(self.contacts_engine()?.block_contact(&peer)?)
    }

    /// Lifts the block: a new exchange is allowed again (the link itself is not restored).
    pub fn unblock_contact(&self, peer: String) -> FfiResult<()> {
        Ok(self.contacts_engine()?.unblock_contact(&peer)?)
    }

    /// Sends files to a contact and returns the id of the offer. The files are read before this
    /// returns (the app may delete its staged copies after) and uploaded, and **the recipient is
    /// asked only once the upload is done**. **Blocks** for the upload (up to 100 MiB): background
    /// thread. After a network failure the offer stays `Uploading`, its id is returned, and the
    /// upload goes on at the next sync.
    ///
    /// Errors, all `Crypto { code }`: `contacts_unavailable`, `not_accepted` (removed, blocked or
    /// unknown contact), `contact_suspended`, `no_confirmed_recipient`,
    /// `too_many_recipient_devices`, `recipient_not_capable`, `offer_too_large` (more than 32
    /// files, a file above 25 MiB, an offer above 100 MiB), `offer_limit`, `inbox_full`,
    /// `secret_not_allowed` (a hidden draft, or a path into the `files/` tree of the core);
    /// `InvalidInput` (no file, a keep time out of range, an unreadable file). An error leaves
    /// nothing behind.
    pub fn send_offer(&self, peer: String, draft: FfiOfferDraft) -> FfiResult<String> {
        Ok(self
            .contacts_engine()?
            .send_offer(&peer, from_offer_draft(draft))?)
    }

    /// Forwards an item of the feed to a contact: its title, its text (plain or Markdown, never its
    /// HTML flavour), its link and its files (same rules and errors as
    /// [`send_offer`](Self::send_offer)). A hidden item (`secret`, or "after reading") is
    /// `secret_not_allowed`; `offer_files_only` when none of the contact's devices (or their relay,
    /// for an item with no file) takes a message yet.
    pub fn send_item_to_contact(&self, peer: String, item_id: String) -> FfiResult<String> {
        Ok(self
            .contacts_engine()?
            .send_item_to_contact(&peer, &item_id)?)
    }

    /// Sends a **hidden** draft (`secret` set) to a contact, where it arrives hidden: title, text, link and
    /// files (`contacts-v1.md` §7.6). Same rules and errors as [`send_offer`](Self::send_offer), plus
    /// `hidden_not_supported`: none of the contact's devices reads hidden content yet
    /// ([`FfiContact::can_send_hidden`]). **Never send it unhidden instead, nor offer to.** A draft that is
    /// not hidden is `InvalidInput`.
    ///
    /// Call it only after a confirmation that names the contact, then a fresh local authentication, each
    /// time. A device with no screen lock does not send hidden content.
    pub fn send_hidden_offer(&self, peer: String, draft: FfiOfferDraft) -> FfiResult<String> {
        Ok(self
            .contacts_engine()?
            .send_hidden_offer(&peer, from_offer_draft(draft))?)
    }

    /// Forwards a **hidden** item of the feed to a contact, where it arrives hidden: what
    /// [`send_hidden_offer`](Self::send_hidden_offer) says holds. An item that is not hidden is
    /// `InvalidInput`; an "after reading" one is `secret_not_allowed`.
    pub fn send_hidden_item_to_contact(&self, peer: String, item_id: String) -> FfiResult<String> {
        Ok(self
            .contacts_engine()?
            .send_hidden_item_to_contact(&peer, &item_id)?)
    }

    /// Takes an offer back while the recipient has not accepted it (`offer_claimed` when they are
    /// accepting it now, `offer_closed` when it already ended, `offer_not_found`).
    pub fn withdraw_offer(&self, offer_id: String) -> FfiResult<()> {
        Ok(self.contacts_engine()?.withdraw_offer(&offer_id)?)
    }

    /// The offers this person sent, newest first, from any of their devices; those to `peer` only
    /// when given.
    #[uniffi::method(default(peer = None))]
    pub fn list_outgoing_offers(&self, peer: Option<String>) -> FfiResult<Vec<FfiOutgoingOffer>> {
        Ok(self
            .contacts_engine()?
            .list_outgoing_offers(peer.as_deref())?
            .into_iter()
            .map(to_outgoing_offer)
            .collect())
    }

    /// Clears a finished sent offer (accepted, not accepted, withdrawn, failed) from this device's
    /// list. **Local only**: nothing is sent to the relay or the recipient, whose copy is never
    /// touched, and the person's other devices keep their own list. Idempotent. Errors, all
    /// `Crypto { code }`: `offer_not_finished` (still uploading, waiting for an answer, or a
    /// withdrawal not settled yet: withdraw first), `offer_not_found`.
    pub fn dismiss_outgoing_offer(&self, offer_id: String) -> FfiResult<()> {
        Ok(self.contacts_engine()?.dismiss_outgoing_offer(&offer_id)?)
    }

    /// One offer this person sent (`offer_not_found`).
    pub fn outgoing_offer(&self, offer_id: String) -> FfiResult<FfiOutgoingOffer> {
        Ok(to_outgoing_offer(
            self.contacts_engine()?.outgoing_offer(&offer_id)?,
        ))
    }

    /// Reads the inbox and applies it: new requests, refusals, offers the relay closed. A sync does
    /// it already (`FfiSyncReport::new_requests`); call it for a "refresh" gesture or a wake. No
    /// file is downloaded. A relay that cannot be reached is not an error (`offline`).
    pub fn sync_inbox(&self) -> FfiResult<FfiInboxReport> {
        Ok(to_inbox_report(self.contacts_engine()?.sync_inbox()?))
    }

    /// The requests this device holds, newest first: waiting, being accepted, answered (kept 30
    /// days).
    pub fn list_requests(&self) -> FfiResult<Vec<FfiRequest>> {
        Ok(self
            .contacts_engine()?
            .list_requests()?
            .into_iter()
            .map(to_request)
            .collect())
    }

    /// One request (`offer_not_found`).
    pub fn request(&self, offer_id: String) -> FfiResult<FfiRequest> {
        Ok(to_request(self.contacts_engine()?.request(&offer_id)?))
    }

    /// Accepts a request: imports its files as an ordinary item of this person's space and returns
    /// the id of that item. `keep` applies the sender's suggested keep time as an expiry; without
    /// it the item never expires. **Blocks** for the whole import (up to 100 MiB): background
    /// thread. Errors, all `Crypto { code }`: `offer_not_found`, `offer_closed`, `offer_expired`,
    /// `offer_claimed`, `not_accepted`, `contact_suspended`, `offer_file_invalid`; after a network
    /// failure the request is pending again and nothing is left behind.
    pub fn accept_offer(&self, offer_id: String, keep: bool) -> FfiResult<String> {
        Ok(self.contacts_engine()?.accept_offer(&offer_id, keep)?)
    }

    /// [`accept_offer`](Self::accept_offer), and each image of the offer (up to 32 MiB) gets a
    /// thumbnail that `thumbnailer` makes, on this device, from the decrypted bytes: as for the
    /// files this person sends (the sender's thumbnail never travels). PNG or JPEG, at most 120 KiB
    /// each and 384 KiB for the item; anything else is left out, and so is the thumbnail of a
    /// maker that fails. A hidden offer has no thumbnail: `thumbnailer` is not called. Same errors as
    /// `accept_offer`.
    pub fn accept_offer_with_thumbnails(
        &self,
        offer_id: String,
        keep: bool,
        thumbnailer: Arc<dyn ContactThumbnailer>,
    ) -> FfiResult<String> {
        let make = move |mime: &str, data: &[u8]| {
            thumbnailer
                .thumbnail(mime.to_owned(), data.to_vec())
                .map(|t| Thumbnail {
                    mime: t.mime,
                    data: t.data,
                })
        };
        Ok(self
            .contacts_engine()?
            .accept_offer_with(&offer_id, keep, Some(&make))?)
    }

    /// Refuses a request: the sender reads "not accepted" and nothing else. Same errors as
    /// [`accept_offer`](Self::accept_offer).
    pub fn refuse_offer(&self, offer_id: String) -> FfiResult<()> {
        Ok(self.contacts_engine()?.refuse_offer(&offer_id)?)
    }

    /// Forgets an answered request (accepted, refused, expired); a request that waits is
    /// `InvalidInput`.
    pub fn dismiss_request(&self, offer_id: String) -> FfiResult<()> {
        Ok(self.contacts_engine()?.dismiss_request(&offer_id)?)
    }

    /// Where an item came from, when it was made by accepting an offer ("from Léa"); null for any
    /// other item, and on the demo core. The name is the one the person gave the contact **when they
    /// accepted**. One decryption: ask for the rows on screen. Needs neither the relay nor the
    /// feature. `InvalidInput` for an unknown item.
    ///
    /// The same answer is also on every item of the feed, [`FfiItem::provenance`](super::FfiItem):
    /// read it there when the item is already in hand, and keep this call for an id alone.
    pub fn item_provenance(&self, item_id: String) -> FfiResult<Option<FfiProvenance>> {
        Ok(self.engine().item_provenance(&item_id)?.map(to_provenance))
    }
}

#[cfg(test)]
mod tests {
    use super::super::TomiError;
    use super::*;
    use crate::error::{ContactError, CoreError};
    use crate::runtime::tests::World;

    const SPACE: &str = "11111111-2222-4333-8444-555555555555";

    fn contact_view() -> ContactView {
        ContactView {
            peer_space_id: SPACE.into(),
            petname: "Léa-PETNAME".into(),
            presented_name: "Léa-PRESENTED".into(),
            state: ContactState::Active,
            level: Some(VerificationLevel::Remote),
            favourite: true,
            blocked: false,
            generation: 3,
            last_used_ms: Some(1_793_836_800_000),
            safety_code: "9257 6426 4818 1552 7200".into(),
            devices: vec![
                ContactDeviceView {
                    ed25519: [7; 32],
                    fingerprint: "AAAA BBBB CCCC DDDD".into(),
                    contact_capable: true,
                    receives_hidden: true,
                    confirmed: true,
                },
                ContactDeviceView {
                    ed25519: [8; 32],
                    fingerprint: "1111 2222 3333 4444".into(),
                    contact_capable: false,
                    receives_hidden: false,
                    confirmed: false,
                },
            ],
            needs_verification: true,
        }
    }

    #[test]
    fn a_contact_view_converts_field_for_field() {
        let v = contact_view();
        let can_send = v.can_send();
        let c = to_contact(v);
        assert_eq!(c.peer_space_id, SPACE);
        assert_eq!(c.petname, "Léa-PETNAME");
        assert_eq!(c.presented_name, "Léa-PRESENTED");
        assert_eq!(c.state, ContactStateKind::Active);
        assert_eq!(c.level, Some(VerificationLevelKind::Remote));
        assert!(c.favourite && !c.blocked && c.needs_verification);
        assert_eq!(c.generation, 3);
        assert_eq!(c.last_used_ms, Some(1_793_836_800_000));
        assert_eq!(c.safety_code, "9257 6426 4818 1552 7200");
        assert_eq!(c.devices.len(), 2);
        assert_eq!(c.devices[0].ed25519, vec![7u8; 32]);
        assert_eq!(c.devices[0].fingerprint, "AAAA BBBB CCCC DDDD");
        assert!(c.devices[0].confirmed && c.devices[0].contact_capable);
        assert!(!c.devices[1].confirmed && !c.devices[1].contact_capable);
        assert_eq!(c.can_send, can_send);
        assert!(c.can_send, "an active link with a confirmed capable device");
        assert!(c.can_send_hidden, "one of its devices reads a hidden offer");
        let mut old = contact_view();
        old.devices[0].receives_hidden = false;
        let old = to_contact(old);
        assert!(old.can_send && !old.can_send_hidden);
    }

    #[test]
    fn every_enum_converts_both_ways() {
        for (core, kind) in [
            (VerificationLevel::InPerson, VerificationLevelKind::InPerson),
            (VerificationLevel::Remote, VerificationLevelKind::Remote),
        ] {
            assert_eq!(to_level(core), kind);
            assert_eq!(from_level(kind), core);
        }
        for (core, kind) in [
            (ContactState::Active, ContactStateKind::Active),
            (ContactState::Suspended, ContactStateKind::Suspended),
            (ContactState::Removed, ContactStateKind::Removed),
        ] {
            assert_eq!(to_state(core), kind);
        }
        for (core, kind) in [
            (ExchangePhase::AwaitPeer, ExchangePhaseKind::AwaitPeer),
            (ExchangePhase::Verify, ExchangePhaseKind::Verify),
            (
                ExchangePhase::AwaitConfirmation,
                ExchangePhaseKind::AwaitConfirmation,
            ),
            (ExchangePhase::Completing, ExchangePhaseKind::Completing),
            (ExchangePhase::Done, ExchangePhaseKind::Done),
            (ExchangePhase::Cancelled, ExchangePhaseKind::Cancelled),
            (ExchangePhase::Failed, ExchangePhaseKind::Failed),
        ] {
            assert_eq!(to_phase(core), kind);
        }
        for (core, kind) in [
            (RequestStatus::Pending, RequestStatusKind::Pending),
            (RequestStatus::Accepting, RequestStatusKind::Accepting),
            (RequestStatus::Accepted, RequestStatusKind::Accepted),
            (RequestStatus::Refused, RequestStatusKind::Refused),
            (RequestStatus::Rejected, RequestStatusKind::Rejected),
            (RequestStatus::Expired, RequestStatusKind::Expired),
        ] {
            assert_eq!(to_request_status(core), kind);
        }
        for (core, kind) in [
            (OfferState::Uploading, OfferStateKind::Uploading),
            (OfferState::Pending, OfferStateKind::Pending),
            (OfferState::Accepted, OfferStateKind::Accepted),
            (OfferState::NotAccepted, OfferStateKind::NotAccepted),
            (OfferState::Withdrawn, OfferStateKind::Withdrawn),
            (OfferState::Failed, OfferStateKind::Failed),
        ] {
            assert_eq!(to_offer_state(core), kind);
        }
    }

    #[test]
    fn requests_and_offers_convert_field_for_field() {
        let r = to_request(RequestView {
            offer_id: "o1".into(),
            contact: Some(RequestContact {
                peer_space_id: SPACE.into(),
                petname: "Léa".into(),
                level: Some(VerificationLevel::InPerson),
                from_new_device: true,
            }),
            status: RequestStatus::Accepted,
            received_at_ms: 10,
            expires_at_ms: 20,
            handled_elsewhere: true,
            reason: Some("offer_stale".into()),
            item_id: Some("item".into()),
            preview: Some(RequestPreview {
                hidden: false,
                has_executable: true,
                message: Default::default(),
                names: vec!["a.pdf".into(), "b.png".into()],
                sizes: vec![5, 6],
                count: 2,
                total_bytes: 11,
                keep_secs: Some(3600),
            }),
        });
        assert_eq!(r.offer_id, "o1");
        let c = r.contact.as_ref().unwrap();
        assert_eq!((c.petname.as_str(), c.from_new_device), ("Léa", true));
        assert_eq!(c.level, Some(VerificationLevelKind::InPerson));
        assert_eq!(r.status, RequestStatusKind::Accepted);
        assert_eq!((r.received_at_ms, r.expires_at_ms), (10, 20));
        assert!(r.handled_elsewhere);
        assert_eq!(r.reason.as_deref(), Some("offer_stale"));
        assert_eq!(r.item_id.as_deref(), Some("item"));
        let p = r.preview.as_ref().unwrap();
        assert_eq!(p.names, vec!["a.pdf", "b.png"]);
        assert_eq!(
            (p.sizes.clone(), p.count, p.total_bytes),
            (vec![5, 6], 2, 11)
        );
        assert_eq!(p.keep_secs, Some(3600));
        assert!(!p.hidden && p.has_executable);

        let unattributed = to_request(RequestView {
            offer_id: "o2".into(),
            contact: None,
            status: RequestStatus::Rejected,
            received_at_ms: 1,
            expires_at_ms: 2,
            handled_elsewhere: false,
            reason: None,
            item_id: None,
            preview: None,
        });
        assert!(unattributed.contact.is_none() && unattributed.preview.is_none());

        let o = to_outgoing_offer(OutgoingOfferView {
            hidden: true,
            title: Some("Pour toi".into()),
            has_message: true,
            text: Some("à demain".into()),
            markdown: true,
            url: Some("https://example.org".into()),
            sizes: vec![90, 9],
            offer_id: "o3".into(),
            peer_space_id: SPACE.into(),
            state: OfferState::Pending,
            created_at_ms: 1,
            at_ms: 2,
            expires_at_ms: 3,
            n_files: 2,
            total_bytes: 99,
            names: vec!["x.txt".into(), String::new()],
            withdrawable: true,
            dismissable: false,
        });
        assert!(o.hidden);
        assert_eq!(o.state, OfferStateKind::Pending);
        assert_eq!((o.created_at_ms, o.at_ms, o.expires_at_ms), (1, 2, 3));
        assert_eq!((o.n_files, o.total_bytes), (2, 99));
        assert_eq!(o.names, vec!["x.txt", ""]);
        assert_eq!(
            (
                o.title.as_deref(),
                o.text.as_deref(),
                o.markdown,
                o.url.as_deref()
            ),
            (
                Some("Pour toi"),
                Some("à demain"),
                true,
                Some("https://example.org")
            )
        );
        assert_eq!(o.sizes, vec![90, 9]);
        assert!(o.withdrawable);
        assert!(!o.dismissable);

        let report = to_inbox_report(InboxReport {
            new_requests: 1,
            rejected: 2,
            replayed: 3,
            closed: 4,
            offline: true,
            failed: 5,
        });
        assert_eq!(
            report,
            FfiInboxReport {
                new_requests: 1,
                rejected: 2,
                replayed: 3,
                closed: 4,
                offline: true,
                failed: 5
            }
        );
        // A time above `i64` (it cannot happen: the core bounds them at 2^53 - 1) saturates.
        assert_eq!(ms(u64::MAX), i64::MAX);
    }

    #[test]
    fn the_confirm_converts_and_the_defaults_leave_old_callers_alone() {
        let c = from_confirm(FfiContactConfirm {
            petname: Some("Léa".into()),
            full_code_compared: true,
        });
        assert_eq!(c.petname.as_deref(), Some("Léa"));
        assert!(c.full_code_compared);
        let d = from_confirm(FfiContactConfirm {
            petname: None,
            full_code_compared: false,
        });
        assert_eq!(d, ContactConfirm::default());
    }

    #[test]
    fn an_offer_draft_tells_the_engine_whether_it_is_hidden() {
        let of = |secret| {
            from_offer_draft(FfiOfferDraft {
                title: None,
                text: None,
                markdown: false,
                url: None,
                files: vec![FfiOfferFile {
                    path: "/tmp/a".into(),
                    name: "a.txt".into(),
                }],
                secret,
                keep_secs: Some(60),
            })
        };
        assert!(of(true).secret);
        let draft = of(false);
        assert!(!draft.secret);
        assert_eq!(draft.keep_secs, Some(60));
        assert_eq!(draft.files.len(), 1);
        assert_eq!(draft.files[0].path, "/tmp/a");
        assert_eq!(draft.files[0].name, "a.txt");
        assert!(draft.files[0].thumbnail.is_none());
    }

    #[test]
    fn debug_never_prints_a_name_a_code_or_a_key() {
        let needles = [
            "Léa-PETNAME",
            "Léa-PRESENTED",
            "SECRET-FILE.pdf",
            "SECRET-TITLE",
            "SECRET-TEXT",
            "SECRET-URL",
            "9257 6426",
            "482 913",
            "/secret/path",
        ];
        let contact = to_contact(contact_view());
        let request = FfiRequest {
            offer_id: "o1".into(),
            contact: Some(FfiRequestContact {
                peer_space_id: SPACE.into(),
                petname: "Léa-PETNAME".into(),
                level: None,
                from_new_device: false,
            }),
            status: RequestStatusKind::Pending,
            received_at_ms: 1,
            expires_at_ms: 2,
            handled_elsewhere: false,
            reason: None,
            item_id: None,
            preview: Some(FfiRequestPreview {
                hidden: false,
                has_executable: false,
                title: None,
                text: None,
                markdown: false,
                url: None,
                names: vec!["SECRET-FILE.pdf".into()],
                sizes: vec![1],
                count: 1,
                total_bytes: 1,
                keep_secs: None,
            }),
        };
        let offer = FfiOutgoingOffer {
            hidden: false,
            title: Some("SECRET-TITLE".into()),
            has_message: true,
            text: Some("SECRET-TEXT".into()),
            markdown: false,
            url: Some("https://SECRET-URL.example".into()),
            sizes: vec![1],
            offer_id: "o2".into(),
            peer_space_id: SPACE.into(),
            state: OfferStateKind::Pending,
            created_at_ms: 1,
            at_ms: 1,
            expires_at_ms: 2,
            n_files: 1,
            total_bytes: 1,
            names: vec!["SECRET-FILE.pdf".into()],
            withdrawable: true,
            dismissable: false,
        };
        let prompt = FfiContactPrompt {
            sas: "482 913".into(),
            safety_code: "9257 6426 4818 1552 7200".into(),
            display_name: "Léa-PRESENTED".into(),
            level: VerificationLevelKind::InPerson,
            reverify: false,
            full_code_required: false,
            peer_space_id: SPACE.into(),
            peer_device_count: 1,
        };
        let draft = FfiOfferDraft {
            title: None,
            text: None,
            markdown: false,
            url: None,
            files: vec![FfiOfferFile {
                path: "/secret/path".into(),
                name: "SECRET-FILE.pdf".into(),
            }],
            secret: false,
            keep_secs: None,
        };
        let confirm = FfiContactConfirm {
            petname: Some("Léa-PETNAME".into()),
            full_code_compared: true,
        };
        let provenance = FfiProvenance {
            peer_space_id: SPACE.into(),
            petname: "Léa-PETNAME".into(),
            level: VerificationLevelKind::Remote,
            at_ms: 1,
        };
        let device = contact.devices[0].clone();
        let all = [
            format!("{contact:?}"),
            format!("{contact:#?}"),
            format!("{request:?}"),
            format!("{request:#?}"),
            format!("{:?}", request.contact.as_ref().unwrap()),
            format!("{:?}", request.preview.as_ref().unwrap()),
            format!("{offer:?}"),
            format!("{prompt:?}"),
            format!("{draft:?}"),
            format!("{:?}", draft.files[0]),
            format!("{confirm:?}"),
            format!("{provenance:?}"),
            format!("{device:?}"),
        ];
        for dbg in all {
            for n in needles {
                assert!(!dbg.contains(n), "Debug leaks {n:?}: {dbg}");
            }
            // The 32 key bytes of a device as a `Vec<u8>` Debug would print them.
            assert!(!dbg.contains("7, 7, 7"), "Debug leaks a key: {dbg}");
        }
        let dbg = format!("{request:?}");
        assert!(
            dbg.contains("o1") && dbg.contains("Pending") && dbg.contains("attributed: true"),
            "{dbg}"
        );
    }

    /// Every [`ContactError`], listed by a `match` without a wildcard: a new variant does not
    /// compile until it is in this table, and so is tested.
    fn every_contact_error() -> Vec<ContactError> {
        use ContactError as E;
        let all = vec![
            E::OfferMalformed,
            E::OfferUnsupported,
            E::OfferNotForLink,
            E::OfferNotForMe,
            E::OfferDecryptionFailed,
            E::OfferSecretRefused,
            E::OfferBlobMismatch,
            E::OfferStale,
            E::OfferReplayed,
            E::OfferSenderUnknown,
            E::OfferSignatureInvalid,
            E::OfferTooLarge,
            E::TooManyRecipientDevices,
            E::NoConfirmedRecipient,
            E::SecretNotAllowed,
            E::HiddenNotSupported,
            E::SelfLink,
            E::DeviceSetTooLarge,
            E::ContactSuspended,
            E::ContactNotFound,
            E::ContactsUnavailable,
            E::FullCodeRequired,
            E::ContactBlocked,
            E::ExchangeBusy,
            E::PresentedNameRequired,
            E::NotAccepted,
            E::RecipientNotCapable,
            E::OfferLimit,
            E::InboxFull,
            E::OfferClaimed,
            E::OfferClosed,
            E::OfferNotFound,
            E::OfferNotFinished,
            E::OfferExpired,
            E::OfferFileInvalid,
            E::OfferFilesOnly,
            E::UploadExpired,
            E::StagingLost,
        ];
        for e in &all {
            // No wildcard: this is what makes the table exhaustive.
            match e {
                E::OfferMalformed
                | E::OfferUnsupported
                | E::OfferNotForLink
                | E::OfferNotForMe
                | E::OfferDecryptionFailed
                | E::OfferSecretRefused
                | E::OfferBlobMismatch
                | E::OfferStale
                | E::OfferReplayed
                | E::OfferSenderUnknown
                | E::OfferSignatureInvalid
                | E::OfferTooLarge
                | E::TooManyRecipientDevices
                | E::NoConfirmedRecipient
                | E::SecretNotAllowed
                | E::HiddenNotSupported
                | E::SelfLink
                | E::DeviceSetTooLarge
                | E::ContactSuspended
                | E::ContactNotFound
                | E::ContactsUnavailable
                | E::FullCodeRequired
                | E::ContactBlocked
                | E::ExchangeBusy
                | E::PresentedNameRequired
                | E::NotAccepted
                | E::RecipientNotCapable
                | E::OfferLimit
                | E::InboxFull
                | E::OfferClaimed
                | E::OfferClosed
                | E::OfferNotFound
                | E::OfferNotFinished
                | E::OfferExpired
                | E::OfferFileInvalid
                | E::OfferFilesOnly
                | E::UploadExpired
                | E::StagingLost => {}
            }
        }
        // The `match` above only proves that no variant is missing from the *enum's* arms; this
        // proves the list holds each of them: the variants are counted in the enum's own source.
        let source = include_str!("../error.rs");
        let body = source
            .split("pub enum ContactError {")
            .nth(1)
            .and_then(|s| s.split("\n}").next())
            .expect("the ContactError enum in error.rs");
        let declared = body
            .lines()
            .map(str::trim)
            .filter(|l| {
                l.strip_suffix(',').is_some_and(|n| {
                    n.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                        && n.chars().all(|c| c.is_ascii_alphanumeric())
                })
            })
            .count();
        assert!(declared > 0, "the variants of ContactError were not found");
        assert_eq!(
            all.len(),
            declared,
            "every_contact_error() must list each ContactError variant exactly once"
        );
        all
    }

    #[test]
    fn every_contact_error_code_reaches_the_app_as_a_crypto_error() {
        let all = every_contact_error();
        let all_len = all.len();
        let mut seen = std::collections::BTreeSet::new();
        for e in all {
            let code = e.code();
            assert!(
                !code.is_empty() && code.chars().all(|c| c.is_ascii_lowercase() || c == '_'),
                "{code}: a stable snake_case code"
            );
            assert!(seen.insert(code), "{code} is used twice");
            match TomiError::from(CoreError::Contact(e)) {
                TomiError::Crypto { code: got } => assert_eq!(got, code),
                other => panic!("{code} became {other:?}, not Crypto"),
            }
        }
        // One distinct code per variant (the list is checked against the enum above).
        assert_eq!(seen.len(), all_len);
        // The ones the apps tell apart by name keep their spelling.
        for (e, code) in [
            (ContactError::ContactsUnavailable, "contacts_unavailable"),
            (ContactError::SecretNotAllowed, "secret_not_allowed"),
            (ContactError::HiddenNotSupported, "hidden_not_supported"),
            (ContactError::NotAccepted, "not_accepted"),
            (ContactError::FullCodeRequired, "full_code_required"),
            (ContactError::ExchangeBusy, "exchange_busy"),
            (
                ContactError::PresentedNameRequired,
                "presented_name_required",
            ),
        ] {
            assert_eq!(e.code(), code);
        }
        // The other failures keep their own variants, as everywhere else.
        assert!(matches!(
            TomiError::from(CoreError::Network { reason: "x".into() }),
            TomiError::Network { .. }
        ));
        assert!(matches!(
            TomiError::from(CoreError::PairingCancelled),
            TomiError::Crypto { code } if code == "pairing_cancelled"
        ));
    }

    fn code_of<T: std::fmt::Debug>(r: FfiResult<T>) -> String {
        match r.unwrap_err() {
            TomiError::Crypto { code } => code,
            other => panic!("not a Crypto error: {other:?}"),
        }
    }

    /// Calls every contacts method of the core with arguments that would otherwise be valid.
    fn every_call_is_unavailable(core: &RustTomiCore, demo: bool) {
        let peer = SPACE.to_string();
        let draft = || FfiOfferDraft {
            title: None,
            text: None,
            markdown: false,
            url: None,
            files: vec![FfiOfferFile {
                path: "/nonexistent".into(),
                name: "a.txt".into(),
            }],
            secret: false,
            keep_secs: None,
        };
        let u = "contacts_unavailable";
        assert!(!core.contacts_available());
        assert_eq!(code_of(core.presented_name()), u);
        assert_eq!(code_of(core.set_presented_name("Alex".into())), u);
        assert_eq!(
            code_of(core.start_contact_invite(VerificationLevelKind::InPerson)),
            u
        );
        assert_eq!(
            code_of(core.join_contact("4821-crayon-renard".into(), VerificationLevelKind::Remote)),
            u
        );
        assert_eq!(code_of(core.publish_device_set()), u);
        assert_eq!(code_of(core.refresh_contacts()), u);
        assert_eq!(code_of(core.refresh_contact_devices(peer.clone())), u);
        assert_eq!(code_of(core.list_contacts()), u);
        assert_eq!(code_of(core.contact(peer.clone())), u);
        assert_eq!(code_of(core.recent_contacts(5)), u);
        assert_eq!(code_of(core.touch_contact(peer.clone())), u);
        assert_eq!(code_of(core.rename_contact(peer.clone(), "Léa".into())), u);
        assert_eq!(code_of(core.set_favourite(peer.clone(), true)), u);
        assert_eq!(
            code_of(core.confirm_contact_device(peer.clone(), vec![1; 32])),
            u
        );
        assert_eq!(code_of(core.remove_contact(peer.clone())), u);
        assert_eq!(code_of(core.block_contact(peer.clone())), u);
        assert_eq!(code_of(core.unblock_contact(peer.clone())), u);
        assert_eq!(code_of(core.send_offer(peer.clone(), draft())), u);
        if demo {
            // The demo core never reaches the engine. On a real core the engine checks the item
            // first (a hidden or not a file item answers its own code) and the relay then.
            assert_eq!(
                code_of(core.send_item_to_contact(peer.clone(), "item".into())),
                u
            );
        }
        assert_eq!(code_of(core.withdraw_offer(peer.clone())), u);
        assert_eq!(code_of(core.list_outgoing_offers(None)), u);
        assert_eq!(code_of(core.outgoing_offer(peer.clone())), u);
        assert_eq!(code_of(core.dismiss_outgoing_offer(peer.clone())), u);
        assert_eq!(code_of(core.sync_inbox()), u);
        assert_eq!(code_of(core.list_requests()), u);
        assert_eq!(code_of(core.request(peer.clone())), u);
        assert_eq!(code_of(core.accept_offer(peer.clone(), true)), u);
        assert_eq!(code_of(core.refuse_offer(peer.clone())), u);
        assert_eq!(code_of(core.dismiss_request(peer)), u);
    }

    #[test]
    fn a_relay_without_contacts_answers_unavailable_through_the_bindings() {
        let w = World::new(2, 2);
        let core = RustTomiCore::with_engine(w.nodes[0].engine.clone());
        assert!(core.is_paired());
        core.sync(None).unwrap();
        every_call_is_unavailable(&core, false);
        // An item that is no contact's has no provenance, and asking needs no feature.
        let id = core
            .enqueue(super::super::FfiDraft {
                id: None,
                title: Some("t".into()),
                text: None,
                url: Some("https://example.org".into()),
                attachments: vec![],
                secret: false,
                expires_at_ms: None,
                read_policy: super::super::ReadPolicyKind::Normal,
            })
            .unwrap();
        assert_eq!(core.item_provenance(id).unwrap(), None);
        assert!(matches!(
            core.item_provenance("00000000-0000-4000-8000-000000000000".into()),
            Err(TomiError::InvalidInput { .. })
        ));
    }

    #[cfg(feature = "demo")]
    #[test]
    fn the_demo_core_answers_unavailable_and_makes_nothing_up() {
        let dir = tempfile::tempdir().unwrap();
        let core = RustTomiCore::open_demo(super::super::DemoConfig {
            files_dir: dir.path().join("demo").to_string_lossy().into_owned(),
            assets_dir: None,
            platform: "android".into(),
            app_version: "0.0.0".into(),
            device_name: "Demo".into(),
            start_paired: true,
        })
        .unwrap();
        assert!(core.is_demo());
        every_call_is_unavailable(&core, true);
        // The demo items come from no contact.
        let first = core.items().unwrap().into_iter().next().unwrap();
        assert_eq!(core.item_provenance(first.id).unwrap(), None);
    }
}
