//! The contacts of the core behind [`ContactsCore`]: `tomi_core::runtime` (the exchange of two
//! people, their contacts, the offers they send each other) mapped one to one onto the shapes of
//! [`crate::contacts`].
//!
//! This file adapts, it never decides: no crypto, no protocol. What it owns is what the native
//! host has to add to the engine, and what the UniFFI layer of the other platforms
//! (`crates/core/src/ffi/contacts.rs`) adds there:
//!
//! * the demo space has no contacts: every call answers `Unavailable` and nothing is made up;
//! * the engine's blocking calls run off the async threads; a call that creates something at the
//!   relay (an exchange, an offer, an acceptance) runs to its end even if the window that made it
//!   goes away (a dropped future never stops a blocking task);
//! * the exchange session stays here: the window holds an opaque id, one exchange runs at a time,
//!   and starting another ends the first;
//! * the failures of the engine become [`ContactFailure`]s, with the stable names of the
//!   `ContactError` codes (`match` on the enum itself: a new code breaks the build here);
//! * an offer says whether it is hidden, as the app said it, and goes to the core by the call that
//!   matches: the core refuses hidden content by the ordinary one (`secret_not_allowed`) and an
//!   ordinary item by the hidden one. The core does not know the folder of the opened files
//!   ([`OPEN_DIR`]), which is this host's: a file of a hidden item in there is refused here in an
//!   ordinary offer ([`is_opened_from_refused`]). An offer carries no MIME type nor
//!   thumbnail; the thumbnail of a received image is made here when it is accepted, from its
//!   decrypted bytes in memory (`crate::files::thumbnail_from_bytes`, never a file on the disk);
//! * a device of a contact is named by its fingerprint: the key stays here;
//! * a name or a code is content (golden rule 3): nothing in this file prints, logs or writes
//!   one, the code of a typed link is wiped as soon as it is read, and the codes of an exchange
//!   leave only as [`SecretText`].
//!
//! The views of the engine derive `Debug` (the engine's own tests need it) and hold names and
//! codes: they are converted at once and never formatted.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use tomi_core::contacts::{
    ItemProvenance, OfferMessage as CoreMessage, OfferState as CoreOfferState,
    VerificationLevel as CoreLevel,
};
use tomi_core::pairing::contact::ContactPrompt;
use tomi_core::runtime::{
    ContactConfirm, ContactExchange as CoreExchange, ContactState, ContactView,
    ExchangePhase as CorePhase, InboxReport as CoreReport, OfferDraft, OutgoingOfferView,
    RequestStatus as CoreStatus, RequestView,
};
use tomi_core::ContactError;
use zeroize::Zeroizing;

use super::*;
use crate::contacts::{
    Contact, ContactDevice, ContactFailure, ContactLinkState, ContactRequest, ContactsCore,
    ExchangePhase, ExchangePrompt, ExchangeView, InboxReport, OfferFile, OfferMessage, OfferState,
    OutgoingOffer, Provenance, RequestFile, RequestPreview, RequestSender, RequestStatus,
    VerificationLevel,
};
use crate::qr;
use crate::secret::SecretText;

// ---------------------------------------------------------------- the exchange in flight

/// The exchange this PC runs, if any.
#[derive(Default)]
pub(super) struct ExchangeSlot(Mutex<Option<Running>>);

struct Running {
    id: String,
    mode: VerificationLevel,
    session: Arc<CoreExchange>,
    /// The engine the session was started on: its clock is the one the countdown reads.
    engine: Arc<Engine>,
}

impl ExchangeSlot {
    fn take(&self) -> Option<Running> {
        lock(&self.0).take()
    }

    /// The session named `id`, and what its view needs.
    fn find(
        &self,
        id: &str,
    ) -> Result<(Arc<CoreExchange>, VerificationLevel, Arc<Engine>), ContactFailure> {
        match lock(&self.0).as_ref() {
            Some(r) if r.id == id => Ok((r.session.clone(), r.mode, r.engine.clone())),
            // Another window started an exchange since, or this one is over.
            _ => Err(ContactFailure::Cancelled),
        }
    }

    /// The exchange `id` is over (done, failed, cancelled): the slot is free again. Another one
    /// that started meanwhile is left alone.
    fn finish(&self, id: &str) {
        let mut slot = lock(&self.0);
        if slot.as_ref().is_some_and(|r| r.id == id) {
            *slot = None;
        }
    }
}

// ---------------------------------------------------------------- mapping

fn ms(t: u64) -> i64 {
    i64::try_from(t).unwrap_or(i64::MAX)
}

fn to_level(l: CoreLevel) -> VerificationLevel {
    match l {
        CoreLevel::InPerson => VerificationLevel::InPerson,
        CoreLevel::Remote => VerificationLevel::Remote,
    }
}

fn from_level(l: VerificationLevel) -> CoreLevel {
    match l {
        VerificationLevel::InPerson => CoreLevel::InPerson,
        VerificationLevel::Remote => CoreLevel::Remote,
    }
}

fn to_phase(p: CorePhase) -> ExchangePhase {
    match p {
        CorePhase::AwaitPeer => ExchangePhase::AwaitPeer,
        CorePhase::Verify => ExchangePhase::Verify,
        CorePhase::AwaitConfirmation => ExchangePhase::AwaitConfirmation,
        CorePhase::Completing => ExchangePhase::Completing,
        CorePhase::Done => ExchangePhase::Done,
        CorePhase::Cancelled => ExchangePhase::Cancelled,
        CorePhase::Failed => ExchangePhase::Failed,
    }
}

fn to_request_status(s: CoreStatus) -> RequestStatus {
    match s {
        CoreStatus::Pending => RequestStatus::Pending,
        CoreStatus::Accepting => RequestStatus::Accepting,
        CoreStatus::Accepted => RequestStatus::Accepted,
        CoreStatus::Refused => RequestStatus::Refused,
        CoreStatus::Rejected => RequestStatus::Rejected,
        CoreStatus::Expired => RequestStatus::Expired,
    }
}

fn to_offer_state(s: CoreOfferState) -> OfferState {
    match s {
        CoreOfferState::Uploading => OfferState::Uploading,
        CoreOfferState::Pending => OfferState::Pending,
        CoreOfferState::Accepted => OfferState::Accepted,
        CoreOfferState::NotAccepted => OfferState::NotAccepted,
        CoreOfferState::Withdrawn => OfferState::Withdrawn,
        CoreOfferState::Failed => OfferState::Failed,
    }
}

/// A contact as the window shows it. A removed link is never listed: `None`. The key of a device
/// stays behind.
pub(super) fn to_contact(v: ContactView) -> Option<Contact> {
    let can_send = v.can_send();
    let can_send_hidden = v.can_send_hidden();
    let state = match v.state {
        ContactState::Active => ContactLinkState::Active,
        ContactState::Suspended => ContactLinkState::Suspended,
        ContactState::Removed => return None,
    };
    Some(Contact {
        peer_space_id: v.peer_space_id,
        petname: v.petname,
        presented_name: v.presented_name,
        state,
        level: v.level.map(to_level),
        favourite: v.favourite,
        blocked: v.blocked,
        last_used: v.last_used_ms.map(ms),
        safety_code: crate::contacts::SafetyCode::new(v.safety_code),
        devices: v
            .devices
            .into_iter()
            .map(|d| ContactDevice {
                fingerprint: d.fingerprint,
                capable: d.contact_capable,
                confirmed: d.confirmed,
            })
            .collect(),
        needs_verification: v.needs_verification,
        can_send,
        can_send_hidden,
    })
}

/// The contact of a call that answers with one (it was there a moment ago, or it is gone).
fn contact_of(v: ContactView) -> Result<Contact, ContactFailure> {
    to_contact(v).ok_or(ContactFailure::ContactNotFound)
}

/// What the user compares, once the other person said hello. The 6 digits leave as a
/// [`SecretText`]; the key of the other person's anchor does not leave at all.
fn to_prompt(p: ContactPrompt) -> ExchangePrompt {
    ExchangePrompt {
        verification_code: SecretText::new(p.sas.grouped()),
        display_name: p.display_name(),
        safety_code: crate::contacts::SafetyCode::new(p.safety_code),
        level: to_level(p.level),
        reverify: p.reverify,
        full_code_required: p.full_code_required,
        peer_space_id: uuid::Uuid::from_bytes(p.peer_space_id)
            .hyphenated()
            .to_string(),
        peer_device_count: u32::try_from(p.peer_device_count).unwrap_or(u32::MAX),
    }
}

/// The message the engine takes, and the one it gives back: the screens hold the text they show and
/// whether it is Markdown, the engine the text of an item (`plain`, `markdown`, `source_format`).
fn to_core_message(m: OfferMessage) -> CoreMessage {
    CoreMessage::from_shown(m.title, m.text, m.markdown, m.url)
}

fn to_message(m: CoreMessage) -> OfferMessage {
    let (text, markdown) = m.shown_text();
    OfferMessage {
        title: m.title,
        text,
        markdown,
        url: m.url,
    }
}

/// The draft the engine takes. `secret` goes as the app said it: the engine checks that it goes by the
/// call that matches. An offer carries no MIME type and no thumbnail (`contacts-v1.md` §6.6).
pub(super) fn to_offer_draft(
    files: Vec<OfferFile>,
    message: OfferMessage,
    keep_secs: Option<u64>,
    secret: bool,
) -> OfferDraft {
    OfferDraft {
        files: files
            .into_iter()
            .map(|f| DraftAttachment {
                path: f.path,
                name: f.name,
                mime: "application/octet-stream".into(),
                thumbnail: None,
            })
            .collect(),
        message: to_core_message(message),
        keep_secs,
        secret,
    }
}

/// Whether `path` is the copy "Open" made (`named_copy`, `open\<item id>_<slot>\<name>`) of a file of
/// an item that must not go to a contact this way: an "after reading" one never does, a hidden one only
/// in a `hidden` offer. The item is asked again, now; one that is gone or cannot be read is not known
/// to be fine, so its copy is refused too. Any other file of this PC is not recognised, a copy the
/// person saved elsewhere included.
fn is_opened_from_refused(engine: &Engine, open_dir: &Path, path: &Path, hidden: bool) -> bool {
    let (Ok(open_dir), Ok(path)) = (std::fs::canonicalize(open_dir), std::fs::canonicalize(path))
    else {
        // No opened copy at all, or no such file (the core says so).
        return false;
    };
    let Ok(inside) = path.strip_prefix(&open_dir) else {
        return false;
    };
    let item = inside
        .components()
        .next()
        .and_then(|folder| folder.as_os_str().to_str())
        .and_then(|folder| folder.rsplit_once('_'))
        .and_then(|(item_id, _)| engine.get_item(item_id).ok().flatten());
    !item.is_some_and(|i| {
        i.read_policy == tomi_core::ReadPolicy::UntilExpiry
            && matches!(i.content, ItemContentView::Readable { secret, .. } if hidden || !secret)
    })
}

/// The thumbnail of an image a contact sent, made when it is accepted from its decrypted bytes, in
/// memory: the same framing and budget as the thumbnails of the files this PC sends. `None` for
/// anything that is not an image or cannot be decoded (the core keeps the file, without one).
fn make_thumbnail(mime: &str, data: &[u8]) -> Option<tomi_core::Thumbnail> {
    if !mime.starts_with("image/") {
        return None;
    }
    let (data, mime) = crate::files::thumbnail_from_bytes(data)?;
    Some(tomi_core::Thumbnail {
        mime: mime.to_owned(),
        data,
    })
}

fn to_outgoing_offer(o: OutgoingOfferView) -> OutgoingOffer {
    OutgoingOffer {
        offer_id: o.offer_id,
        peer_space_id: o.peer_space_id,
        state: to_offer_state(o.state),
        created_at: ms(o.created_at_ms),
        changed_at: ms(o.at_ms),
        expires_at: ms(o.expires_at_ms),
        file_count: o.n_files,
        total_bytes: o.total_bytes,
        names: o.names,
        sizes: o.sizes,
        message: OfferMessage {
            title: o.title,
            text: o.text,
            markdown: o.markdown,
            url: o.url,
        },
        has_message: o.has_message,
        withdrawable: o.withdrawable,
        dismissable: o.dismissable,
        hidden: o.hidden,
    }
}

fn to_request(r: RequestView) -> ContactRequest {
    ContactRequest {
        offer_id: r.offer_id,
        from: r.contact.map(|c| RequestSender {
            peer_space_id: c.peer_space_id,
            petname: c.petname,
            level: c.level.map(to_level),
        }),
        status: to_request_status(r.status),
        received_at: ms(r.received_at_ms),
        expires_at: ms(r.expires_at_ms),
        handled_elsewhere: r.handled_elsewhere,
        reason: r.reason,
        item_id: r.item_id,
        preview: r.preview.map(|p| RequestPreview {
            message: to_message(p.message),
            files: p
                .names
                .into_iter()
                .zip(p.sizes)
                .map(|(name, size)| RequestFile { name, size })
                .collect(),
            file_count: u32::try_from(p.count).unwrap_or(u32::MAX),
            total_bytes: p.total_bytes,
            keep_suggestion_secs: p.keep_secs,
            hidden: p.hidden,
            has_executable: p.has_executable,
        }),
    }
}

fn to_inbox_report(r: CoreReport) -> InboxReport {
    InboxReport {
        new_requests: r.new_requests,
        rejected: r.rejected,
        replayed: r.replayed,
        closed: r.closed,
        offline: r.offline,
        failed: r.failed,
    }
}

/// Where an accepted item came from. Also what [`super::to_item`] puts on a feed item.
pub(super) fn to_provenance(p: ItemProvenance) -> Provenance {
    Provenance {
        peer_space_id: p.peer_space_id,
        petname: p.petname,
        level: to_level(p.level),
        accepted_at: ms(p.at_ms),
    }
}

// ---------------------------------------------------------------- failures

/// What the engine's failure of a contacts call means for the person. `invalid_input` is what an
/// `InvalidInput` means for the call: an unreadable code for a join, an unexpected state ("not the
/// moment", an unknown item, a keep time out of range...) anywhere else.
///
/// The exchange keeps the codes of the pairing (`pairing_expired`...), which are the same here.
/// The failures of the network, the storage and the relay keep their meaning.
pub(super) fn failure_of(e: Failure, invalid_input: ContactFailure) -> ContactFailure {
    match e {
        Failure::Contact(c) => contact_failure(c),
        Failure::PairingExpired => ContactFailure::Expired,
        Failure::PairingTaken => ContactFailure::Taken,
        Failure::PairingCancelled => ContactFailure::Cancelled,
        // Deliberately the same as a wrong code (`contacts-v1.md` §11.1).
        Failure::PairingFailed => ContactFailure::WrongCode,
        Failure::PairingUnsupported => ContactFailure::UpdateRequired,
        Failure::Network { .. } => ContactFailure::Network,
        Failure::Relay { status, code } => relay_failure(status, &code),
        // The reason is the Debug form of the core's `Blocked` ("UpdateRequired { .. }",
        // "Revoked", "NotFound"...).
        Failure::Blocked { reason } => {
            if reason.starts_with("UpdateRequired") {
                ContactFailure::UpdateRequired
            } else {
                ContactFailure::DeviceBlocked
            }
        }
        // This PC is in no space (any more): there are no contacts to speak of.
        Failure::InvalidInput { reason } if reason.contains("not provisioned") => {
            ContactFailure::Unavailable
        }
        Failure::InvalidInput { .. } => invalid_input,
        _ => ContactFailure::Unexpected,
    }
}

fn relay_failure(status: u16, code: &str) -> ContactFailure {
    if status == 429 || status >= 500 {
        return ContactFailure::Network;
    }
    match code {
        "channel_limit" => ContactFailure::ChannelLimit,
        "update_required" | "format_unsupported" => ContactFailure::UpdateRequired,
        _ => ContactFailure::Unexpected,
    }
}

/// One arm per code of the engine: a code it adds does not compile until someone decides what it
/// means for the person. The offers the core rejects on arrival (`offer_*` of the first group) are
/// recorded on the request and never returned to a call; they read as an unexpected failure if one
/// ever is.
fn contact_failure(c: ContactError) -> ContactFailure {
    match c {
        ContactError::ContactsUnavailable => ContactFailure::Unavailable,
        ContactError::PresentedNameRequired => ContactFailure::PresentedNameRequired,
        ContactError::ExchangeBusy => ContactFailure::ExchangeBusy,
        ContactError::SelfLink => ContactFailure::SelfLink,
        ContactError::DeviceSetTooLarge | ContactError::TooManyRecipientDevices => {
            ContactFailure::TooManyDevices
        }
        ContactError::ContactBlocked => ContactFailure::ContactBlocked,
        ContactError::FullCodeRequired => ContactFailure::FullCodeRequired,
        // One answer for a removed, blocked or unknown contact, a refusal and an offer that
        // ended: the sender never learns which.
        ContactError::NotAccepted => ContactFailure::NotAccepted,
        ContactError::ContactSuspended => ContactFailure::Suspended,
        ContactError::NoConfirmedRecipient => ContactFailure::NoConfirmedRecipient,
        ContactError::RecipientNotCapable => ContactFailure::RecipientNotCapable,
        ContactError::OfferTooLarge => ContactFailure::TooLarge,
        ContactError::OfferLimit => ContactFailure::OfferLimit,
        ContactError::InboxFull => ContactFailure::InboxFull,
        ContactError::SecretNotAllowed => ContactFailure::HiddenNotAllowed,
        ContactError::HiddenNotSupported => ContactFailure::HiddenNotSupported,
        ContactError::OfferFilesOnly => ContactFailure::FilesOnly,
        ContactError::OfferClaimed => ContactFailure::Claimed,
        ContactError::OfferClosed => ContactFailure::Closed,
        ContactError::OfferNotFinished => ContactFailure::NotFinished,
        ContactError::OfferExpired => ContactFailure::OfferExpired,
        ContactError::OfferNotFound => ContactFailure::OfferNotFound,
        ContactError::OfferFileInvalid => ContactFailure::FileInvalid,
        ContactError::ContactNotFound => ContactFailure::ContactNotFound,
        ContactError::UploadExpired | ContactError::StagingLost => ContactFailure::SendInterrupted,
        ContactError::OfferMalformed
        | ContactError::OfferUnsupported
        | ContactError::OfferNotForLink
        | ContactError::OfferNotForMe
        | ContactError::OfferDecryptionFailed
        | ContactError::OfferSecretRefused
        | ContactError::OfferBlobMismatch
        | ContactError::OfferStale
        | ContactError::OfferReplayed
        | ContactError::OfferSenderUnknown
        | ContactError::OfferSignatureInvalid => ContactFailure::Unexpected,
    }
}

/// How long an exchange waits before it asks the relay again after a transient failure (the network,
/// a relay that is busy or down): the session is alive after such an error, and a PC that changes
/// network in the middle of a long poll must not cost the person a new code.
const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];

/// Runs a blocking call of an exchange and calls it again after a transient failure, a few times,
/// waiting 1 s, 2 s and 4 s on this (background) thread. Any other failure, the last transient one,
/// and a cancellation (`cancelled`, read between two tries) are returned. `sleep` waits one slice.
fn retrying_transient<T>(
    delays: &[Duration],
    cancelled: impl Fn() -> bool,
    sleep: impl Fn(Duration),
    mut call: impl FnMut() -> Result<T, Failure>,
) -> Result<T, Failure> {
    let mut attempt = 0;
    loop {
        match call() {
            Ok(v) => return Ok(v),
            Err(e) => {
                if !is_transient(&e) || attempt >= delays.len() || cancelled() {
                    return Err(e);
                }
                // In slices, so that a cancellation is heard within a moment.
                let mut left = delays[attempt];
                attempt += 1;
                while !left.is_zero() && !cancelled() {
                    let slice = left.min(Duration::from_millis(100));
                    sleep(slice);
                    left -= slice;
                }
            }
        }
    }
}

/// The exchange was cancelled (here, or by the other person).
fn is_cancelled(session: &CoreExchange) -> bool {
    matches!(session.phase(), CorePhase::Cancelled)
}

// ---------------------------------------------------------------- the adapter

impl RealCore {
    /// The engine a contacts call goes to. The demo space has no contacts: every call answers
    /// `Unavailable` and nothing is made up. So does a PC that is in no space.
    fn contacts_engine(&self) -> Result<Arc<Engine>, ContactFailure> {
        if self.is_demo() {
            return Err(ContactFailure::Unavailable);
        }
        let engine = self.current().ok_or(ContactFailure::Unavailable)?;
        if !engine.is_provisioned() {
            return Err(ContactFailure::Unavailable);
        }
        Ok(engine)
    }

    /// Runs a blocking contacts call of the engine off the async threads. The task runs to its end
    /// even if the caller goes away.
    async fn contacts_call<T: Send + 'static>(
        &self,
        invalid_input: ContactFailure,
        f: impl FnOnce(&Arc<Engine>) -> Result<T, Failure> + Send + 'static,
    ) -> Result<T, ContactFailure> {
        let engine = self.contacts_engine()?;
        tokio::task::spawn_blocking(move || f(&engine))
            .await
            .map_err(|_| ContactFailure::Unexpected)?
            .map_err(|e| failure_of(e, invalid_input))
    }

    /// [`contacts_call`](Self::contacts_call) for a list: empty while the contacts are not
    /// available (the relay has not the feature, the demo, no space).
    async fn contacts_list<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Arc<Engine>) -> Result<Vec<T>, Failure> + Send + 'static,
    ) -> Result<Vec<T>, ContactFailure> {
        let listed = self
            .contacts_call(ContactFailure::Unexpected, move |e| {
                if e.contacts_available() {
                    f(e)
                } else {
                    Ok(Vec::new())
                }
            })
            .await;
        match listed {
            Err(ContactFailure::Unavailable) => Ok(Vec::new()),
            other => other,
        }
    }

    /// The windows read the contacts again: a decision taken here (an acceptance, a rename, an offer
    /// sent...) reaches them through the bridge like a change of the core does.
    fn contacts_changed(&self) {
        self.changed.notify_one();
    }

    /// What the window sees of an exchange now.
    fn exchange_view_of(
        id: &str,
        mode: VerificationLevel,
        session: &CoreExchange,
        engine: &Engine,
    ) -> ExchangeView {
        // The code and the link are secrets: held in memory that is wiped, and the link only goes
        // as the drawing of its QR code.
        let code = session.code().map(SecretText::new);
        let link = session.qr().map(Zeroizing::new);
        let remaining = session
            .expires_at_ms()
            .saturating_sub(engine.server_now_ms())
            .max(0);
        ExchangeView {
            id: id.to_owned(),
            mode,
            phase: to_phase(session.phase()),
            expires_at: code.is_some().then(|| now_ms().saturating_add(remaining)),
            qr: link.and_then(|l| qr::encode(&l)),
            code,
        }
    }

    /// Registers a session that was just started and returns what the window shows. Ends the one
    /// that was open before (the window of that one reads "cancelled").
    async fn register_exchange(
        &self,
        mode: VerificationLevel,
        session: Arc<CoreExchange>,
        engine: Arc<Engine>,
    ) -> ExchangeView {
        let id = uuid::Uuid::new_v4().to_string();
        let view = Self::exchange_view_of(&id, mode, &session, &engine);
        let old = lock(&self.exchange.0).replace(Running {
            id,
            mode,
            session,
            engine,
        });
        if let Some(old) = old {
            Self::cancel_running(old).await;
        }
        view
    }

    /// Closes the channel of an exchange at the relay and wipes its session. Off the async threads:
    /// it speaks to the relay.
    async fn cancel_running(running: Running) {
        let _ = tokio::task::spawn_blocking(move || running.session.cancel()).await;
    }

    /// The app quits: an exchange in progress is cancelled (its channel closed if the relay answers
    /// within a moment), so that no code stays valid for a window that is gone.
    pub(super) fn cancel_exchange_at_exit(&self) {
        let Some(running) = self.exchange.take() else {
            return;
        };
        let (done, wait) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            running.session.cancel();
            let _ = done.send(());
        });
        let _ = wait.recv_timeout(Duration::from_secs(1));
    }
}

#[async_trait]
impl ContactsCore for RealCore {
    fn available(&self) -> bool {
        self.contacts_engine().is_ok_and(|e| e.contacts_available())
    }

    async fn list(&self) -> Result<Vec<Contact>, ContactFailure> {
        let views = self.contacts_list(|e| e.list_contacts()).await?;
        Ok(views.into_iter().filter_map(to_contact).collect())
    }

    async fn requests(&self) -> Result<Vec<ContactRequest>, ContactFailure> {
        let views = self.contacts_list(|e| e.list_requests()).await?;
        Ok(views.into_iter().map(to_request).collect())
    }

    async fn outgoing_offers(&self) -> Result<Vec<OutgoingOffer>, ContactFailure> {
        let views = self.contacts_list(|e| e.list_outgoing_offers(None)).await?;
        Ok(views.into_iter().map(to_outgoing_offer).collect())
    }

    async fn presented_name(&self) -> Result<Option<String>, ContactFailure> {
        match self
            .contacts_call(ContactFailure::Unexpected, |e| e.presented_name())
            .await
        {
            Ok(name) => Ok(Some(name)),
            Err(ContactFailure::PresentedNameRequired) => Ok(None),
            Err(e) => Err(e),
        }
    }

    async fn set_presented_name(&self, name: &str) -> Result<(), ContactFailure> {
        let name = name.to_owned();
        self.contacts_call(ContactFailure::Unexpected, move |e| {
            e.set_presented_name(&name)
        })
        .await
    }

    async fn start_invite(&self, mode: VerificationLevel) -> Result<ExchangeView, ContactFailure> {
        // The exchange of another window, if any, ends first: the engine runs one at a time.
        if let Some(old) = self.exchange.take() {
            Self::cancel_running(old).await;
        }
        let engine = self.contacts_engine()?;
        let level = from_level(mode);
        let session = self
            .contacts_call(ContactFailure::Unexpected, move |e| {
                e.start_contact_invite(level)
            })
            .await?;
        Ok(self.register_exchange(mode, session, engine).await)
    }

    async fn join(
        &self,
        code_or_link: &str,
        mode: VerificationLevel,
    ) -> Result<ExchangeView, ContactFailure> {
        // The code is a secret: wiped from memory as soon as the engine has read it.
        let input = Zeroizing::new(code_or_link.to_owned());
        if let Some(old) = self.exchange.take() {
            Self::cancel_running(old).await;
        }
        let engine = self.contacts_engine()?;
        let level = from_level(mode);
        // An input that cannot be read consumed nothing: the user fixes the typo and retries.
        let session = self
            .contacts_call(ContactFailure::InvalidCode, move |e| {
                e.join_contact(&input, level)
            })
            .await?;
        Ok(self.register_exchange(mode, session, engine).await)
    }

    fn exchange_view(&self, id: &str) -> Result<ExchangeView, ContactFailure> {
        let (session, mode, engine) = self.exchange.find(id)?;
        Ok(Self::exchange_view_of(id, mode, &session, &engine))
    }

    async fn exchange_await_peer(&self, id: &str) -> Result<ExchangePrompt, ContactFailure> {
        let (session, _, _) = self.exchange.find(id)?;
        let waited = tokio::task::spawn_blocking(move || {
            retrying_transient(
                &RETRY_DELAYS,
                || is_cancelled(&session),
                std::thread::sleep,
                || session.wait_for_peer(),
            )
        })
        .await
        .map_err(|_| ContactFailure::Unexpected)?;
        match waited {
            Ok(prompt) => Ok(to_prompt(prompt)),
            Err(e) => {
                // The code ran out, the other person left, the network failed for good: over.
                self.exchange.finish(id);
                Err(failure_of(e, ContactFailure::Unexpected))
            }
        }
    }

    async fn exchange_confirm(
        &self,
        id: &str,
        petname: Option<&str>,
        full_code_compared: bool,
    ) -> Result<(), ContactFailure> {
        let (session, _, _) = self.exchange.find(id)?;
        let confirm = ContactConfirm {
            petname: petname.map(str::to_owned),
            full_code_compared,
        };
        let confirmed = tokio::task::spawn_blocking(move || session.confirm(confirm))
            .await
            .map_err(|_| ContactFailure::Unexpected)?;
        match confirmed {
            Ok(()) => Ok(()),
            Err(e) => {
                // The session is still usable after a full code that was not compared and after a
                // name that cannot be kept: both are refused before anything is sent.
                // A network failure does not undo it either: the engine kept this side's confirmation and
                // sends it later, so the exchange goes on (`exchange_await_done` waits for the link).
                let usable = is_transient(&e)
                    || matches!(
                        e,
                        Failure::InvalidInput { .. }
                            | Failure::Contact(ContactError::FullCodeRequired)
                    );
                if !usable {
                    self.exchange.finish(id);
                }
                Err(failure_of(e, ContactFailure::Unexpected))
            }
        }
    }

    async fn exchange_await_done(&self, id: &str) -> Result<Contact, ContactFailure> {
        let (session, _, _) = self.exchange.find(id)?;
        let done = tokio::task::spawn_blocking(move || {
            retrying_transient(
                &RETRY_DELAYS,
                || is_cancelled(&session),
                std::thread::sleep,
                || session.wait_done(),
            )
        })
        .await
        .map_err(|_| ContactFailure::Unexpected)?;
        self.exchange.finish(id);
        match done {
            Ok(view) => {
                self.contacts_changed();
                contact_of(view)
            }
            Err(e) => Err(failure_of(e, ContactFailure::Unexpected)),
        }
    }

    async fn exchange_cancel(&self, id: &str) {
        let running = {
            let mut slot = lock(&self.exchange.0);
            if slot.as_ref().is_some_and(|r| r.id == id) {
                slot.take()
            } else {
                None
            }
        };
        if let Some(running) = running {
            Self::cancel_running(running).await;
        }
    }

    async fn contact(&self, peer: &str) -> Result<Contact, ContactFailure> {
        let peer = peer.to_owned();
        let view = self
            .contacts_call(ContactFailure::Unexpected, move |e| e.contact(&peer))
            .await?;
        contact_of(view)
    }

    async fn recent(&self, limit: usize) -> Result<Vec<Contact>, ContactFailure> {
        let views = self
            .contacts_call(ContactFailure::Unexpected, move |e| {
                e.recent_contacts(limit.clamp(1, 50))
            })
            .await?;
        Ok(views.into_iter().filter_map(to_contact).collect())
    }

    async fn rename(&self, peer: &str, petname: &str) -> Result<Contact, ContactFailure> {
        let (peer, petname) = (peer.to_owned(), petname.to_owned());
        let view = self
            .contacts_call(ContactFailure::Unexpected, move |e| {
                e.rename_contact(&peer, &petname)
            })
            .await?;
        self.contacts_changed();
        contact_of(view)
    }

    async fn set_favourite(&self, peer: &str, favourite: bool) -> Result<Contact, ContactFailure> {
        let peer = peer.to_owned();
        let view = self
            .contacts_call(ContactFailure::Unexpected, move |e| {
                e.set_favourite(&peer, favourite)
            })
            .await?;
        self.contacts_changed();
        contact_of(view)
    }

    async fn refresh_all(&self) -> Result<(), ContactFailure> {
        self.contacts_call(ContactFailure::Unexpected, |e| e.refresh_contacts())
            .await?;
        self.contacts_changed();
        Ok(())
    }

    async fn refresh_devices(&self, peer: &str) -> Result<Contact, ContactFailure> {
        let peer = peer.to_owned();
        let view = self
            .contacts_call(ContactFailure::Unexpected, move |e| {
                e.refresh_contact_devices(&peer)
            })
            .await?;
        self.contacts_changed();
        contact_of(view)
    }

    async fn remove(&self, peer: &str) -> Result<(), ContactFailure> {
        let peer = peer.to_owned();
        let removed = self
            .contacts_call(ContactFailure::Unexpected, move |e| e.remove_contact(&peer))
            .await;
        // Also after a failure: the contact may be gone locally and not at the relay yet.
        self.contacts_changed();
        removed
    }

    async fn block(&self, peer: &str) -> Result<(), ContactFailure> {
        let peer = peer.to_owned();
        let blocked = self
            .contacts_call(ContactFailure::Unexpected, move |e| e.block_contact(&peer))
            .await;
        // The flag is set first: it is there even when the removal at the relay failed.
        self.contacts_changed();
        blocked
    }

    async fn unblock(&self, peer: &str) -> Result<(), ContactFailure> {
        let peer = peer.to_owned();
        self.contacts_call(ContactFailure::Unexpected, move |e| {
            e.unblock_contact(&peer)
        })
        .await?;
        self.contacts_changed();
        Ok(())
    }

    async fn send_offer(
        &self,
        peer: &str,
        files: Vec<OfferFile>,
        message: OfferMessage,
        keep_secs: Option<u64>,
        secret: bool,
    ) -> Result<String, ContactFailure> {
        let peer = peer.to_owned();
        let draft = to_offer_draft(files, message, keep_secs, secret);
        let open_dir = self.open_dir.clone();
        let sent = self
            .contacts_call(ContactFailure::Unexpected, move |e| {
                if draft
                    .files
                    .iter()
                    .any(|f| is_opened_from_refused(e, &open_dir, Path::new(&f.path), secret))
                {
                    return Err(Failure::Contact(ContactError::SecretNotAllowed));
                }
                if secret {
                    e.send_hidden_offer(&peer, draft)
                } else {
                    e.send_offer(&peer, draft)
                }
            })
            .await;
        // Also after a failure: an offer that stays "uploading" is in the list.
        self.contacts_changed();
        sent
    }

    async fn forward_item(
        &self,
        peer: &str,
        item_id: &str,
        hidden: bool,
    ) -> Result<String, ContactFailure> {
        let (peer, item_id) = (peer.to_owned(), item_id.to_owned());
        let sent = self
            .contacts_call(ContactFailure::Unexpected, move |e| {
                if hidden {
                    e.send_hidden_item_to_contact(&peer, &item_id)
                } else {
                    e.send_item_to_contact(&peer, &item_id)
                }
            })
            .await;
        self.contacts_changed();
        sent
    }

    async fn withdraw(&self, offer_id: &str) -> Result<(), ContactFailure> {
        let offer_id = offer_id.to_owned();
        let withdrawn = self
            .contacts_call(ContactFailure::Unexpected, move |e| {
                e.withdraw_offer(&offer_id)
            })
            .await;
        self.contacts_changed();
        withdrawn
    }

    async fn dismiss_offer(&self, offer_id: &str) -> Result<(), ContactFailure> {
        let offer_id = offer_id.to_owned();
        self.contacts_call(ContactFailure::Unexpected, move |e| {
            e.dismiss_outgoing_offer(&offer_id)
        })
        .await?;
        self.contacts_changed();
        Ok(())
    }

    async fn sync_inbox(&self) -> Result<InboxReport, ContactFailure> {
        let report = self
            .contacts_call(ContactFailure::Unexpected, |e| e.sync_inbox())
            .await?;
        self.contacts_changed();
        Ok(to_inbox_report(report))
    }

    async fn accept(&self, offer_id: &str, keep: bool) -> Result<String, ContactFailure> {
        let offer_id = offer_id.to_owned();
        let accepted = self
            .contacts_call(ContactFailure::Unexpected, move |e| {
                // The images get a thumbnail made here, from their bytes in memory.
                e.accept_offer_with(&offer_id, keep, Some(&make_thumbnail))
            })
            .await;
        // After a failure too: the request is pending again, the list says so.
        self.contacts_changed();
        accepted
    }

    async fn refuse(&self, offer_id: &str) -> Result<(), ContactFailure> {
        let offer_id = offer_id.to_owned();
        self.contacts_call(ContactFailure::Unexpected, move |e| {
            e.refuse_offer(&offer_id)
        })
        .await?;
        self.contacts_changed();
        Ok(())
    }

    async fn dismiss_request(&self, offer_id: &str) -> Result<(), ContactFailure> {
        let offer_id = offer_id.to_owned();
        self.contacts_call(ContactFailure::Unexpected, move |e| {
            e.dismiss_request(&offer_id)
        })
        .await?;
        self.contacts_changed();
        Ok(())
    }

    async fn item_provenance(&self, item_id: &str) -> Result<Option<Provenance>, ContactFailure> {
        let item_id = item_id.to_owned();
        match self
            .contacts_call(ContactFailure::Unexpected, move |e| {
                e.item_provenance(&item_id)
            })
            .await
        {
            Ok(p) => Ok(p.map(to_provenance)),
            // No contacts, no provenance: an item of a space that has none came from nobody.
            Err(ContactFailure::Unavailable) => Ok(None),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::real_core::tests::{
        core_with, engine_in, noop, readable, text_draft, view, Relay, StubRelay,
    };
    use tomi_core::runtime::{ContactDeviceView, RequestContact, RequestPreview as CorePreview};

    const PEER: &str = "11111111-1111-4111-8111-111111111111";

    fn device(byte: u8, capable: bool, confirmed: bool) -> ContactDeviceView {
        ContactDeviceView {
            ed25519: [byte; 32],
            fingerprint: format!("{byte:02X}{byte:02X} {byte:02X}{byte:02X} 0000 0000"),
            contact_capable: capable,
            receives_hidden: false,
            confirmed,
        }
    }

    fn contact_view(state: ContactState, devices: Vec<ContactDeviceView>) -> ContactView {
        ContactView {
            peer_space_id: PEER.into(),
            petname: "Lea Durand".into(),
            presented_name: "Lea D.".into(),
            state,
            level: Some(CoreLevel::InPerson),
            favourite: true,
            blocked: false,
            generation: 3,
            last_used_ms: Some(1_700_000_000_000),
            safety_code: "4821 7390 1156 0942 6638".into(),
            devices,
            needs_verification: false,
        }
    }

    /// A paired core over a relay that offers contacts (and nothing else), the relay having told.
    async fn core_with_contacts(dir: &std::path::Path) -> Arc<RealCore> {
        let stub = Arc::new(StubRelay::with_contacts(Relay::Accepts));
        let core = core_with(dir, stub, true);
        assert!(!core.available(), "no session told yet: nothing is offered");
        core.sync().await.unwrap();
        core
    }

    // ------------------------------------------------------------ the failures

    #[test]
    fn every_code_of_the_engine_means_something_to_the_window() {
        use ContactError as E;
        use ContactFailure as F;
        let table = [
            (E::OfferMalformed, F::Unexpected),
            (E::OfferUnsupported, F::Unexpected),
            (E::OfferNotForLink, F::Unexpected),
            (E::OfferNotForMe, F::Unexpected),
            (E::OfferDecryptionFailed, F::Unexpected),
            (E::OfferSecretRefused, F::Unexpected),
            (E::OfferBlobMismatch, F::Unexpected),
            (E::OfferStale, F::Unexpected),
            (E::OfferReplayed, F::Unexpected),
            (E::OfferSenderUnknown, F::Unexpected),
            (E::OfferSignatureInvalid, F::Unexpected),
            (E::OfferTooLarge, F::TooLarge),
            (E::TooManyRecipientDevices, F::TooManyDevices),
            (E::NoConfirmedRecipient, F::NoConfirmedRecipient),
            (E::SecretNotAllowed, F::HiddenNotAllowed),
            (E::HiddenNotSupported, F::HiddenNotSupported),
            (E::SelfLink, F::SelfLink),
            (E::DeviceSetTooLarge, F::TooManyDevices),
            (E::ContactSuspended, F::Suspended),
            (E::ContactNotFound, F::ContactNotFound),
            (E::ContactsUnavailable, F::Unavailable),
            (E::FullCodeRequired, F::FullCodeRequired),
            (E::ContactBlocked, F::ContactBlocked),
            (E::ExchangeBusy, F::ExchangeBusy),
            (E::PresentedNameRequired, F::PresentedNameRequired),
            (E::NotAccepted, F::NotAccepted),
            (E::RecipientNotCapable, F::RecipientNotCapable),
            (E::OfferLimit, F::OfferLimit),
            (E::InboxFull, F::InboxFull),
            (E::OfferClaimed, F::Claimed),
            (E::OfferClosed, F::Closed),
            (E::OfferNotFound, F::OfferNotFound),
            (E::OfferNotFinished, F::NotFinished),
            (E::OfferExpired, F::OfferExpired),
            (E::OfferFileInvalid, F::FileInvalid),
            (E::OfferFilesOnly, F::FilesOnly),
            (E::UploadExpired, F::SendInterrupted),
            (E::StagingLost, F::SendInterrupted),
        ];
        for (code, expected) in table {
            assert_eq!(
                failure_of(Failure::Contact(code), F::Unexpected),
                expected,
                "{}",
                code.code()
            );
            // A code of the engine is not something the input of the call can change.
            assert_eq!(
                failure_of(Failure::Contact(code), F::InvalidCode),
                expected,
                "{}",
                code.code()
            );
        }
    }

    #[test]
    fn a_transient_failure_is_tried_again_a_few_times_and_nothing_else_is() {
        use std::cell::{Cell, RefCell};
        let net = || Failure::Network { reason: "x".into() };
        let slept = RefCell::new(Vec::new());
        let sleep = |d: Duration| slept.borrow_mut().push(d);

        // Two failures, then it works: waited 1 s then 2 s, in slices of at most 100 ms.
        let calls = Cell::new(0);
        let r = retrying_transient(
            &RETRY_DELAYS,
            || false,
            sleep,
            || {
                calls.set(calls.get() + 1);
                if calls.get() < 3 {
                    Err(net())
                } else {
                    Ok(7)
                }
            },
        );
        assert_eq!(r.unwrap(), 7);
        assert_eq!(calls.get(), 3);
        let total: Duration = slept.borrow().iter().sum();
        assert_eq!(total, Duration::from_secs(3));
        assert!(slept
            .borrow()
            .iter()
            .all(|d| *d <= Duration::from_millis(100)));

        // Always failing: three more tries, then the failure comes back.
        calls.set(0);
        let r: Result<(), _> = retrying_transient(
            &RETRY_DELAYS,
            || false,
            |_| {},
            || {
                calls.set(calls.get() + 1);
                Err(net())
            },
        );
        assert!(matches!(r, Err(Failure::Network { .. })));
        assert_eq!(calls.get(), 4);

        // A failure that is not transient is returned at once, whatever it is.
        for e in [
            Failure::PairingExpired,
            Failure::PairingFailed,
            Failure::Contact(ContactError::FullCodeRequired),
            Failure::Blocked {
                reason: "Revoked".into(),
            },
            Failure::Relay {
                status: 409,
                code: "channel_limit".into(),
            },
        ] {
            calls.set(0);
            let r: Result<(), _> = retrying_transient(
                &RETRY_DELAYS,
                || false,
                |_| {},
                || {
                    calls.set(calls.get() + 1);
                    Err(e.clone())
                },
            );
            assert!(r.is_err());
            assert_eq!(calls.get(), 1, "{e:?}");
        }
        // A relay that is busy or down, and a busy local database, are tried again.
        for e in [
            Failure::Relay {
                status: 429,
                code: "rate_limited".into(),
            },
            Failure::Relay {
                status: 503,
                code: "unavailable".into(),
            },
            Failure::Storage {
                reason: "busy".into(),
            },
        ] {
            assert!(is_transient(&e), "{e:?}");
        }

        // A cancellation is heard between two tries and ends the waiting.
        calls.set(0);
        let r: Result<(), _> = retrying_transient(
            &RETRY_DELAYS,
            || calls.get() >= 1,
            |_| {},
            || {
                calls.set(calls.get() + 1);
                Err(net())
            },
        );
        assert!(r.is_err());
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn the_other_failures_of_the_engine_keep_their_meaning() {
        use ContactFailure as F;
        let f = |e| failure_of(e, F::Unexpected);
        let relay = |status, code: &str| Failure::Relay {
            status,
            code: code.into(),
        };
        // The exchange keeps the codes of the pairing.
        assert_eq!(f(Failure::PairingExpired), F::Expired);
        assert_eq!(f(Failure::PairingTaken), F::Taken);
        assert_eq!(f(Failure::PairingCancelled), F::Cancelled);
        assert_eq!(f(Failure::PairingUnsupported), F::UpdateRequired);
        // A wrong code and a failed key exchange are one and the same (`contacts-v1.md` §11.1).
        assert_eq!(f(Failure::PairingFailed), F::WrongCode);
        // The network, and a relay that is busy or down, are "try again".
        assert_eq!(f(Failure::Network { reason: "x".into() }), F::Network);
        assert_eq!(f(relay(429, "rate_limited")), F::Network);
        assert_eq!(f(relay(503, "unavailable")), F::Network);
        assert_eq!(f(relay(409, "channel_limit")), F::ChannelLimit);
        assert_eq!(f(relay(426, "update_required")), F::UpdateRequired);
        assert_eq!(f(relay(400, "format_unsupported")), F::UpdateRequired);
        assert_eq!(f(relay(422, "validation_failed")), F::Unexpected);
        // A device that cannot use the relay any more.
        let blocked = |reason: &str| Failure::Blocked {
            reason: reason.into(),
        };
        assert_eq!(f(blocked("UpdateRequired { .. }")), F::UpdateRequired);
        assert_eq!(f(blocked("Revoked")), F::DeviceBlocked);
        assert_eq!(f(blocked("NotFound")), F::DeviceBlocked);
        // A PC in no space has no contacts.
        let input = |reason: &str| Failure::InvalidInput {
            reason: reason.into(),
        };
        assert_eq!(f(input("device not provisioned")), F::Unavailable);
        // What an input that is refused means depends on the call: an unreadable code for a join...
        assert_eq!(
            failure_of(input("not a code"), F::InvalidCode),
            F::InvalidCode
        );
        // ... and an unexpected state for every other one.
        assert_eq!(f(input("keep time out of range")), F::Unexpected);
        assert_eq!(
            failure_of(input("device not provisioned"), F::InvalidCode),
            F::Unavailable
        );
        // Storage, internal errors and anything the app has no sentence for.
        assert_eq!(f(Failure::Storage { reason: "x".into() }), F::Unexpected);
        assert_eq!(f(Failure::Internal { reason: "x".into() }), F::Unexpected);
        assert_eq!(f(Failure::DecryptionFailed), F::Unexpected);
        assert_eq!(f(Failure::InvalidSignature), F::Unexpected);
        assert_eq!(f(Failure::RelayNotConfigured), F::Unexpected);
    }

    // ------------------------------------------------------------ the shapes

    #[test]
    fn a_contact_of_the_engine_reaches_the_window_without_a_key() {
        let devices = vec![
            device(1, true, true),
            device(2, true, false),
            device(3, false, true),
        ];
        let c = to_contact(contact_view(ContactState::Active, devices.clone())).unwrap();
        assert_eq!(c.peer_space_id, PEER);
        assert_eq!(c.petname, "Lea Durand");
        assert_eq!(c.presented_name, "Lea D.");
        assert_eq!(c.state, ContactLinkState::Active);
        assert_eq!(c.level, Some(VerificationLevel::InPerson));
        assert!(c.favourite && !c.blocked && !c.needs_verification);
        assert_eq!(c.last_used, Some(1_700_000_000_000));
        assert_eq!(c.safety_code.groups().len(), 5);
        // A confirmed contact-capable device makes the contact one to send to.
        // ... but not hidden content, until one of its devices reads it.
        assert!(c.can_send && !c.can_send_hidden);
        let mut newer = devices.clone();
        newer[0].receives_hidden = true;
        let newer = to_contact(contact_view(ContactState::Active, newer)).unwrap();
        assert!(newer.can_send && newer.can_send_hidden);
        let seen: Vec<_> = c
            .devices
            .iter()
            .map(|d| (d.fingerprint.as_str(), d.capable, d.confirmed))
            .collect();
        assert_eq!(
            seen,
            [
                ("0101 0101 0000 0000", true, true),
                ("0202 0202 0000 0000", true, false),
                ("0303 0303 0000 0000", false, true),
            ]
        );
        // Nothing that is a key got out: not in the shape the page gets, and what it prints holds no
        // name either.
        let json = serde_json::to_string(&c).unwrap();
        assert!(!json.contains("ed25519") && !json.contains("key"), "{json}");
        assert!(!format!("{c:?}").contains("Lea"));

        // A device that is not confirmed yet is not one to send to; neither is a suspended link.
        let unconfirmed = to_contact(contact_view(
            ContactState::Active,
            vec![device(2, true, false)],
        ));
        assert!(!unconfirmed.unwrap().can_send);
        let suspended = to_contact(contact_view(ContactState::Suspended, devices)).unwrap();
        assert_eq!(suspended.state, ContactLinkState::Suspended);
        assert!(!suspended.can_send);
        // A removed link is not listed, and a call about it finds nobody.
        assert!(to_contact(contact_view(ContactState::Removed, vec![])).is_none());
        assert_eq!(
            contact_of(contact_view(ContactState::Removed, vec![])).unwrap_err(),
            ContactFailure::ContactNotFound
        );
        // A time too far for the page does not wrap.
        let mut far = contact_view(ContactState::Active, vec![]);
        far.last_used_ms = Some(u64::MAX);
        assert_eq!(to_contact(far).unwrap().last_used, Some(i64::MAX));
    }

    #[test]
    fn an_offer_draft_says_what_the_app_said() {
        let files = vec![
            OfferFile {
                path: "C:\\x\\devis-mars.pdf".into(),
                name: "devis-mars.pdf".into(),
            },
            OfferFile {
                path: "C:\\x\\plan.png".into(),
                name: "plan.png".into(),
            },
        ];
        assert!(to_offer_draft(files.clone(), OfferMessage::default(), None, true).secret);
        let draft = to_offer_draft(files, OfferMessage::default(), Some(3_600), false);
        assert!(!draft.secret);
        assert_eq!(draft.keep_secs, Some(3_600));
        assert_eq!(draft.files.len(), 2);
        assert_eq!(draft.files[0].name, "devis-mars.pdf");
        for f in &draft.files {
            // An offer carries no type and no thumbnail (`contacts-v1.md` §6.6).
            assert_eq!(f.mime, "application/octet-stream");
            assert!(f.thumbnail.is_none());
        }
        assert!(
            to_offer_draft(Vec::new(), OfferMessage::default(), None, false)
                .keep_secs
                .is_none()
        );
        // The message goes as it is: the core checks it again.
        let message = OfferMessage {
            title: Some("Devis".into()),
            text: Some("# Titre".into()),
            markdown: true,
            url: Some("https://example.org/devis".into()),
        };
        let draft = to_offer_draft(Vec::new(), message, None, false);
        assert!(!draft.secret);
        assert_eq!(draft.message.title.as_deref(), Some("Devis"));
        // A Markdown text is written as an item writes it: the source is also its plain text.
        assert_eq!(
            draft.message.text,
            Some(tomi_core::contacts::OfferText::markdown("# Titre"))
        );
        assert_eq!(
            draft.message.url.as_deref(),
            Some("https://example.org/devis")
        );
    }

    #[test]
    fn requests_and_offers_keep_their_times_names_and_attribution() {
        let request = RequestView {
            offer_id: "o1".into(),
            contact: Some(RequestContact {
                peer_space_id: PEER.into(),
                petname: "Lea Durand".into(),
                level: Some(CoreLevel::Remote),
                from_new_device: false,
            }),
            status: CoreStatus::Pending,
            received_at_ms: 10,
            expires_at_ms: u64::MAX,
            handled_elsewhere: true,
            reason: Some("closed".into()),
            item_id: None,
            preview: Some(CorePreview {
                message: CoreMessage::from_shown(
                    Some("Devis".into()),
                    Some("Bonjour **Lea**".into()),
                    true,
                    Some("https://example.org/a".into()),
                ),
                names: vec!["a.pdf".into(), "b.png".into()],
                sizes: vec![3, 5],
                count: 2,
                total_bytes: 8,
                keep_secs: Some(60),
                hidden: false,
                has_executable: true,
            }),
        };
        let r = to_request(request);
        let from = r.from.as_ref().unwrap();
        assert_eq!(from.petname, "Lea Durand");
        assert_eq!(from.level, Some(VerificationLevel::Remote));
        assert_eq!(r.status, RequestStatus::Pending);
        assert_eq!((r.received_at, r.expires_at), (10, i64::MAX));
        assert!(r.handled_elsewhere);
        assert_eq!(r.reason.as_deref(), Some("closed"));
        let p = r.preview.as_ref().unwrap();
        assert_eq!(
            p.files,
            vec![
                RequestFile {
                    name: "a.pdf".into(),
                    size: 3
                },
                RequestFile {
                    name: "b.png".into(),
                    size: 5
                },
            ]
        );
        assert_eq!((p.total_bytes, p.keep_suggestion_secs), (8, Some(60)));
        assert_eq!((p.file_count, p.hidden, p.has_executable), (2, false, true));
        assert_eq!(p.message.title.as_deref(), Some("Devis"));
        assert_eq!(p.message.text.as_deref(), Some("Bonjour **Lea**"));
        assert!(p.message.markdown);
        assert_eq!(p.message.url.as_deref(), Some("https://example.org/a"));
        assert!(!format!("{r:?}").contains("Lea") && !format!("{r:?}").contains("a.pdf"));

        // Refused before its signature verified: nobody to name.
        let unknown = to_request(RequestView {
            offer_id: "o2".into(),
            contact: None,
            status: CoreStatus::Rejected,
            received_at_ms: 1,
            expires_at_ms: 2,
            handled_elsewhere: false,
            reason: Some("offer_signature_invalid".into()),
            item_id: None,
            preview: None,
        });
        assert!(unknown.from.is_none() && unknown.preview.is_none());
        assert_eq!(unknown.status, RequestStatus::Rejected);

        let o = to_outgoing_offer(OutgoingOfferView {
            offer_id: "o3".into(),
            peer_space_id: PEER.into(),
            state: CoreOfferState::NotAccepted,
            created_at_ms: 1,
            at_ms: 2,
            expires_at_ms: 3,
            n_files: 2,
            total_bytes: 8,
            names: vec!["a.pdf".into(), String::new()],
            title: Some("Devis".into()),
            has_message: true,
            text: Some("Bonjour".into()),
            markdown: false,
            url: None,
            sizes: vec![3, 5],
            withdrawable: false,
            dismissable: true,
            hidden: true,
        });
        assert_eq!(o.message.title.as_deref(), Some("Devis"));
        assert_eq!(o.message.text.as_deref(), Some("Bonjour"));
        assert!(o.has_message && !o.message.markdown && o.message.url.is_none());
        assert_eq!(o.sizes, [3, 5]);
        assert_eq!(o.state, OfferState::NotAccepted);
        assert_eq!((o.created_at, o.changed_at, o.expires_at), (1, 2, 3));
        assert_eq!((o.file_count, o.total_bytes), (2, 8));
        assert_eq!(o.names, ["a.pdf", ""]);
        assert!(!o.withdrawable && o.dismissable && o.hidden);
        assert!(!format!("{o:?}").contains("a.pdf"));
    }

    // ------------------------------------------------------------ the item

    #[test]
    fn the_provenance_of_the_core_reaches_the_item_a_hidden_one_included() {
        let provenance = || {
            Some(ItemProvenance {
                peer_space_id: PEER.into(),
                petname: "Lea Durand".into(),
                level: CoreLevel::InPerson,
                at_ms: 42,
            })
        };
        let mut ordinary = view(readable(None, Some("files"), false), ItemOrigin::Received);
        ordinary.provenance = provenance();
        let item = to_item(ordinary);
        let p = item.provenance.as_ref().expect("an accepted offer has one");
        assert_eq!(p.peer_space_id, PEER);
        assert_eq!(p.petname, "Lea Durand");
        assert_eq!(p.level, VerificationLevel::InPerson);
        assert_eq!(p.accepted_at, 42);
        // What the item prints says there is one, not whose.
        let printed = format!("{item:?}");
        assert!(
            printed.contains("has_provenance: true") && !printed.contains("Lea"),
            "{printed}"
        );
        // The window gets it with the feed view, name included, and the name is not in its Debug.
        let feed = crate::view::ItemView::from_item(&item);
        assert_eq!(feed.provenance.as_ref().unwrap().petname, "Lea Durand");
        assert!(!format!("{feed:?}").contains("Lea"));

        // A hidden item a contact sent says who sent it too: else it would read as one of this
        // person's own devices.
        let mut secret = view(readable(None, Some("x"), true), ItemOrigin::Received);
        secret.provenance = provenance();
        let item = to_item(secret);
        assert!(item.secret);
        assert_eq!(
            crate::view::ItemView::from_item(&item)
                .provenance
                .unwrap()
                .petname,
            "Lea Durand"
        );
        // An "after reading" item never comes from a contact.
        let mut once = view(readable(None, Some("x"), false), ItemOrigin::Received);
        once.read_policy = tomi_core::ReadPolicy::AfterFirstRead;
        once.provenance = provenance();
        assert!(to_item(once).provenance.is_none());

        // An item that came from nobody has none, and says so on the page.
        let plain = to_item(view(readable(None, Some("x"), false), ItemOrigin::Received));
        assert!(plain.provenance.is_none());
        let json = serde_json::to_value(crate::view::ItemView::from_item(&plain)).unwrap();
        assert!(json["provenance"].is_null());
    }

    #[test]
    fn a_change_of_provenance_is_a_change_of_the_item() {
        // The feed is announced by what changed: the provenance is part of what is compared.
        let mut v = view(readable(None, Some("x"), false), ItemOrigin::Received);
        let before = serde_json::to_vec(&to_item(v.clone())).unwrap();
        v.provenance = Some(ItemProvenance {
            peer_space_id: PEER.into(),
            petname: "Lea".into(),
            level: CoreLevel::Remote,
            at_ms: 1,
        });
        assert_ne!(before, serde_json::to_vec(&to_item(v)).unwrap());
    }

    // ------------------------------------------------------------ the core

    #[tokio::test]
    async fn a_relay_without_contacts_has_none_to_show() {
        let dir = tempfile::tempdir().unwrap();
        let stub = Arc::new(StubRelay::new(Relay::Accepts));
        let core = core_with(dir.path(), stub, true);
        core.sync().await.unwrap();
        let c = core.contacts();
        assert!(!c.available());
        assert!(c.list().await.unwrap().is_empty());
        assert!(c.requests().await.unwrap().is_empty());
        assert!(c.outgoing_offers().await.unwrap().is_empty());
        // An item that exists came from nobody (this needs neither the relay nor the feature); one
        // that does not is not a thing to ask about.
        let sent = core.send_item(text_draft("bonjour"), noop()).await.unwrap();
        assert_eq!(c.item_provenance(&sent.item_id).await, Ok(None));
        assert_eq!(
            c.item_provenance("x").await,
            Err(ContactFailure::Unexpected)
        );
        assert!(core
            .get_item(&sent.item_id)
            .await
            .unwrap()
            .provenance
            .is_none());
        assert_eq!(
            c.start_invite(VerificationLevel::InPerson)
                .await
                .unwrap_err(),
            ContactFailure::Unavailable
        );
        assert_eq!(c.presented_name().await, Err(ContactFailure::Unavailable));
        assert_eq!(
            c.sync_inbox().await.unwrap_err(),
            ContactFailure::Unavailable
        );
        assert_eq!(c.accept("o", true).await, Err(ContactFailure::Unavailable));
    }

    #[tokio::test]
    async fn a_pc_in_no_space_has_no_contacts() {
        let dir = tempfile::tempdir().unwrap();
        let stub = Arc::new(StubRelay::with_contacts(Relay::Accepts));
        let core = core_with(dir.path(), stub, false);
        let c = core.contacts();
        assert!(!c.available());
        assert!(c.list().await.unwrap().is_empty());
        assert_eq!(c.presented_name().await, Err(ContactFailure::Unavailable));
        assert_eq!(
            c.join("4821-crayon-renard", VerificationLevel::InPerson)
                .await
                .unwrap_err(),
            ContactFailure::Unavailable
        );
    }

    #[tokio::test]
    async fn the_demo_has_no_contacts_and_makes_none_up() {
        let dir = tempfile::tempdir().unwrap();
        let core =
            RealCore::with_engine(Arc::new(engine_in(dir.path(), Relay::Offline)), dir.path());
        core.enter_demo().await.unwrap();
        assert!(core.is_demo());
        let c = core.contacts();
        assert!(!c.available());
        assert!(c.list().await.unwrap().is_empty());
        assert!(c.requests().await.unwrap().is_empty());
        assert!(c.outgoing_offers().await.unwrap().is_empty());
        assert_eq!(c.presented_name().await, Err(ContactFailure::Unavailable));
        assert_eq!(
            c.start_invite(VerificationLevel::Remote).await.unwrap_err(),
            ContactFailure::Unavailable
        );
        assert_eq!(
            c.sync_inbox().await.unwrap_err(),
            ContactFailure::Unavailable
        );
        assert_eq!(
            c.contact(PEER).await.unwrap_err(),
            ContactFailure::Unavailable
        );
        // The items of the demo came from no contact.
        for item in core.list_items().await.unwrap() {
            assert!(item.provenance.is_none());
            assert_eq!(c.item_provenance(&item.id).await, Ok(None));
        }
    }

    #[tokio::test]
    async fn a_relay_that_offers_contacts_serves_the_local_reads() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_with_contacts(dir.path()).await;
        let c = core.contacts();
        assert!(c.available());
        assert!(c.list().await.unwrap().is_empty());
        assert!(c.requests().await.unwrap().is_empty());
        assert!(c.outgoing_offers().await.unwrap().is_empty());
        assert!(c.recent(5).await.unwrap().is_empty());
        assert_eq!(
            c.item_provenance(PEER).await,
            Err(ContactFailure::Unexpected)
        );

        // There is no name to present until one is set; never the name of the device.
        assert_eq!(c.presented_name().await, Ok(None));
        assert_eq!(
            c.set_presented_name("").await,
            Err(ContactFailure::Unexpected)
        );
        assert_eq!(
            c.set_presented_name("Lea\nDurand").await,
            Err(ContactFailure::Unexpected)
        );
        c.set_presented_name("  Lea Durand ").await.unwrap();
        assert_eq!(c.presented_name().await, Ok(Some("Lea Durand".into())));

        // Nobody is there to be found.
        assert_eq!(
            c.contact(PEER).await.unwrap_err(),
            ContactFailure::ContactNotFound
        );
        assert_eq!(
            c.withdraw(PEER).await.unwrap_err(),
            ContactFailure::OfferNotFound
        );
        assert_eq!(
            c.dismiss_offer(PEER).await.unwrap_err(),
            ContactFailure::OfferNotFound
        );
        // An id that is not one is not "not found": it is something the page never sends.
        assert_eq!(
            c.withdraw("nope").await.unwrap_err(),
            ContactFailure::Unexpected
        );
    }

    /// "Open" on the file of an item sent from here, hidden or not: its decrypted copy under `open\`.
    async fn opened_copy(core: &Arc<RealCore>, secret: bool) -> std::path::PathBuf {
        let outside = tempfile::tempdir().unwrap();
        let file = outside.path().join("notes.txt");
        std::fs::write(&file, b"contenu").unwrap();
        let mut draft = text_draft("avec un fichier");
        draft.secret = secret;
        draft.attachments = vec![crate::model::Attachment {
            name: "notes.txt".into(),
            mime: "text/plain".into(),
            size: 7,
            path: Some(file.to_string_lossy().into_owned()),
            thumbnail: None,
            available: true,
            slot: None,
        }];
        let sent = core.send_item(draft, noop()).await.unwrap();
        core.attachment_path(&sent.item_id, 0).await.unwrap()
    }

    /// What the core answers to an offer of one file to a contact that does not exist: a file that is
    /// not refused gets as far as the contact ([`ContactFailure::NotAccepted`]).
    async fn offer_of(
        core: &Arc<RealCore>,
        path: &std::path::Path,
        hidden: bool,
    ) -> ContactFailure {
        let file = OfferFile {
            path: path.to_string_lossy().into_owned(),
            name: "notes.txt".into(),
        };
        core.contacts()
            .send_offer(PEER, vec![file], OfferMessage::default(), None, hidden)
            .await
            .unwrap_err()
    }

    #[tokio::test]
    async fn an_item_goes_only_by_the_call_that_says_what_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_with_contacts(dir.path()).await;
        let mut draft = text_draft("0000");
        draft.secret = true;
        let hidden = core.send_item(draft, noop()).await.unwrap().item_id;
        let plain = core
            .send_item(text_draft("bonjour"), noop())
            .await
            .unwrap()
            .item_id;
        let forward = |id: String, as_hidden: bool| {
            let core = core.clone();
            async move {
                core.contacts()
                    .forward_item(PEER, &id, as_hidden)
                    .await
                    .unwrap_err()
            }
        };
        // Hidden by the ordinary call, and the other way round: refused before anything else.
        assert_eq!(
            forward(hidden.clone(), false).await,
            ContactFailure::HiddenNotAllowed
        );
        assert_eq!(
            forward(plain.clone(), true).await,
            ContactFailure::Unexpected
        );
        // By its own call, it gets as far as what this relay carries (no message here).
        assert_eq!(forward(hidden, true).await, ContactFailure::FilesOnly);
        assert_eq!(forward(plain, false).await, ContactFailure::FilesOnly);
    }

    #[tokio::test]
    async fn the_opened_copy_of_a_hidden_file_goes_in_a_hidden_offer_only() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_with_contacts(dir.path()).await;
        let hidden = opened_copy(&core, true).await;
        assert!(hidden.is_file());
        assert_eq!(
            offer_of(&core, &hidden, false).await,
            ContactFailure::HiddenNotAllowed
        );
        assert_eq!(
            offer_of(&core, &hidden, true).await,
            ContactFailure::NotAccepted
        );
        // The same file named another way.
        let folder = hidden.parent().unwrap();
        let round = folder
            .join("..")
            .join(folder.file_name().unwrap())
            .join("NOTES.TXT");
        assert_eq!(
            offer_of(&core, &round, false).await,
            ContactFailure::HiddenNotAllowed
        );
        // A copy whose item is not there to say whether it is hidden: refused as well.
        let orphan = folder.parent().unwrap().join(format!("{PEER}_0"));
        std::fs::create_dir_all(&orphan).unwrap();
        std::fs::write(orphan.join("a.txt"), b"x").unwrap();
        for as_hidden in [false, true] {
            assert_eq!(
                offer_of(&core, &orphan.join("a.txt"), as_hidden).await,
                ContactFailure::HiddenNotAllowed
            );
        }

        // The opened file of an item that is not hidden goes, like any file of this PC: a copy the
        // person saved elsewhere is one of those, and nothing tells it apart.
        let plain = opened_copy(&core, false).await;
        assert_eq!(
            offer_of(&core, &plain, false).await,
            ContactFailure::NotAccepted
        );
        let saved = dir.path().join("saved.txt");
        std::fs::copy(&hidden, &saved).unwrap();
        assert_eq!(
            offer_of(&core, &saved, false).await,
            ContactFailure::NotAccepted
        );
    }

    #[tokio::test]
    async fn an_exchange_that_cannot_start_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_with_contacts(dir.path()).await;
        let c = core.contacts();
        // No name to present: the exchange does not start.
        assert_eq!(
            c.start_invite(VerificationLevel::InPerson)
                .await
                .unwrap_err(),
            ContactFailure::PresentedNameRequired
        );
        c.set_presented_name("Lea Durand").await.unwrap();
        // The relay of the test answers nothing: nothing is stored, and the window is told so.
        let failed = c
            .start_invite(VerificationLevel::InPerson)
            .await
            .unwrap_err();
        assert_eq!(failed, ContactFailure::Network);
        // No session was kept: every call that names one finds none.
        for id in ["x", ""] {
            assert_eq!(c.exchange_view(id).unwrap_err(), ContactFailure::Cancelled);
            assert_eq!(
                c.exchange_await_peer(id).await.unwrap_err(),
                ContactFailure::Cancelled
            );
            assert_eq!(
                c.exchange_confirm(id, Some("Lea"), true).await.unwrap_err(),
                ContactFailure::Cancelled
            );
            assert_eq!(
                c.exchange_await_done(id).await.unwrap_err(),
                ContactFailure::Cancelled
            );
            c.exchange_cancel(id).await;
        }
    }

    #[tokio::test]
    async fn a_code_that_cannot_be_read_consumes_nothing_and_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_with_contacts(dir.path()).await;
        let c = core.contacts();
        c.set_presented_name("Lea Durand").await.unwrap();
        for input in [
            "",
            "not a code",
            "4821",
            "https://elsewhere.example.org/l/contact#4821-crayon-renard",
        ] {
            assert_eq!(
                c.join(input, VerificationLevel::InPerson)
                    .await
                    .unwrap_err(),
                ContactFailure::InvalidCode,
                "{input:?}"
            );
        }
        assert_eq!(c.exchange_view("x").unwrap_err(), ContactFailure::Cancelled);
    }

    #[tokio::test]
    async fn a_decision_taken_here_wakes_the_windows() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_with_contacts(dir.path()).await;
        // Nothing woke it yet beyond the sync that opened the session.
        let woken = |core: &RealCore| {
            // `notify_one` leaves one permit: taking it tells whether someone rang.
            futures_like_try_notified(&core.changed)
        };
        let _ = woken(&core);
        core.contacts().sync_inbox().await.unwrap();
        assert!(
            woken(&core),
            "the inbox was read: the lists may have changed"
        );
        let _ = core.contacts().refresh_all().await;
        assert!(woken(&core));
    }

    /// Takes the permit of a `Notify` if one is there.
    fn futures_like_try_notified(n: &tokio::sync::Notify) -> bool {
        n.notified().now_or_never_for_test()
    }

    trait NowOrNever {
        fn now_or_never_for_test(self) -> bool;
    }

    impl NowOrNever for tokio::sync::futures::Notified<'_> {
        fn now_or_never_for_test(self) -> bool {
            let waker = std::task::Waker::noop();
            let mut cx = std::task::Context::from_waker(waker);
            let mut fut = std::pin::pin!(self);
            std::future::Future::poll(fut.as_mut(), &mut cx).is_ready()
        }
    }

    // ------------------------------------------------------------ the rules of this file

    /// The code of this file, without its tests and without comments.
    fn code() -> String {
        let text = include_str!("contacts.rs");
        // A checkout with CRLF line endings (Windows) reads the same as one with LF.
        let end = text
            .find("#[cfg(test)]\nmod tests")
            .or_else(|| text.find("#[cfg(test)]\r\nmod tests"))
            .unwrap();
        text[..end]
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_adapter_never_decides_whether_an_offer_is_hidden_nor_prints_a_name() {
        let code = code();
        // The draft says what the app said: the adapter writes no value of its own.
        for forced in ["secret: false", "secret: true"] {
            assert!(!code.contains(forced), "{forced}");
        }
        // The engine's views derive `Debug` and hold names and codes: none is ever formatted.
        for forbidden in [
            "{:?}",
            "{e:?}",
            "{v:?}",
            "{view:?}",
            "{prompt:?}",
            ":#?",
            "dbg!",
            "format!",
        ] {
            assert!(!code.contains(forbidden), "{forbidden}");
        }
        // The typed code is wiped as soon as the engine has read it.
        assert!(code.contains("Zeroizing::new(code_or_link.to_owned())"));
        // The link of the QR code is wiped too, and the code only leaves as a `SecretText`.
        assert!(code.contains("session.qr().map(Zeroizing::new)"));
        assert!(code.contains("session.code().map(SecretText::new)"));
        assert!(code.contains("SecretText::new(p.sas.grouped())"));
        // No key is read out of the engine's views: nothing confirms a contact's device any more.
        assert!(!code.contains("ed25519"), "a key is read");
    }
}
