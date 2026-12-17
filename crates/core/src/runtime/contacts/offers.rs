//! Sending offers to a contact (`spec/contacts-v1.md` §6, §7.5; `spec/api-v1.md` §4.15.3).
//!
//! | what | entry point |
//! |------|-------------|
//! | send files chosen by the user | [`Engine::send_offer`] |
//! | forward the files of an item of the feed | [`Engine::send_item_to_contact`] |
//! | send hidden content, which arrives hidden | [`Engine::send_hidden_offer`], [`Engine::send_hidden_item_to_contact`] |
//! | what was sent, one offer or all | [`Engine::outgoing_offer`], [`Engine::list_outgoing_offers`] |
//! | take an offer back | [`Engine::withdraw_offer`] |
//! | clear a finished offer from this device's list | [`Engine::dismiss_outgoing_offer`] |
//! | go on with what a restart or the network cut | [`Engine::resume_outgoing_offers`] (also after every sync) |
//! | read the answers again | [`Engine::refresh_outgoing_offers`] (also after every sync, at most every 30 s) |
//!
//! ## What the core refuses, on every path
//!
//! * **A hidden item by an ordinary send** (`secret`, or the read policy "after reading"): not as a
//!   draft with `secret = true`, not by forwarding an item of the feed, whatever its title (a hidden
//!   item without a title included) ([`ContactError::SecretNotAllowed`]). For an item of the feed the
//!   check is on the item the engine holds, never on what the caller says; a draft is not an item yet,
//!   so there the engine relies on the caller to say it is hidden. It runs before anything else, so it
//!   holds on a relay without contacts too.
//! * **Hidden content goes by the hidden sends only** (§7.6), entry points of their own that take
//!   nothing else (`invalid_input`), so that no ordinary call can carry it by mistake. It is sealed to the
//!   devices that read a hidden offer (`FLAG_HIDDEN_OFFER`); none is `hidden_not_supported`, and nothing
//!   is ever sent unhidden instead. "After reading" is refused there too. The confirmation and the
//!   authentication before such a send are the app's: the core cannot check them.
//! * **A message** (a title, a text, a link) goes with the files, or alone (§6.6), but only to the
//!   devices of the contact that read it (`FLAG_OFFER_MESSAGE`), and through a relay that serves its
//!   blob before any claim (`contact_messages`). A contact none of whose devices does, or such a
//!   relay, is `offer_files_only` for such an offer ("this contact's Tomi takes files only for
//!   now"); files alone still go. The message has the room of an item (1 MiB padded): over it is the
//!   answer an item gets, `invalid_input` "payload exceeds 1 MiB".
//! * A link that is not usable: removed, blocked, unknown (`not_accepted`, one answer for all three,
//!   §7.5), suspended (`contact_suspended`), or with no confirmed contact-capable device
//!   (`no_confirmed_recipient`); more than 20 such devices (`too_many_recipient_devices`).
//!
//! ## How an offer goes
//!
//! 1. The files are encrypted into `outbox/offer_<id>_<n>.enc`, one STREAM blob each, with the offer's
//!    own chunk AAD (`offer_chunk_encryptor`). **The plaintext is only ever in memory, one chunk at
//!    a time**; a forwarded item is decrypted and encrypted again the same way. The message, padded
//!    like an item's payload, is one more blob after the files (index `n_files`). The key and nonce
//!    prefix of each blob are sealed with the offer's row (`OutgoingStaging`), nowhere in the clear.
//! 2. The row is written (`uploading`), then, per file: the reservation (`POST …/blobs`, idempotent)
//!    or its status, and `PATCH` parts from the relay's `upload_offset`. A part whose answer was lost
//!    is found again through `blob_attached` / `upload_offset_mismatch` and the status. **The upload
//!    happens before the recipient is asked anything** (§6.6, `api-v1.md` §4.15.3).
//! 3. When every blob is complete the envelope is built (`build_offer`: the content key sealed to each
//!    confirmed, contact-capable device of the **accepted** set, the signature inside the seal), stored
//!    with the row, and posted. It is stored first so that a post whose answer was lost is repeated
//!    **byte for byte** (the relay's idempotence compares the hash); a `device_set_stale` answer
//!    refreshes the contact's devices and builds a new envelope (the first was not stored).
//! 4. On `201` / `200` the offer is `pending`, the keys and the staged files are dropped.
//!
//! A hard refusal (`not_accepted`, `recipient_not_capable`, `offer_limit`, `inbox_full`,
//! `offer_too_large`...) found during the call that created the offer is returned as the error and
//! leaves **nothing** behind: no row, no staged file, no reservation. A network failure keeps the
//! offer `uploading` and returns its id: [`Engine::resume_outgoing_offers`] goes on at the next sync,
//! even after a restart, or marks it `failed` when the relay refuses or a day went by.
//!
//! ## Records and answers
//!
//! Every state change of an offer is signed as an [`OutgoingOffer`] record and queued as an item
//! state, so that the person's other devices show it and can withdraw it ([`super::records`]). **The
//! sender never deletes the recipient's copy** and `keep_secs` is only a suggestion in the manifest
//! (§7.5): no call here erases, expires or changes anything on the recipient's side. A `404` of a
//! status read is "not accepted", like a refusal, an expiry, a removal or a block; a withdrawal after
//! the recipient's claim is `offer_claimed` ("too late, being accepted").
//!
//! ## Locks
//!
//! No engine lock is held across a relay call. `offers_running` (an instant at a time) keeps one
//! thread per offer; `contacts_lock` is taken only inside the refresh of a contact's devices.

use std::collections::BTreeSet;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use zeroize::Zeroizing;

use crate::contacts::manifest::sanitized_text;
use crate::contacts::{
    build_offer, encode_message, is_hidden_in_link, is_message_url, item_overhead_max,
    offer_chunk_encryptor, sanitize_name, sanitize_title, AcceptedSet, LinkState, LinkTrust,
    ManifestFile, MessageBlob, OfferInput, OfferMessage, OfferRecipient, OfferState, OfferText,
    OutgoingOffer, OutgoingOfferRecord, KEEP_SECS_MAX, MAX_OFFER_BYTES, MAX_OFFER_FILES,
    MAX_OFFER_FILE_BYTES, MAX_RECIPIENT_DEVICES, OFFER_TTL_SECS,
};
use crate::crypto::{format_uuid, new_uuid, parse_uuid, random_array, random_key, to_array};
use crate::error::{ContactError, CoreError, Result};
use crate::format::{encrypted_attachment_len, CHUNK_CIPHERTEXT_SIZE, CHUNK_SIZE, MAX_PAYLOAD_LEN};
use crate::item::{Attachment, SourceFormat};
use crate::pin::StateStatement;
use crate::runtime::actions::{local_attachment, read_full, DraftAttachment};
use crate::runtime::contact_transport::{ContactFailure, PostOffer, SentOfferState};
use crate::runtime::diagnostics::Domain;
use crate::runtime::engine::{lock, Active, Crypto, Engine};
use crate::runtime::padding::open_stream;
use crate::runtime::store::{
    ContactLinkRow, Db, ItemStatus, OutgoingBlob, OutgoingOfferRow, OutgoingStaging, StagedKey,
};
use crate::runtime::transport::RelayError;
use crate::stream::ChunkDecryptor;

use super::links::queue_state;
use super::{peer_bytes, peer_string};

/// How long an offer may stay `uploading` before a recovery pass gives it up: the reservations of
/// the relay lapse long before, and a recipient refuses an envelope that is too old (§6.1).
const UPLOAD_GIVE_UP_MS: u64 = 24 * 3_600_000;
/// The offers waiting for an answer are read again after a sync at most this often.
const POLL_EVERY_MS: i64 = 30_000;
/// Attempts to resume a part after the relay named another offset or found the blob complete.
const MAX_RESYNCS: u32 = 3;

// ---------------------------------------------------------------------------------------------
// Inputs and views
// ---------------------------------------------------------------------------------------------

/// What the user chose to send to a contact: files, a message (title, text, link), and the
/// suggestion of how long to keep them.
///
/// `secret` exists so that the **core**, and not only the screen, keeps a hidden draft out of an ordinary
/// send ([`ContactError::SecretNotAllowed`]). Only the caller knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferDraft {
    /// 0 to 32 files (the apps send at most 20); none only with a message. Only `path` and
    /// `name` are used: an offer has no MIME type and no thumbnail (§6.6).
    pub files: Vec<DraftAttachment>,
    /// The title, text and link. Empty strings count as absent; a link must be `http(s)`.
    pub message: OfferMessage,
    /// The suggestion to keep the files, in seconds (1 to 2 592 000). **Only a suggestion** the
    /// recipient may accept: it never expires, erases or changes the recipient's copy (§7.5).
    pub keep_secs: Option<u64>,
    /// The content is hidden: refused by [`Engine::send_offer`], required by
    /// [`Engine::send_hidden_offer`].
    pub secret: bool,
}

/// An offer this person sent, from any of their devices.
#[derive(Clone, PartialEq, Eq)]
pub struct OutgoingOfferView {
    pub offer_id: String,
    /// A hidden offer (`contacts-v1.md` §7.6), known on the device that sent it: no title, text, link
    /// or size of a file, and empty `names` (their number is right).
    pub hidden: bool,
    /// The contact's space (the identifier every contact call names a contact by).
    pub peer_space_id: String,
    pub state: OfferState,
    pub created_at_ms: u64,
    /// Time of the last change of state.
    pub at_ms: u64,
    /// When the relay drops the offer (7 days after it was posted).
    pub expires_at_ms: u64,
    pub n_files: u32,
    pub total_bytes: u64,
    /// The sanitised file names, in order. For an offer another device made, only the first is
    /// known (the others are empty): the record carries one name (§5.2).
    pub names: Vec<String>,
    /// The title sent with it, known on the device that sent it.
    pub title: Option<String>,
    /// It carried a title, a text or a link (known on the device that sent it).
    pub has_message: bool,
    /// The text and the link sent with it, for the detail of the offer (the device that sent it).
    pub text: Option<String>,
    pub markdown: bool,
    pub url: Option<String>,
    /// The size of each file, in the order of `names`; empty where they are not known (an offer
    /// another device made).
    pub sizes: Vec<u64>,
    /// Whether [`Engine::withdraw_offer`] can still take it back.
    pub withdrawable: bool,
    /// Whether [`Engine::dismiss_outgoing_offer`] clears it now: false for an offer still
    /// `uploading` or `pending`, and for a `withdrawn` one whose withdrawal this device has not
    /// settled at the relay yet (it still holds the offer's staging marker: the exact case in which
    /// that call answers `offer_not_finished`). An app shows the last case as "being withdrawn".
    pub dismissable: bool,
}

// Names are content (golden rule 3): never in a log.
impl std::fmt::Debug for OutgoingOfferView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutgoingOfferView")
            .field("offer_id", &self.offer_id)
            .field("state", &self.state)
            .field("n_files", &self.n_files)
            .field("hidden", &self.hidden)
            .finish_non_exhaustive()
    }
}

/// Whether an offer can be cleared from this device's list: finished, and not a withdrawal this
/// device still has to settle (`staged`: it holds the offer's staging marker). The same rule as
/// [`Engine::dismiss_outgoing_offer`], which refuses with `offer_not_finished` otherwise.
fn dismissable(state: OfferState, staged: bool) -> bool {
    match state {
        OfferState::Accepted | OfferState::NotAccepted | OfferState::Failed => true,
        OfferState::Withdrawn => !staged,
        OfferState::Uploading | OfferState::Pending => false,
    }
}

fn view_of(row: &OutgoingOfferRow) -> OutgoingOfferView {
    let (text, markdown) = row.message.shown_text();
    OutgoingOfferView {
        offer_id: format_uuid(&row.offer_id),
        hidden: row.hidden,
        peer_space_id: peer_string(&row.peer_space),
        state: row.state,
        created_at_ms: row.created_at_ms,
        at_ms: row.at_ms,
        expires_at_ms: row.expires_at_ms,
        n_files: u32::try_from(row.names.len()).unwrap_or(u32::MAX),
        total_bytes: row.total_bytes,
        // While it is uploaded the row still has the names of a hidden offer: a screen never does.
        names: if row.hidden {
            vec![String::new(); row.names.len()]
        } else {
            row.names.clone()
        },
        title: row.message.title.clone(),
        // An offer with no file is a message, even where only its title, or nothing of it, is known.
        has_message: !row.message.is_empty() || row.message_blob.is_some() || row.names.is_empty(),
        text,
        markdown,
        url: row.message.url.clone(),
        sizes: if !row.hidden && row.blobs.len() == row.names.len() {
            row.blobs.iter().map(|b| b.size).collect()
        } else {
            Vec::new()
        },
        withdrawable: matches!(row.state, OfferState::Uploading | OfferState::Pending),
        dismissable: dismissable(row.state, row.has_staging),
    }
}

// ---------------------------------------------------------------------------------------------
// Local helpers
// ---------------------------------------------------------------------------------------------

fn contact(e: ContactError) -> CoreError {
    CoreError::Contact(e)
}

/// Relative path of the encrypted copy of file `idx` of an offer being sent.
fn staged_name(offer: &[u8; 16], idx: usize) -> String {
    format!("outbox/offer_{}_{idx}.enc", hex::encode(offer))
}

/// What a step of sending ended with.
enum Step {
    /// The relay has the offer: `pending`.
    Posted,
    /// The relay could not be reached, or answered a temporary failure: try again later.
    Retry,
    /// The relay (or the link) refuses for good.
    Refused(CoreError),
    /// Nothing to do: the offer is gone or no longer `uploading` (withdrawn, ended).
    Gone,
}

/// Reads a failed call of the deposit.
fn classify(e: RelayError) -> Step {
    let transient = match &e {
        RelayError::Network(_) => true,
        RelayError::Api(p) => {
            p.status == 429 || (p.status >= 500 && p.code != "inbox_full" && p.status != 507)
        }
    };
    if transient {
        return Step::Retry;
    }
    Step::Refused(match e.contact_failure() {
        Some(ContactFailure::NotAccepted) => contact(ContactError::NotAccepted),
        Some(ContactFailure::RecipientNotCapable) => contact(ContactError::RecipientNotCapable),
        Some(ContactFailure::OfferLimit) => contact(ContactError::OfferLimit),
        Some(ContactFailure::InboxFull { .. }) => contact(ContactError::InboxFull),
        Some(ContactFailure::OfferClaimed) => contact(ContactError::OfferClaimed),
        Some(ContactFailure::OfferClosed) => contact(ContactError::OfferClosed),
        _ => match &e {
            RelayError::Api(p) if p.status == 413 => contact(ContactError::OfferTooLarge),
            _ => e.into(),
        },
    })
}

/// A thread that works on one offer (see `Engine::offers_running`).
struct OfferGuard<'a> {
    engine: &'a Engine,
    id: [u8; 16],
}

impl Drop for OfferGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut set) = lock(&self.engine.offers_running) {
            set.remove(&self.id);
        }
    }
}

/// Signs and queues the record of an offer in `state`, and writes the state with the record's bytes
/// (so that the record of another device converges with it, `contacts-v1.md` §5). Everything in the
/// caller's transaction. A record that cannot be signed (an offer outside the limits of §5.2) only
/// costs the other devices the news.
pub(crate) fn write_offer_state(
    c: &Crypto,
    db: &Db<'_>,
    a: &Active,
    o: &OutgoingOfferRow,
    state: OfferState,
    now: i64,
) -> Result<()> {
    let at = u64::try_from(now)
        .unwrap_or(0)
        .max(o.at_ms.saturating_add(1));
    let record = OutgoingOfferRecord {
        own_space: c.trust.space_id_bytes(),
        peer_space: o.peer_space,
        offer_id: o.offer_id,
        at_ms: at,
        created_at_ms: o.created_at_ms,
        state,
        n_files: u16::try_from(o.names.len()).unwrap_or(1),
        total_bytes: o.total_bytes,
        // A message alone has no file name: its title stands in for it (§5.2). A hidden offer has
        // neither: the record does not even say that it is hidden (§7.6).
        first_name: o
            .names
            .first()
            .filter(|_| !o.hidden)
            .cloned()
            .or_else(|| o.message.title.clone())
            .unwrap_or_default(),
    };
    match OutgoingOffer::sign(&a.keys, record) {
        Ok(st) => {
            db.set_outgoing_offer_record(&a.lsk, &o.offer_id, state, at, st.to_bytes())?;
            queue_state(c, db, now, StateStatement::OutgoingOffer(Box::new(st)))
        }
        Err(_) => {
            db.set_outgoing_offer_state(&o.offer_id, state, at)?;
            Ok(())
        }
    }
}

/// What the devices an offer is sealed to must read (`contacts-v1.md` §6.3).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Needs {
    /// Files alone: any contact-capable device.
    Files,
    /// A message, or no file: `FLAG_OFFER_MESSAGE`, else `offer_files_only`.
    Message,
    /// A hidden offer: `FLAG_HIDDEN_OFFER`, else `hidden_not_supported`.
    Hidden,
}

impl Needs {
    fn of(n_files: usize, has_message: bool, hidden: bool) -> Self {
        match (hidden, n_files == 0 || has_message) {
            (true, _) => Needs::Hidden,
            (false, true) => Needs::Message,
            (false, false) => Needs::Files,
        }
    }

    fn of_row(row: &OutgoingOfferRow) -> Self {
        Self::of(row.names.len(), !row.message.is_empty(), row.hidden)
    }
}

/// The message of a draft as it is sent: each part trimmed, an empty one dropped, and so is a title
/// or a text that the recipient's sanitising would empty (only invisible or control characters: the
/// recipient would refuse the whole offer, its files included); a link must be
/// `http` or `https` (`invalid_input`). Its size is checked once it is padded ([`encode_message`]).
fn clean_message(m: OfferMessage) -> Result<OfferMessage> {
    let part = |s: Option<String>| s.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    let out = OfferMessage {
        title: part(m.title).filter(|t| sanitize_title(t).is_some()),
        // A text always has a plain text: an empty one is the Markdown itself (an item may have an
        // empty `plain`, `format-v1.md` §5.4.1). Markdown that trims to nothing is dropped.
        text: m.text.and_then(|t| {
            let markdown = part(t.markdown);
            let plain = part(Some(t.plain)).or_else(|| markdown.clone())?;
            let text = OfferText {
                plain,
                markdown_by_default: t.markdown_by_default && markdown.is_some(),
                markdown,
            };
            sanitized_text(text.clone()).map(|_| text)
        }),
        // What would hide or reorder text in a link is dropped, never sent (a reader refuses it).
        url: part(
            m.url
                .map(|u| u.chars().filter(|&c| !is_hidden_in_link(c)).collect()),
        ),
    };
    if out.url.as_deref().is_some_and(|u| !is_message_url(u)) {
        return Err(CoreError::input("a link of a message is http or https"));
    }
    Ok(out)
}

/// The link, as far as a send is concerned, and the devices an offer would be sealed to.
struct Target {
    link: ContactLinkRow,
    recipients: Vec<OfferRecipient>,
}

/// Only the devices that read the offer may receive it ([`Needs`]); none of them is `offer_files_only`, or
/// `hidden_not_supported` for a hidden one.
fn target_of(db: &Db<'_>, a: &Active, peer: &[u8; 16], needs: Needs) -> Result<Target> {
    let link = db
        .contact_link(&a.lsk, peer)?
        .ok_or(contact(ContactError::NotAccepted))?;
    // Removed, blocked, unknown: one answer (§7.5). A contact the user blocked is never sent to,
    // even if the removal did not reach the relay yet.
    if link.status == LinkState::Removed
        || link.blocked
        || db.contact_anchor_blocked(&link.peer_anchor)?
    {
        return Err(contact(ContactError::NotAccepted));
    }
    if link.status == LinkState::Suspended {
        return Err(contact(ContactError::ContactSuspended));
    }
    let set: AcceptedSet = match db.link_trust(peer)? {
        Some(LinkTrust::Active(set)) => set,
        Some(LinkTrust::Suspended { .. }) => return Err(contact(ContactError::ContactSuspended)),
        // A link learnt from another device whose devices are not known yet: nobody is confirmed.
        None => return Err(contact(ContactError::NoConfirmedRecipient)),
    };
    if set.recipients().next().is_none() {
        return Err(contact(ContactError::NoConfirmedRecipient));
    }
    let recipients: Vec<OfferRecipient> = set
        .recipients()
        .filter(|e| match needs {
            Needs::Files => true,
            Needs::Message => e.receives_messages(),
            Needs::Hidden => e.receives_hidden(),
        })
        .map(OfferRecipient::from)
        .collect();
    if recipients.is_empty() {
        return Err(contact(match needs {
            Needs::Hidden => ContactError::HiddenNotSupported,
            _ => ContactError::OfferFilesOnly,
        }));
    }
    if recipients.len() > MAX_RECIPIENT_DEVICES {
        return Err(contact(ContactError::TooManyRecipientDevices));
    }
    Ok(Target { link, recipients })
}

/// Where the bytes of one file of an offer come from.
enum Source {
    /// A file the app staged.
    Path(String),
    /// An attachment of an item of the feed: its encrypted copy on this device, opened with `att`.
    Item {
        item_id: String,
        slot: u32,
        att: Box<Attachment>,
        enc: PathBuf,
    },
}

/// One file to send: the sanitised name, its size (as far as it is known before it is read) and its
/// source.
struct Wanted {
    name: String,
    size_hint: u64,
    source: Source,
}

/// A file of an offer, encrypted into its staging file.
struct Staged {
    key: Zeroizing<[u8; 32]>,
    nonce_prefix: [u8; 19],
    /// Plaintext size.
    size: u64,
}

impl Engine {
    /// Takes the right to work on an offer, or `None` if another thread has it.
    fn take_offer(&self, id: &[u8; 16]) -> Option<OfferGuard<'_>> {
        let mut set = lock(&self.offers_running).ok()?;
        set.insert(*id).then(|| OfferGuard {
            engine: self,
            id: *id,
        })
    }

    // -----------------------------------------------------------------------------------------
    // Sending
    // -----------------------------------------------------------------------------------------

    /// Sends files to a contact. Returns the id of the offer.
    ///
    /// The files are read before this returns (the app may delete its staged copies afterwards) and
    /// uploaded to the relay, then the offer is posted: **the recipient is asked only after the
    /// upload** (§6.6). On a network failure the offer stays `uploading`, its id is returned, and the
    /// upload goes on at the next sync ([`resume_outgoing_offers`](Self::resume_outgoing_offers)).
    ///
    /// Errors, all typed ([`CoreError::code`]): `secret_not_allowed` (a hidden draft), `invalid_input`
    /// (no file, a keep time out of range, an unreadable file), `contacts_unavailable`,
    /// `not_accepted` (removed, blocked or unknown contact, or the relay's `404`),
    /// `contact_suspended`, `no_confirmed_recipient`, `too_many_recipient_devices`,
    /// `recipient_not_capable`, `offer_too_large` (more than 32 files, a file above 25 MiB, an offer
    /// above 100 MiB, or names that do not fit the 12 KiB manifest), `offer_limit`, `inbox_full`.
    /// An error leaves nothing behind.
    pub fn send_offer(&self, peer: &str, draft: OfferDraft) -> Result<String> {
        // Before anything else, and without the relay: a hidden draft never leaves this way.
        if draft.secret {
            return Err(contact(ContactError::SecretNotAllowed));
        }
        self.send_draft(peer, draft)
    }

    /// Sends a **hidden** draft to a contact (`contacts-v1.md` §7.6): its title, text, link and files
    /// arrive hidden. Same rules and errors as [`send_offer`](Self::send_offer), and
    /// `hidden_not_supported` when none of the contact's devices reads a hidden offer (nothing left this
    /// device, and nothing is sent unhidden instead). A draft that does not say `secret` is
    /// `invalid_input`: ordinary content goes by the ordinary send. A path into the `files/` tree of the
    /// store stays refused: an item goes by its id.
    ///
    /// The caller has shown a confirmation that names the contact, then authenticated the person.
    pub fn send_hidden_offer(&self, peer: &str, draft: OfferDraft) -> Result<String> {
        if !draft.secret {
            return Err(CoreError::input("this draft is not hidden"));
        }
        self.send_draft(peer, draft)
    }

    /// The common part of the two sends of a draft. Hidden or not is what the draft says: the caller
    /// checked that it is what its entry point takes.
    fn send_draft(&self, peer: &str, draft: OfferDraft) -> Result<String> {
        let peer = peer_bytes(peer)?;
        // The decrypted copies of attachments (`files/cache/`, the hidden items' among them) live under
        // the store's own tree: whatever a caller says, a path into it is never sent.
        for f in &draft.files {
            self.refuse_store_path(&f.path)?;
        }
        let message = clean_message(draft.message)?;
        let a = self.require_contacts()?;
        let mut wanted = Vec::with_capacity(draft.files.len());
        for f in &draft.files {
            wanted.push(Wanted {
                name: sanitize_name(&f.name),
                size_hint: std::fs::metadata(&f.path)?.len(),
                source: Source::Path(f.path.clone()),
            });
        }
        self.send_wanted(&a, &peer, wanted, message, draft.keep_secs, draft.secret)
    }

    /// Forwards an item of the feed to a contact: its title, its text, its link and its files (same
    /// rules and errors as [`send_offer`](Self::send_offer)). The item is checked here, on what the
    /// engine holds:
    ///
    /// * a hidden item (`secret`, or the read policy "after reading") is `secret_not_allowed`,
    ///   **whatever its title, an empty one included**;
    /// * the text goes as the item has it, its plain text and its Markdown, never its HTML flavour
    ///   (§6.6); a text shown as HTML is shown as Markdown when there is some;
    /// * an item that cannot be read (it needs an update) or whose files are gone is `invalid_input`.
    ///
    /// The files are decrypted and encrypted again chunk by chunk into the offer's own STREAM blobs:
    /// no plaintext copy is made. A file that is still on the relay is downloaded first, as
    /// [`attachment_path`](Self::attachment_path) would.
    pub fn send_item_to_contact(&self, peer: &str, item_id: &str) -> Result<String> {
        self.forward_item(peer, item_id, false)
    }

    /// Forwards a **hidden** item of the feed to a contact, where it arrives hidden
    /// (`contacts-v1.md` §7.6): the rules of [`send_item_to_contact`](Self::send_item_to_contact) and of
    /// [`send_hidden_offer`](Self::send_hidden_offer). An item that is not hidden is `invalid_input`, and
    /// an "after reading" one is `secret_not_allowed`: read on the item the engine holds.
    pub fn send_hidden_item_to_contact(&self, peer: &str, item_id: &str) -> Result<String> {
        self.forward_item(peer, item_id, true)
    }

    fn forward_item(&self, peer: &str, item_id: &str, hidden: bool) -> Result<String> {
        let a = self.active()?;
        let peer = peer_bytes(peer)?;
        let row = self
            .store
            .read(|db| db.item(item_id))?
            .ok_or_else(|| CoreError::input("no such item"))?;
        // The row first (it is the flag the feed shows), then the sealed item: both must be what this
        // send takes.
        let takes = |secret: bool, after_reading: bool| match (secret, after_reading) {
            (_, true) => Err(contact(ContactError::SecretNotAllowed)),
            (true, false) if !hidden => Err(contact(ContactError::SecretNotAllowed)),
            (false, false) if hidden => Err(CoreError::input("this item is not hidden")),
            _ => Ok(()),
        };
        takes(row.secret, row.read_policy == "after_first_read")?;
        if row.status != ItemStatus::Readable {
            return Err(CoreError::input("this item cannot be read"));
        }
        let sealed = row
            .sealed
            .as_ref()
            .ok_or_else(|| CoreError::input("this item cannot be read"))?;
        let item = a.lsk.open_item(sealed, item_id)?;
        takes(
            item.secret,
            item.read_policy == crate::item::ReadPolicy::AfterFirstRead,
        )?;
        // The title, the text and the link go with the files, as the item has them: its plain text
        // and its Markdown, never its HTML. A text shown as HTML is shown as Markdown when there is
        // some, else as plain text.
        let text = item.text.as_ref().map(|t| OfferText {
            plain: t.plain.clone(),
            markdown: t.markdown.clone(),
            markdown_by_default: matches!(
                t.source_format,
                SourceFormat::Markdown | SourceFormat::Html
            ),
        });
        let message = clean_message(OfferMessage {
            title: item.title.clone(),
            text,
            url: item.url.clone(),
        })?;
        let removed = item.removed_slots();
        let slots: Vec<usize> = (0..item.attachments.len())
            .filter(|i| !removed.iter().any(|r| *r as usize == *i))
            .collect();
        if message.is_empty() && slots.is_empty() {
            return Err(CoreError::input("this item has nothing to send"));
        }
        let a = self.require_contacts()?;
        // Cheap refusals before any download.
        let needs = Needs::of(slots.len(), !message.is_empty(), hidden);
        self.store
            .read(|db| target_of(db, &a, &peer, needs))
            .map(|_| ())?;
        let mut wanted = Vec::with_capacity(slots.len());
        for slot in slots {
            let idx = u32::try_from(slot).map_err(|_| CoreError::input("too many attachments"))?;
            let base = &item.attachments[slot];
            let (file, enc) = self
                // Not a history transfer: a metered network never holds it back.
                .local_encrypted_copy(&row, &item, idx, &|| true)?
                .ok_or_else(|| CoreError::input("a file of this item is not available"))?;
            wanted.push(Wanted {
                name: sanitize_name(&base.name),
                size_hint: base.size,
                source: Source::Item {
                    item_id: item_id.to_owned(),
                    slot: idx,
                    att: Box::new(local_attachment(base, &file)),
                    enc,
                },
            });
        }
        self.send_wanted(&a, &peer, wanted, message, None, hidden)
    }

    /// The common part of every entry: checks, staging, the row, the first attempt.
    fn send_wanted(
        &self,
        a: &Arc<Active>,
        peer: &[u8; 16],
        wanted: Vec<Wanted>,
        message: OfferMessage,
        keep_secs: Option<u64>,
        hidden: bool,
    ) -> Result<String> {
        if wanted.is_empty() && message.is_empty() {
            return Err(CoreError::input("an offer carries files or a message"));
        }
        // A message needs a relay that serves its blob before a claim (and takes an offer without
        // files).
        if !message.is_empty()
            && !self
                .has_relay_feature(super::FEATURE_CONTACT_MESSAGES)
                .unwrap_or(false)
        {
            return Err(contact(ContactError::OfferFilesOnly));
        }
        // Padded like an item's payload: over 1 MiB is the answer an item gets, and so is a message
        // that would not leave room for what the recipient's item adds to it (§6.6).
        let padded = if message.is_empty() {
            None
        } else {
            let padded = encode_message(&message)?;
            let names: Vec<String> = wanted.iter().map(|w| w.name.clone()).collect();
            let json_len = crate::envelope::unpad_payload(&padded)?.len();
            if json_len + item_overhead_max(&names) >= MAX_PAYLOAD_LEN {
                return Err(CoreError::input("payload exceeds 1 MiB"));
            }
            Some(padded)
        };
        if let Some(k) = keep_secs {
            if !(1..=KEEP_SECS_MAX).contains(&k) {
                return Err(CoreError::input("keep_secs must be 1 to 2 592 000"));
            }
        }
        let needs = Needs::of(wanted.len(), !message.is_empty(), hidden);
        let target = self.store.read(|db| target_of(db, a, peer, needs))?;
        let limits = self.limits();
        check_limits(
            &wanted.iter().map(|w| w.size_hint).collect::<Vec<_>>(),
            limits.max_blob_bytes,
            limits.max_item_blob_bytes,
            limits.max_blobs_per_item,
        )?;
        let now = self.clock.now_ms();
        let own_space = parse_uuid(&a.space_id, "space id")?;
        // Does the manifest fit? Known before a byte is encrypted, from the names and sizes.
        let dry: Vec<ManifestFile> = wanted
            .iter()
            .map(|w| {
                Ok(ManifestFile {
                    blob_id: random_array()?,
                    name: w.name.clone(),
                    size: w.size_hint,
                    key: random_key()?,
                    nonce_prefix: random_array()?,
                })
            })
            .collect::<Result<_>>()?;
        build_offer(
            &OfferInput {
                offer_id: random_array()?,
                sender_space: own_space,
                recipient_space: *peer,
                sender_anchor: target.link.own_anchor,
                recipient_anchor: target.link.peer_anchor,
                created_at_ms: u64::try_from(now).unwrap_or(0),
                files: dry,
                message: match &padded {
                    Some(p) => Some(MessageBlob {
                        blob_id: random_array()?,
                        size: p.len() as u64,
                        key: random_key()?,
                        nonce_prefix: random_array()?,
                    }),
                    None => None,
                },
                keep_secs,
                hidden,
            },
            &target.recipients,
            &a.keys,
        )?;

        let offer_id: [u8; 16] = parse_uuid(&new_uuid()?, "offer id")?;
        let Some(_guard) = self.take_offer(&offer_id) else {
            return Err(CoreError::input("offer id in use"));
        };
        let max_blob = limits.max_blob_bytes;
        // Every staged blob: the files, then the message.
        let n_blobs = wanted.len() + usize::from(padded.is_some());
        let mut staged: Vec<Staged> = Vec::with_capacity(wanted.len());
        for (idx, w) in wanted.iter().enumerate() {
            match self.stage_offer_file(&offer_id, idx, &w.source, max_blob) {
                Ok(s) => staged.push(s),
                Err(e) => {
                    self.discard_staged_files(&offer_id, n_blobs);
                    return Err(e);
                }
            }
        }
        let total: u64 = staged.iter().map(|s| s.size).sum();
        if total > MAX_OFFER_BYTES {
            self.discard_staged_files(&offer_id, n_blobs);
            return Err(contact(ContactError::OfferTooLarge));
        }
        let staged_message = match &padded {
            Some(p) => match self.stage_offer_message(&offer_id, wanted.len(), p) {
                Ok(s) => Some(s),
                Err(e) => {
                    self.discard_staged_files(&offer_id, n_blobs);
                    return Err(e);
                }
            },
            None => None,
        };
        let created = u64::try_from(now).unwrap_or(0);
        // The relay lists the blobs of an offer by id, and the signature binds the list in the order
        // of the manifest (the files, then the message): blob `i` gets the `i`-th smallest id, so
        // both orders are the same.
        let mut ids = (0..n_blobs)
            .map(|_| new_uuid())
            .collect::<Result<Vec<_>>>()?;
        ids.sort_unstable();
        let message_blob = staged_message.as_ref().and_then(|s| {
            ids.pop().map(|blob_id| OutgoingBlob {
                blob_id,
                size: s.size,
            })
        });
        let blobs: Vec<OutgoingBlob> = ids
            .into_iter()
            .zip(&staged)
            .map(|(blob_id, s)| OutgoingBlob {
                blob_id,
                size: s.size,
            })
            .collect();
        let row = OutgoingOfferRow {
            offer_id,
            peer_space: *peer,
            state: OfferState::Uploading,
            created_at_ms: created,
            at_ms: created,
            expires_at_ms: created.saturating_add(OFFER_TTL_SECS.saturating_mul(1000)),
            recipients: target.recipients.iter().map(|r| r.ed25519).collect(),
            blobs,
            message_blob,
            names: wanted.iter().map(|w| w.name.clone()).collect(),
            total_bytes: total,
            // Nothing of a hidden message is kept, not even sealed: its blob is staged (§7.6).
            message: if hidden {
                OfferMessage::default()
            } else {
                message
            },
            hidden,
            dismissed: false,
            has_staging: true,
            has_staging_payload: true,
        };
        let staging = OutgoingStaging {
            keep_secs,
            files: staged
                .iter()
                .map(|s| StagedKey {
                    key: s.key.clone(),
                    nonce_prefix: s.nonce_prefix,
                })
                .collect(),
            message: staged_message.map(|s| StagedKey {
                key: s.key,
                nonce_prefix: s.nonce_prefix,
            }),
            envelope: None,
        };
        let written = self.store.tx(|db| {
            db.put_outgoing_offer_with(&a.lsk, &row, Some(&staging))?;
            db.set_contact_last_used(peer, created)?;
            Ok(())
        });
        if let Err(e) = written {
            self.discard_staged_files(&offer_id, n_blobs);
            return Err(e);
        }
        self.notify();
        // The row exists from here: whatever goes wrong next, the offer goes on at the next sync and
        // its id is returned. Only a refusal of the relay or the link ends the call with an error.
        let step = match self.drive_offer(a, &offer_id) {
            Ok(s) => s,
            Err(e) => {
                self.note(Domain::Contacts, e.code());
                let _ = self
                    .store
                    .tx(|db| self.diag(db, "outgoing_offer_deferred", e.code()));
                Step::Retry
            }
        };
        if let Step::Refused(e) = step {
            // `Ok(false)`: the offer ended and nothing is left; otherwise it exists at the relay or may
            // (a stored envelope, an unreadable status) and goes on.
            if let Ok(false) = self.end_offer(a, &offer_id, &e, true) {
                return Err(e);
            }
        }
        // Still uploading (cut, or not known to have ended): the person's other devices learn that the
        // offer exists, so that they show it.
        let _ = self.with_crypto(|c, db, a| match db.outgoing_offer(&a.lsk, &offer_id)? {
            Some(o) if o.state == OfferState::Uploading => {
                write_offer_state(c, db, a, &o, OfferState::Uploading, now)
            }
            _ => Ok(()),
        });
        self.notify();
        Ok(format_uuid(&offer_id))
    }

    /// Refuses a source path inside the store's own `files/` tree (the encrypted copies, and
    /// `files/cache/` where the decrypted attachments of hidden items are): a hidden item's file must
    /// not leave through the back door of a path (`secret_not_allowed`).
    fn refuse_store_path(&self, path: &str) -> Result<()> {
        let Ok(inside) = std::fs::canonicalize(self.store.file_path("files")) else {
            return Ok(());
        };
        match std::fs::canonicalize(path) {
            Ok(p) if p.starts_with(&inside) => Err(contact(ContactError::SecretNotAllowed)),
            _ => Ok(()),
        }
    }

    /// Encrypts one source into the staging file of file `idx` of an offer, chunk by chunk.
    fn stage_offer_file(
        &self,
        offer: &[u8; 16],
        idx: usize,
        source: &Source,
        max_blob_bytes: u64,
    ) -> Result<Staged> {
        let enc = offer_chunk_encryptor(
            offer,
            u32::try_from(idx).map_err(|_| CoreError::input("too many files"))?,
        )?;
        let dest = self.store.file_path(&staged_name(offer, idx));
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut out = std::fs::File::create(&dest)?;
        let written: Result<crate::stream::FinalizedAttachment> = (|| {
            let mut total: u64 = 0;
            let mut feed = |plain: &[u8]| -> Result<()> {
                total += plain.len() as u64;
                // The file grew since it was measured: stop at once.
                if total > MAX_OFFER_FILE_BYTES || encrypted_attachment_len(total) > max_blob_bytes
                {
                    return Err(contact(ContactError::OfferTooLarge));
                }
                out.write_all(&enc.update(plain)?)?;
                Ok(())
            };
            match source {
                Source::Path(path) => {
                    let mut src = std::fs::File::open(path)?;
                    let mut buf = Zeroizing::new(vec![0u8; CHUNK_SIZE]);
                    loop {
                        let n = read_full(&mut src, &mut buf)?;
                        if n == 0 {
                            break;
                        }
                        feed(&buf[..n])?;
                    }
                }
                Source::Item {
                    item_id,
                    slot,
                    att,
                    enc: path,
                } => {
                    let dec = ChunkDecryptor::new(item_id, *slot, att.as_ref())?;
                    let mut src = open_stream(path, att.as_ref())?;
                    let mut buf = vec![0u8; CHUNK_CIPHERTEXT_SIZE];
                    loop {
                        let n = read_full(&mut src, &mut buf)?;
                        if n == 0 {
                            break;
                        }
                        let plain = Zeroizing::new(dec.update(&buf[..n])?);
                        feed(&plain)?;
                    }
                    // Tampered or truncated: nothing of it is sent.
                    dec.finalize()?;
                }
            }
            let fin = enc.finalize()?;
            out.write_all(&fin.ciphertext)?;
            out.sync_all()?;
            Ok(fin)
        })();
        match written {
            Ok(fin) => Ok(Staged {
                key: Zeroizing::new(to_array::<32>(&fin.file_key, "file key")?),
                nonce_prefix: to_array::<19>(&fin.nonce_prefix, "nonce prefix")?,
                size: fin.size,
            }),
            Err(e) => {
                drop(out);
                let _ = std::fs::remove_file(&dest);
                Err(e)
            }
        }
    }

    /// Encrypts the padded message into the staging file of blob `idx` of an offer (the one after
    /// the files). It is at most 1 MiB, so it is encrypted in memory; the clear copy is zeroized.
    fn stage_offer_message(&self, offer: &[u8; 16], idx: usize, padded: &[u8]) -> Result<Staged> {
        let enc = offer_chunk_encryptor(
            offer,
            u32::try_from(idx).map_err(|_| CoreError::input("too many files"))?,
        )?;
        let dest = self.store.file_path(&staged_name(offer, idx));
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let written: Result<crate::stream::FinalizedAttachment> = (|| {
            let mut out = std::fs::File::create(&dest)?;
            for chunk in padded.chunks(CHUNK_SIZE) {
                out.write_all(&enc.update(chunk)?)?;
            }
            let fin = enc.finalize()?;
            out.write_all(&fin.ciphertext)?;
            out.sync_all()?;
            Ok(fin)
        })();
        match written {
            Ok(fin) => Ok(Staged {
                key: Zeroizing::new(to_array::<32>(&fin.file_key, "message key")?),
                nonce_prefix: to_array::<19>(&fin.nonce_prefix, "nonce prefix")?,
                size: fin.size,
            }),
            Err(e) => {
                let _ = std::fs::remove_file(&dest);
                Err(e)
            }
        }
    }

    /// Removes the staging files of an offer (best effort).
    fn discard_staged_files(&self, offer: &[u8; 16], count: usize) {
        for idx in 0..count {
            let _ = std::fs::remove_file(self.store.file_path(&staged_name(offer, idx)));
        }
    }

    // -----------------------------------------------------------------------------------------
    // Driving one offer to the relay
    // -----------------------------------------------------------------------------------------

    fn offer_state_now(&self, id: &[u8; 16]) -> Result<Option<OfferState>> {
        self.store.read(|db| db.outgoing_offer_state(id))
    }

    /// Uploads what is left of an offer and posts it. The caller holds the offer's guard. Never
    /// changes the state of the offer by itself except to `pending` (the caller settles the rest).
    fn drive_offer(&self, a: &Arc<Active>, id: &[u8; 16]) -> Result<Step> {
        let Some(row) = self.store.read(|db| db.outgoing_offer(&a.lsk, id))? else {
            return Ok(Step::Gone);
        };
        if row.state != OfferState::Uploading {
            return Ok(Step::Gone);
        }
        // The link may have changed since the offer was made (removed, suspended).
        if let Err(e) = self
            .store
            .read(|db| target_of(db, a, &row.peer_space, Needs::of_row(&row)))
        {
            return match e {
                CoreError::Contact(c) => Ok(Step::Refused(contact(c))),
                other => Err(other),
            };
        }
        // An offer this device holds no staging for was made on another device (a row built from its
        // record): never driven, never ended from here. The keys of its blobs (the files, the
        // message) are what this device holds of it once it is staged.
        let Some(staging) = self
            .store
            .read(|db| db.outgoing_staging(&a.lsk, id))?
            .filter(|s| !s.files.is_empty() || s.message.is_some())
        else {
            return Ok(Step::Gone);
        };
        let peer = peer_string(&row.peer_space);
        for (idx, blob) in row.all_blobs().enumerate() {
            if self.offer_state_now(id)? != Some(OfferState::Uploading) {
                return Ok(Step::Gone);
            }
            if let Err(step) = self.upload_offer_blob(id, &peer, idx, blob) {
                return Ok(step);
            }
        }
        let mut staging = staging;
        for attempt in 0..2 {
            if self.offer_state_now(id)? != Some(OfferState::Uploading) {
                return Ok(Step::Gone);
            }
            let envelope = match staging.envelope.clone() {
                Some(e) => e,
                None => match self.seal_offer(a, &row, &mut staging) {
                    Ok(e) => e,
                    Err(CoreError::Contact(c)) => return Ok(Step::Refused(contact(c))),
                    Err(e) => return Err(e),
                },
            };
            let post = PostOffer {
                offer_id: format_uuid(id),
                envelope,
                blob_ids: row.all_blobs().map(|b| b.blob_id.clone()).collect(),
                message_blob_id: row.message_blob.as_ref().map(|b| b.blob_id.clone()),
            };
            match self.authed(|| self.transport.contact_post_offer(&peer, &post)) {
                Ok(posted) => {
                    self.offer_posted(id, &row, posted.expires_at_ms)?;
                    return Ok(Step::Posted);
                }
                Err(e) => match e.contact_failure() {
                    // The contact's set is not the one the envelope was sealed to: read it again
                    // and seal a new envelope (the refused one was never stored).
                    Some(
                        ContactFailure::DeviceSetStale { .. }
                        | ContactFailure::DeviceSetConflict { .. },
                    ) if attempt == 0 => {
                        // The envelope may have been stored after all (a lost answer): ask before
                        // dropping it, and adopt what the relay holds.
                        if let Some(step) = self.adopt_existing(&row)? {
                            return Ok(step);
                        }
                        let _ = self.refresh_contact_devices(&peer);
                        staging.envelope = None;
                        self.store
                            .tx(|db| db.set_outgoing_staging(&a.lsk, id, Some(&staging)))?;
                    }
                    _ => return Ok(classify(e)),
                },
            }
        }
        Ok(Step::Retry)
    }

    /// Builds the envelope from the contact's devices **as the link accepts them now**, and keeps it
    /// with the row before anything is posted.
    fn seal_offer(
        &self,
        a: &Active,
        row: &OutgoingOfferRow,
        staging: &mut OutgoingStaging,
    ) -> Result<Vec<u8>> {
        let target = self
            .store
            .read(|db| target_of(db, a, &row.peer_space, Needs::of_row(row)))?;
        if staging.files.len() != row.blobs.len()
            || row.names.len() != row.blobs.len()
            || staging.message.is_some() != row.message_blob.is_some()
        {
            return Err(contact(ContactError::StagingLost));
        }
        let message = match (&row.message_blob, &staging.message) {
            (Some(blob), Some(key)) => Some(MessageBlob {
                blob_id: parse_uuid(&blob.blob_id, "blob id")?,
                size: blob.size,
                key: key.key.clone(),
                nonce_prefix: key.nonce_prefix,
            }),
            _ => None,
        };
        let mut files = Vec::with_capacity(row.blobs.len());
        for (i, blob) in row.blobs.iter().enumerate() {
            files.push(ManifestFile {
                blob_id: parse_uuid(&blob.blob_id, "blob id")?,
                name: row.names[i].clone(),
                size: blob.size,
                key: staging.files[i].key.clone(),
                nonce_prefix: staging.files[i].nonce_prefix,
            });
        }
        let built = build_offer(
            &OfferInput {
                offer_id: row.offer_id,
                sender_space: parse_uuid(&a.space_id, "space id")?,
                recipient_space: row.peer_space,
                sender_anchor: target.link.own_anchor,
                recipient_anchor: target.link.peer_anchor,
                created_at_ms: u64::try_from(self.clock.now_ms()).unwrap_or(0),
                files,
                message,
                keep_secs: staging.keep_secs,
                hidden: row.hidden,
            },
            &target.recipients,
            &a.keys,
        )?;
        staging.envelope = Some(built.envelope.clone());
        let ed: Vec<[u8; 32]> = target.recipients.iter().map(|r| r.ed25519).collect();
        self.store.tx(|db| {
            db.set_outgoing_staging(&a.lsk, &row.offer_id, Some(staging))?;
            db.set_outgoing_offer_recipients(&row.offer_id, &ed)?;
            Ok(())
        })?;
        Ok(built.envelope)
    }

    /// The relay has the offer: `pending`, nothing left to resume.
    fn offer_posted(
        &self,
        id: &[u8; 16],
        row: &OutgoingOfferRow,
        expires_at_ms: i64,
    ) -> Result<()> {
        let now = self.clock.now_ms();
        let applied = self.with_crypto(|c, db, a| {
            let Some(o) = db.outgoing_offer(&a.lsk, id)? else {
                return Ok(false);
            };
            if o.state != OfferState::Uploading {
                return Ok(false);
            }
            db.set_outgoing_offer_expiry(id, u64::try_from(expires_at_ms).unwrap_or(0))?;
            // No key and no envelope is kept; the empty staging says this device made the offer.
            db.set_outgoing_staging(&a.lsk, id, Some(&OutgoingStaging::owner_marker()))?;
            write_offer_state(c, db, a, &o, OfferState::Pending, now)?;
            Ok(true)
        })?;
        self.discard_staged_files(id, row.all_blobs().count());
        if !applied {
            // Withdrawn while the post was on its way: the relay has it, so take it back.
            let _ = self.authed(|| {
                self.transport
                    .contact_withdraw_offer(&peer_string(&row.peer_space), &format_uuid(id))
            });
        }
        Ok(())
    }

    /// Uploads one blob from the relay's `upload_offset` (`api-v1.md` §4.15.3).
    fn upload_offer_blob(
        &self,
        id: &[u8; 16],
        peer: &str,
        idx: usize,
        blob: &OutgoingBlob,
    ) -> std::result::Result<(), Step> {
        let size = encrypted_attachment_len(blob.size);
        let mut file = std::fs::File::open(self.store.file_path(&staged_name(id, idx)))
            .map_err(|_| Step::Refused(contact(ContactError::StagingLost)))?;
        // Where the relay is: its status if it holds the reservation, else a new reservation (which
        // is idempotent for the same size).
        let mut st = match self.authed(|| self.transport.contact_blob_status(peer, &blob.blob_id)) {
            Ok(s) => s,
            Err(e) if e.is_not_accepted() => self
                .authed(|| {
                    self.transport
                        .contact_create_blob(peer, &blob.blob_id, size)
                })
                .map_err(classify)?,
            Err(e) => return Err(classify(e)),
        };
        let part_max = self.limits().max_upload_part_bytes.max(1);
        let cap = usize::try_from(part_max.min(size)).map_err(|_| Step::Retry)?;
        let mut buf = vec![0u8; cap];
        let mut resyncs = 0;
        while st.upload_offset < size {
            if self.offer_state_now(id).ok().flatten() != Some(OfferState::Uploading) {
                return Err(Step::Gone);
            }
            let len =
                usize::try_from(part_max.min(size - st.upload_offset)).map_err(|_| Step::Retry)?;
            let chunk = &mut buf[..len];
            let offset = st.upload_offset;
            file.seek(SeekFrom::Start(offset))
                .and_then(|_| file.read_exact(chunk))
                .map_err(|e| Step::Refused(e.into()))?;
            match self.authed(|| {
                self.transport
                    .contact_put_blob_part(peer, &blob.blob_id, offset, chunk)
            }) {
                // The relay must move forward, and not past the end.
                Ok(next) if next > offset && next <= size => {
                    st.upload_offset = next;
                    resyncs = 0;
                }
                Ok(_) => return Err(Step::Retry),
                Err(e) => match e.contact_failure() {
                    Some(ContactFailure::UploadOffsetMismatch { upload_offset })
                        if resyncs < MAX_RESYNCS =>
                    {
                        resyncs += 1;
                        match upload_offset {
                            Some(o) => st.upload_offset = o,
                            None => st = self.blob_status_of(peer, blob)?,
                        }
                    }
                    // A part that was applied, whose answer was lost, completed the blob: what the
                    // relay holds says where to go on from.
                    Some(ContactFailure::BlobAttached) if resyncs < MAX_RESYNCS => {
                        resyncs += 1;
                        st = self.blob_status_of(peer, blob)?;
                    }
                    // The relay keeps naming other offsets: not a refusal, the offer goes on later.
                    Some(
                        ContactFailure::UploadOffsetMismatch { .. } | ContactFailure::BlobAttached,
                    ) => return Err(Step::Retry),
                    _ => return Err(classify(e)),
                },
            }
        }
        Ok(())
    }

    fn blob_status_of(
        &self,
        peer: &str,
        blob: &OutgoingBlob,
    ) -> std::result::Result<crate::runtime::transport::BlobStatus, Step> {
        self.authed(|| self.transport.contact_blob_status(peer, &blob.blob_id))
            .map_err(classify)
    }

    /// Asks the relay whether it holds the offer, and adopts what it says (`Some(step)` to stop with):
    /// a post whose answer was lost, or an envelope that was stored while this device thought it was
    /// refused, must not be sealed again or ended as failed. `pending` becomes `pending` here; an
    /// offer the relay already closed becomes what the relay reports. `None`: the relay does not know
    /// the offer (a `404` is one answer for every reason). A status that cannot be read is
    /// `Some(Step::Retry)`: nothing is decided without knowing.
    fn adopt_existing(&self, row: &OutgoingOfferRow) -> Result<Option<Step>> {
        let peer = peer_string(&row.peer_space);
        let id = format_uuid(&row.offer_id);
        let status = match self.authed(|| self.transport.contact_offer_status(&peer, &id)) {
            Ok(s) => s,
            Err(e) if e.is_not_accepted() => return Ok(None),
            Err(_) => return Ok(Some(Step::Retry)),
        };
        match status.state {
            SentOfferState::Pending => {
                self.offer_posted(&row.offer_id, row, status.expires_at_ms)?;
                Ok(Some(Step::Posted))
            }
            closed => {
                let next = match closed {
                    SentOfferState::Accepted => OfferState::Accepted,
                    SentOfferState::Withdrawn => OfferState::Withdrawn,
                    _ => OfferState::NotAccepted,
                };
                let now = self.clock.now_ms();
                self.with_crypto(|c, db, a| match db.outgoing_offer(&a.lsk, &row.offer_id)? {
                    Some(o) if o.state == OfferState::Uploading => {
                        db.set_outgoing_staging(
                            &a.lsk,
                            &row.offer_id,
                            Some(&OutgoingStaging::owner_marker()),
                        )?;
                        write_offer_state(c, db, a, &o, next, now)
                    }
                    _ => Ok(()),
                })?;
                self.discard_staged_files(&row.offer_id, row.all_blobs().count());
                Ok(Some(Step::Gone))
            }
        }
    }

    /// An offer that cannot go on: its reservations are given back (best effort, they lapse at the
    /// relay anyway), its staged files and keys are dropped. During the call that created it
    /// (`created_here`) nothing is left behind and the caller returns the error; afterwards the offer
    /// stays as `not_accepted` (the relay's `404`) or `failed`, and its other devices are told. The
    /// reason is kept in the diagnostic only (`why.code()`: the relay's code, or `upload_expired`,
    /// `staging_lost`...).
    ///
    /// **Only an offer this device holds the staging of is ended** (a row built from another device's
    /// record is that device's to end). An offer whose envelope was stored is first looked up at the
    /// relay ([`adopt_existing`](Self::adopt_existing)), and is not ended if the relay has it.
    /// Returns `false` when the offer was ended (or is not this device's), `true` when it goes on.
    fn end_offer(
        &self,
        a: &Arc<Active>,
        id: &[u8; 16],
        why: &CoreError,
        created_here: bool,
    ) -> Result<bool> {
        let Some(row) = self.store.read(|db| db.outgoing_offer(&a.lsk, id))? else {
            return Ok(false);
        };
        if row.state != OfferState::Uploading {
            return Ok(false);
        }
        let Some(staging) = self.store.read(|db| db.outgoing_staging(&a.lsk, id))? else {
            return Ok(false);
        };
        if staging.envelope.is_some() {
            if let Some(step) = self.adopt_existing(&row)? {
                let _ = step;
                return Ok(true);
            }
        }
        let peer = peer_string(&row.peer_space);
        for blob in row.all_blobs() {
            let _ = self.authed(|| self.transport.contact_delete_blob(&peer, &blob.blob_id));
        }
        self.discard_staged_files(id, row.all_blobs().count());
        let now = self.clock.now_ms();
        if created_here {
            self.store
                .tx(|db| db.delete_outgoing_offer(id).map(|_| ()))?;
        } else {
            let state = if matches!(why, CoreError::Contact(ContactError::NotAccepted)) {
                OfferState::NotAccepted
            } else {
                OfferState::Failed
            };
            self.with_crypto(|c, db, a| {
                let Some(o) = db.outgoing_offer(&a.lsk, id)? else {
                    return Ok(());
                };
                if o.state != OfferState::Uploading {
                    return Ok(());
                }
                db.set_outgoing_staging(&a.lsk, id, Some(&OutgoingStaging::owner_marker()))?;
                write_offer_state(c, db, a, &o, state, now)?;
                self.diag(db, "outgoing_offer_ended", why.code())
            })?;
        }
        self.notify();
        Ok(false)
    }

    /// An offer withdrawn on another device (its record was merged over this device's own row): the
    /// device that holds it takes the offer back at the relay too, gives the reservations back and
    /// drops what it staged. A `404`, a closed or a claimed offer is nothing left to do.
    fn settle_withdrawn_offers(&self, a: &Arc<Active>) -> Result<()> {
        let rows = self
            .store
            .read(|db| db.outgoing_offers(&a.lsk, None, Some(&[OfferState::Withdrawn])))?;
        for row in rows {
            if !row.has_staging {
                continue;
            }
            let Some(_guard) = self.take_offer(&row.offer_id) else {
                continue;
            };
            let peer = peer_string(&row.peer_space);
            let id = format_uuid(&row.offer_id);
            match self.authed(|| self.transport.contact_withdraw_offer(&peer, &id)) {
                Ok(()) => {}
                Err(e) => match e.contact_failure() {
                    Some(
                        ContactFailure::NotAccepted
                        | ContactFailure::OfferClosed
                        | ContactFailure::OfferClaimed,
                    ) => {}
                    // Not reached, or a temporary failure: again at the next sync.
                    _ => continue,
                },
            }
            for blob in row.all_blobs() {
                let _ = self.authed(|| self.transport.contact_delete_blob(&peer, &blob.blob_id));
            }
            self.discard_staged_files(&row.offer_id, row.all_blobs().count());
            self.store.tx(|db| {
                db.set_outgoing_staging(&a.lsk, &row.offer_id, None)
                    .map(|_| ())
            })?;
        }
        Ok(())
    }

    // -----------------------------------------------------------------------------------------
    // Resuming, polling
    // -----------------------------------------------------------------------------------------

    /// Goes on with the offers that are still `uploading` (a restart, a network failure): uploads
    /// what the relay does not hold and posts them. An offer the relay or the link refuses for good
    /// becomes `failed` (`not_accepted` for a `404`), and so does one that has been uploading for
    /// more than a day. Offline, nothing changes. Run after every sync; the app can call it too.
    pub fn resume_outgoing_offers(&self) -> Result<()> {
        let a = self.require_contacts_local()?;
        let rows = self
            .store
            .read(|db| db.outgoing_offers(&a.lsk, None, Some(&[OfferState::Uploading])))?;
        let mut first_err = None;
        for row in rows {
            // Only an offer this device holds the staging of: the row of an offer another device
            // made (built from its record) is that device's to drive, give up or end.
            if !row.has_staging {
                continue;
            }
            let Some(_guard) = self.take_offer(&row.offer_id) else {
                continue;
            };
            let now = u64::try_from(self.clock.now_ms()).unwrap_or(0);
            let step = if now.saturating_sub(row.created_at_ms) > UPLOAD_GIVE_UP_MS {
                Step::Refused(contact(ContactError::UploadExpired))
            } else {
                match self.drive_offer(&a, &row.offer_id) {
                    Ok(s) => s,
                    Err(e) => {
                        first_err.get_or_insert(e);
                        continue;
                    }
                }
            };
            match step {
                Step::Posted | Step::Gone | Step::Retry => {}
                Step::Refused(e) => {
                    if let Err(e) = self.end_offer(&a, &row.offer_id, &e, false) {
                        first_err.get_or_insert(e);
                    }
                }
            }
        }
        self.notify();
        first_err.map_or(Ok(()), Err)
    }

    /// Reads the answer of the relay for every offer waiting for one, and writes what changed (and
    /// the record that lets the other devices show it). `pending` covers "pending" and "being
    /// accepted"; a refusal, an expiry, a removal, a block and a `404` all read **not accepted**
    /// (`contacts-v1.md` §7.5). Offline, the offers keep their state. Goes through all of them and
    /// returns the first failure at the end.
    pub fn refresh_outgoing_offers(&self) -> Result<()> {
        let a = self.require_contacts()?;
        let rows = self
            .store
            .read(|db| db.outgoing_offers(&a.lsk, None, Some(&[OfferState::Pending])))?;
        let mut first_err = None;
        for row in rows {
            let peer = peer_string(&row.peer_space);
            let id = format_uuid(&row.offer_id);
            let next = match self.authed(|| self.transport.contact_offer_status(&peer, &id)) {
                Ok(s) => match s.state {
                    SentOfferState::Pending => continue,
                    SentOfferState::Accepted => OfferState::Accepted,
                    SentOfferState::NotAccepted => OfferState::NotAccepted,
                    SentOfferState::Withdrawn => OfferState::Withdrawn,
                },
                // One answer for an inactive link and an unknown offer: "not accepted".
                Err(e) if e.is_not_accepted() => OfferState::NotAccepted,
                Err(e) => {
                    first_err.get_or_insert(CoreError::from(e));
                    continue;
                }
            };
            let now = self.clock.now_ms();
            self.with_crypto(|c, db, a| match db.outgoing_offer(&a.lsk, &row.offer_id)? {
                Some(o) if o.state == OfferState::Pending => {
                    write_offer_state(c, db, a, &o, next, now)
                }
                _ => Ok(()),
            })?;
        }
        self.notify();
        first_err.map_or(Ok(()), Err)
    }

    /// What follows a sync when the relay offers contacts: the staged files nobody needs are swept,
    /// the offers still uploading go on, the offers waiting for an answer are read again (at most
    /// every 30 s). Best effort and silent, no lock of the sync held; nothing happens on a relay
    /// without contacts.
    pub(crate) fn advance_offers_if_due(&self) {
        if !self.contacts_available() || self.blocked().is_some() {
            return;
        }
        let Ok(a) = self.active() else {
            return;
        };
        let _ = self.settle_withdrawn_offers(&a);
        let _ = self.sweep_offer_staging(&a);
        let _ = self.resume_outgoing_offers();
        let now = self.clock.now_ms();
        if now >= self.offers_poll_due_ms.load(Ordering::SeqCst) {
            self.offers_poll_due_ms
                .store(now.saturating_add(POLL_EVERY_MS), Ordering::SeqCst);
            let _ = self.refresh_outgoing_offers();
        }
    }

    /// Removes the staged files of the offers that are not uploading any more (or never got a row: a
    /// crash between the staging and the row), and the keys of the ones that ended. A file of an
    /// offer a thread works on is left alone: the set of those is held for the whole sweep.
    fn sweep_offer_staging(&self, a: &Active) -> Result<()> {
        let running = lock(&self.offers_running)?;
        let rows = self
            .store
            .read(|db| db.outgoing_offers(&a.lsk, None, None))?;
        let live: BTreeSet<[u8; 16]> = rows
            .iter()
            .filter(|o| o.state == OfferState::Uploading)
            .map(|o| o.offer_id)
            .collect();
        if let Ok(entries) = std::fs::read_dir(self.store.file_path("outbox")) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let Some(id) = name
                    .strip_prefix("offer_")
                    .and_then(|r| r.get(..32))
                    .and_then(|h| hex::decode(h).ok())
                    .and_then(|b| <[u8; 16]>::try_from(b).ok())
                else {
                    continue;
                };
                if !live.contains(&id) && !running.contains(&id) {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        drop(running);
        // An offer that is over keeps no key and no envelope; the empty staging that says "this device
        // made it" stays (a withdrawal merged from another device is settled at the relay with it).
        // A cleared offer (a tombstone) holds nothing and is left alone.
        for o in rows
            .iter()
            .filter(|o| o.state != OfferState::Uploading && !o.dismissed && o.has_staging_payload)
        {
            self.store.tx(|db| {
                db.set_outgoing_staging(&a.lsk, &o.offer_id, Some(&OutgoingStaging::owner_marker()))
                    .map(|_| ())
            })?;
        }
        Ok(())
    }

    // -----------------------------------------------------------------------------------------
    // Withdrawing, reading
    // -----------------------------------------------------------------------------------------

    /// Takes an offer back (`contacts-v1.md` §7.5).
    ///
    /// * `uploading`: cancelled here; the reservations are given back.
    /// * `pending`: withdrawn at the relay. If the recipient is accepting it right now the relay
    ///   refuses and the call fails with **`offer_claimed`** ("too late, being accepted"): nothing
    ///   changes, and the offer may still be accepted. If it was accepted, `offer_closed` ("already
    ///   received") and the offer is shown as accepted. A `404` (the link is gone) leaves it
    ///   `not_accepted` and the call succeeds.
    /// * already withdrawn: nothing to do.
    /// * accepted, not accepted, failed: `offer_closed`.
    ///
    /// **The recipient's copy is never touched**: an offer that was accepted cannot be taken back, and
    /// nothing here deletes a file on the recipient's side.
    pub fn withdraw_offer(&self, offer_id: &str) -> Result<()> {
        let a = self.require_contacts()?;
        let id = parse_uuid(offer_id, "offer id")?;
        for _ in 0..2 {
            let row = self
                .store
                .read(|db| db.outgoing_offer(&a.lsk, &id))?
                .filter(|r| !r.dismissed)
                .ok_or(contact(ContactError::OfferNotFound))?;
            let now = self.clock.now_ms();
            // An offer still uploading is cancelled here only if this device holds it (its staging); the
            // row of another device's offer is withdrawn at the relay, where it may already be.
            let ours = row.has_staging;
            match row.state {
                OfferState::Withdrawn => return Ok(()),
                OfferState::Accepted | OfferState::NotAccepted | OfferState::Failed => {
                    return Err(contact(ContactError::OfferClosed))
                }
                OfferState::Uploading if ours => {
                    let cancelled = self.with_crypto(|c, db, a| {
                        let Some(o) = db.outgoing_offer(&a.lsk, &id)? else {
                            return Ok(false);
                        };
                        if o.state != OfferState::Uploading {
                            return Ok(false);
                        }
                        db.set_outgoing_staging(&a.lsk, &id, None)?;
                        write_offer_state(c, db, a, &o, OfferState::Withdrawn, now)?;
                        Ok(true)
                    })?;
                    if !cancelled {
                        // It was posted meanwhile: withdraw it at the relay below.
                        continue;
                    }
                    let peer = peer_string(&row.peer_space);
                    for blob in row.all_blobs() {
                        let _ = self
                            .authed(|| self.transport.contact_delete_blob(&peer, &blob.blob_id));
                    }
                    self.discard_staged_files(&id, row.all_blobs().count());
                    self.notify();
                    return Ok(());
                }
                OfferState::Pending | OfferState::Uploading => {
                    let uploading = row.state == OfferState::Uploading;
                    let peer = peer_string(&row.peer_space);
                    let answer = self.authed(|| {
                        self.transport
                            .contact_withdraw_offer(&peer, &format_uuid(&id))
                    });
                    let (next, result) = match answer {
                        Ok(()) => (OfferState::Withdrawn, Ok(())),
                        Err(e) => match e.contact_failure() {
                            Some(ContactFailure::OfferClaimed) => {
                                return Err(contact(ContactError::OfferClaimed))
                            }
                            // Closed at the relay: what the sender reads is the status, which says
                            // "accepted" (already received) or "not accepted".
                            Some(ContactFailure::OfferClosed) => {
                                let closed = match self.authed(|| {
                                    self.transport
                                        .contact_offer_status(&peer, &format_uuid(&id))
                                }) {
                                    Ok(s) if s.state == SentOfferState::Accepted => {
                                        OfferState::Accepted
                                    }
                                    Ok(s) if s.state == SentOfferState::Withdrawn => {
                                        OfferState::Withdrawn
                                    }
                                    Ok(_) => OfferState::NotAccepted,
                                    Err(_) => OfferState::Accepted,
                                };
                                (closed, Err(contact(ContactError::OfferClosed)))
                            }
                            // A `404` for an offer that was still uploading: it never reached the relay
                            // (or the link is gone): withdrawn, as asked. For a pending one: not accepted.
                            Some(ContactFailure::NotAccepted) if uploading => {
                                (OfferState::Withdrawn, Ok(()))
                            }
                            Some(ContactFailure::NotAccepted) => (OfferState::NotAccepted, Ok(())),
                            _ => return Err(e.into()),
                        },
                    };
                    self.with_crypto(|c, db, a| match db.outgoing_offer(&a.lsk, &id)? {
                        Some(o)
                            if matches!(o.state, OfferState::Pending | OfferState::Uploading) =>
                        {
                            // The relay is settled: this device has nothing left to take back.
                            db.set_outgoing_staging(&a.lsk, &id, None)?;
                            write_offer_state(c, db, a, &o, next, now)
                        }
                        _ => Ok(()),
                    })?;
                    self.notify();
                    return result;
                }
            }
        }
        Err(CoreError::input("the offer keeps changing"))
    }

    /// Clears a **finished** sent offer (`accepted`, `not_accepted`, `withdrawn`, `failed`) from the
    /// list of this device, so that old cards do not pile up. Needs no relay.
    ///
    /// * **Only the sender's own record goes.** Nothing is sent to the relay for the offer, the
    ///   recipient's copy and request are never touched, and no item is deleted (the sender never
    ///   deletes what the recipient holds). What this device still kept for the offer (names, sizes,
    ///   last record, keys, envelope, blob ids, staged files) is released.
    /// * **Local to this device in v1.** The row stays as a tombstone (ids, state, times: nothing
    ///   sensitive) that the person's other devices' records, a replayed event or a sync cannot
    ///   bring back; its time is set to the clearing, so the 30-day prune forgets it 30 days after
    ///   the person cleared it. The other devices keep their own list and clear it themselves.
    /// * `offer_not_finished` for an offer still `uploading` or `pending` (withdraw it first), and
    ///   for a `withdrawn` one whose withdrawal this device still has to settle at the relay (the
    ///   next sync does it); `offer_not_found` for an unknown id. An app shows the second case as
    ///   "being withdrawn". That settling runs only on a relay that offers contacts, so on a relay
    ///   without them such an offer stays blocked until the relay does.
    /// * Idempotent: clearing an offer already cleared is `Ok` (until the tombstone is pruned, then
    ///   `offer_not_found`).
    pub fn dismiss_outgoing_offer(&self, offer_id: &str) -> Result<()> {
        let a = self.require_contacts_local()?;
        let id = parse_uuid(offer_id, "offer id")?;
        // No thread works on a finished offer; if one does (a settlement of a withdrawal), the files
        // are left to the sweep rather than removed under it.
        let guard = self.take_offer(&id);
        let now = u64::try_from(self.clock.now_ms()).unwrap_or(0);
        // The check and the write are one transaction: the state cannot change in between.
        let released = self.store.tx(|db| {
            let row = db
                .outgoing_offer(&a.lsk, &id)?
                .ok_or(contact(ContactError::OfferNotFound))?;
            if row.dismissed {
                return Ok(false);
            }
            // Finished, and not a withdrawal this device still holds the marker of: that one is not
            // settled at the relay yet (`settle_withdrawn_offers`), and dropping the marker now would
            // leave the offer open there. `dismissable` is the rule the lists show.
            if !dismissable(row.state, row.has_staging) {
                return Err(contact(ContactError::OfferNotFinished));
            }
            db.dismiss_outgoing_offer(&a.lsk, &id, now)?;
            Ok(true)
        })?;
        if released {
            if guard.is_some() {
                // Normally gone already when an offer ends; best effort, and the sweep catches the rest.
                self.discard_staged_files(&id, MAX_OFFER_FILES + 1);
            }
            self.notify();
        }
        Ok(())
    }

    /// The offers this person sent, from any of their devices, newest first; of one contact when
    /// `peer` is given. An offer cleared on this device ([`dismiss_outgoing_offer`]
    /// (Self::dismiss_outgoing_offer)) is not listed.
    pub fn list_outgoing_offers(&self, peer: Option<&str>) -> Result<Vec<OutgoingOfferView>> {
        let a = self.require_contacts_local()?;
        let peer = peer.map(peer_bytes).transpose()?;
        let mut views = self.store.read(|db| {
            let mut out = Vec::new();
            for row in db.outgoing_offers(&a.lsk, peer.as_ref(), None)? {
                if row.dismissed {
                    continue;
                }
                out.push(view_of(&row));
            }
            Ok(out)
        })?;
        views.reverse();
        Ok(views)
    }

    /// One offer sent (`offer_not_found` if there is none by that id, or if it was cleared).
    pub fn outgoing_offer(&self, offer_id: &str) -> Result<OutgoingOfferView> {
        let a = self.require_contacts_local()?;
        let id = parse_uuid(offer_id, "offer id")?;
        self.store
            .read(|db| {
                Ok(db
                    .outgoing_offer(&a.lsk, &id)?
                    .filter(|r| !r.dismissed)
                    .map(|r| view_of(&r)))
            })?
            .ok_or(contact(ContactError::OfferNotFound))
    }
}

/// The limits of an offer (`contacts-v1.md` §6.1) and of the relay, on the sizes known before the
/// files are read. Everything above them is `offer_too_large`. No file is within the limits: an
/// offer may be a message alone (whether it is empty is checked with its message).
pub(super) fn check_limits(
    sizes: &[u64],
    max_blob_bytes: u64,
    max_item_blob_bytes: u64,
    max_blobs: u64,
) -> Result<()> {
    let too_large = || contact(ContactError::OfferTooLarge);
    if sizes.len() > MAX_OFFER_FILES || sizes.len() as u64 > max_blobs {
        return Err(too_large());
    }
    let mut total = 0u64;
    let mut wire_total = 0u64;
    for s in sizes {
        let wire = encrypted_attachment_len(*s);
        if *s > MAX_OFFER_FILE_BYTES || wire > max_blob_bytes {
            return Err(too_large());
        }
        total = total.saturating_add(*s);
        wire_total = wire_total.saturating_add(wire);
    }
    if total > MAX_OFFER_BYTES || wire_total > max_item_blob_bytes {
        return Err(too_large());
    }
    Ok(())
}
