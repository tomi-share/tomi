//! Accepting and refusing an offer (`spec/contacts-v1.md` §7.4; `spec/api-v1.md` §4.15.4).
//!
//! | what | entry point |
//! |------|-------------|
//! | take the files | [`Engine::accept_offer`] |
//! | say no | [`Engine::refuse_offer`] |
//! | finish or give back what a crash or a lost answer cut | `recover_incoming` (every read of the inbox), `recover_incoming_local` (at start) |
//!
//! ## Accepting is two-phase, and the sender never reads "accepted" for a file that was lost
//!
//! 1. **The item id is chosen first**, by this device (a random UUID v4: never the offer id, never a
//!    value the sender gave) and stored with the request. Then the fresh list of the offer is read
//!    (no blob), the stored envelope is **opened again** with it (the signature is verified again,
//!    the blobs are matched by id) and the offer is **claimed** (a lease of 15 minutes at the relay;
//!    another device's live lease is `offer_claimed`, shown as "handled elsewhere"). Only a device that
//!    holds the lease can read a blob.
//! 2. **Import.** Each blob is read with ranged `GET`s, decrypted chunk by chunk under the offer's keys
//!    and the offer's chunk AAD (any authentication failure rejects the offer, the length is the one
//!    the manifest authenticates), and **re-encrypted as it goes** as an ordinary attachment of the new
//!    item (new key, fresh nonce prefix, the AAD of that item) into `files/{item}_{i}.enc`. The
//!    plaintext is only ever in memory, one chunk at a time. The lease is renewed when it runs short.
//! 3. **The item** is built **only from the allowlist** ([`project`](crate::contacts::project): the
//!    sanitised names, a type from the fixed table, the provenance, an expiry only if the user chose
//!    "keep"; `secret` only if the offer is a hidden one (§7.6), and then without any thumbnail; a `secret`
//!    field, `read_policy`, `expires_at`, `source_device`, a declared type... are never read),
//!    stored as a queued item and sent by the **ordinary outbox** (a `stale_key_epoch` is the outbox's
//!    own catch-up and re-seal). The call waits until the relay has it.
//! 4. **Commit** (`POST …/commit` with the item id: the receipt). Only then is the request `accepted`,
//!    in one transaction with its ledger entry and the `OfferOutcome` the person's other devices read.
//!
//! **Any failure before the item is posted gives the offer back**: the claim is released, the staged
//! files and the queued item are dropped, the request is `pending` again (and a new try chooses a new
//! item id). A file that does not authenticate is the exception: the offer is rejected locally (it was
//! signed, so the refusal is attributed, in the ledger and published), and is never importable.
//!
//! **A crash.** Whatever stopped the process, the state on disk says what happened and
//! [`recover_incoming`](Engine::recover_incoming) reads it: a request with an item id whose item is
//! **posted** is claimed again (or renewed) and committed; whose item is not (never made, queued and
//! not sent, failed) gives the claim back, drops the staged files and the item, and goes back to
//! `pending`. So "accepted" is never written without the item, and no staged file outlives its
//! request. If the relay shows that the offer ended meanwhile (committed by the lost answer, or by
//! another device of the person, who then makes a second copy: accepted, documented) the item this
//! device holds is kept and the request is accepted.
//!
//! ## Locks
//!
//! None across a relay call. The work on one offer is exclusive through `Engine::incoming_running`
//! (a second `accept_offer` of the same offer on this device is `offer_claimed`); the item is made
//! and sent with the ordinary `enqueue`/`dispatch` locks, taken one at a time.

use std::io::Write;
use std::sync::Arc;

use zeroize::Zeroizing;

use crate::contacts::{mime_for, sanitize_name};
use crate::contacts::{
    open_offer_listed, project, AcceptedSet, ContactError, ImportedFile, Ledger, LinkState,
    LinkTrust, LocalImport, OfferLink, OfferOutcome, OpenedOffer, OutcomeKind, OutcomeRecord,
    VerificationLevel, MAX_OFFER_FILES,
};
use crate::crypto::{format_uuid, new_blob_id, new_item_id, parse_uuid, to_array};
use crate::error::{CoreError, Result};
use crate::format::{encrypted_attachment_len, CHUNK_CIPHERTEXT_SIZE, MAX_PAYLOAD_LEN};
use crate::item::Thumbnail;
use crate::pin::StateStatement;
use crate::runtime::actions::DispatchOutcome;
use crate::runtime::contact_transport::{
    ClosedOutcome, ContactFailure, ContactInbox, InboxOffer, InboxOfferState,
};
use crate::runtime::engine::{lock, Active, Crypto, Engine};
use crate::runtime::store::{
    encrypted_file_name, BlobUpload, ContactLinkRow, ContactRequestRow, Db, RequestAnswer,
    RequestState, SendStatus, CLAIMED_ELSEWHERE,
};
use crate::runtime::transport::RelayError;
use crate::stream::ChunkEncryptor;

use super::links::queue_state;

/// The lease is renewed when less than this is left of it (the relay allows two hours in all).
const LEASE_MARGIN_MS: i64 = 120_000;
/// Largest part asked of the relay in one ranged `GET`.
pub(super) const PART_MAX: u64 = 4 * 1024 * 1024;

fn contact(e: ContactError) -> CoreError {
    CoreError::Contact(e)
}

// ---------------------------------------------------------------------------------------------
// Tests: stopping as if the process died
// ---------------------------------------------------------------------------------------------

/// A point of [`Engine::accept_offer`] where a test makes the process "die": the call returns an
/// error **without any clean-up**, as a kill would leave the disk (`Engine::incoming_crash`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum AcceptStep {
    /// The relay granted the claim and the request is `claimed`.
    Claimed,
    /// Every file is re-encrypted into `files/`; no item exists yet.
    Staged,
    /// The item is queued in the outbox; nothing was sent.
    Enqueued,
    /// The relay has the item; the commit was not made.
    Posted,
}

#[cfg_attr(not(test), allow(dead_code))]
const CRASH_REASON: &str = "crash injected";

/// Why a request the relay closed is closed here: a word, never an answer of the person. The person's
/// own devices say what they did with it (`OfferOutcome`); the relay's word is not that.
pub(super) fn relay_reason(outcome: Option<ClosedOutcome>) -> &'static str {
    match outcome {
        Some(ClosedOutcome::Accepted) => "accepted_elsewhere",
        Some(ClosedOutcome::Refused) => "refused_elsewhere",
        Some(ClosedOutcome::Withdrawn) => "withdrawn",
        Some(ClosedOutcome::Expired) => "expired",
        None => "gone",
    }
}

fn is_crash(e: &CoreError) -> bool {
    matches!(e, CoreError::Internal { reason } if reason == CRASH_REASON)
}

/// The exclusive right to work on one received offer on this device.
pub(super) struct IncomingGuard<'a> {
    engine: &'a Engine,
    id: [u8; 16],
}

impl Drop for IncomingGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut set) = lock(&self.engine.incoming_running) {
            set.remove(&self.id);
        }
    }
}

/// Signs and queues the `OfferOutcome` of an answer, for the person's other devices
/// (`contacts-v1.md` §5.3). In the transaction of the answer it publishes.
pub(crate) fn publish_outcome(
    c: &Crypto,
    db: &Db<'_>,
    a: &Active,
    peer: &[u8; 16],
    offer: &[u8; 16],
    outcome: OutcomeKind,
    now: i64,
) -> Result<()> {
    let st = OfferOutcome::sign(
        &a.keys,
        OutcomeRecord {
            own_space: c.trust.space_id_bytes(),
            peer_space: *peer,
            offer_id: *offer,
            at_ms: u64::try_from(now).unwrap_or(0),
            outcome,
        },
    )?;
    queue_state(c, db, now, StateStatement::OfferOutcome(Box::new(st)))
}

/// The link a received offer is accepted on: active, not blocked, its devices known.
fn incoming_link(
    db: &Db<'_>,
    a: &Active,
    peer: &[u8; 16],
) -> Result<(ContactLinkRow, AcceptedSet)> {
    let link = db
        .contact_link(&a.lsk, peer)?
        .ok_or(contact(ContactError::NotAccepted))?;
    if link.status == LinkState::Removed
        || link.blocked
        || db.contact_anchor_blocked(&link.peer_anchor)?
    {
        return Err(contact(ContactError::NotAccepted));
    }
    if link.status == LinkState::Suspended {
        return Err(contact(ContactError::ContactSuspended));
    }
    match db.link_trust(peer)? {
        Some(LinkTrust::Active(set)) => Ok((link, set)),
        Some(LinkTrust::Suspended { .. }) => Err(contact(ContactError::ContactSuspended)),
        None => Err(CoreError::input(
            "the devices of this contact are not known yet",
        )),
    }
}

/// The files one import made, in the order of the manifest.
struct StagedFile {
    blob_id: String,
    key: Zeroizing<[u8; 32]>,
    nonce_prefix: [u8; 19],
    rel: String,
    /// Plaintext size.
    size: u64,
    /// The decrypted bytes of an image, kept in memory (never on disk) for its thumbnail.
    plain: Option<Zeroizing<Vec<u8>>>,
}

/// Makes the thumbnail of an image a contact sent, from its decrypted bytes and its MIME type (from
/// the fixed table, by its name), as the app makes those of the files it sends. `None`: no thumbnail.
pub type ThumbnailMaker<'a> = &'a (dyn Fn(&str, &[u8]) -> Option<Thumbnail> + Send + Sync);

/// The largest image whose thumbnail is made on acceptance: it is decrypted whole in memory.
pub const THUMBNAIL_SOURCE_MAX_BYTES: u64 = 32 * 1024 * 1024;
/// One thumbnail, and all those of one item: the budget the apps keep when they send (an item
/// travels in an envelope of about 1 MB).
pub const THUMBNAIL_MAX_BYTES: usize = 120 * 1024;
pub const THUMBNAILS_BUDGET_BYTES: usize = 384 * 1024;

/// The length of the JSON payload of an item just made (what is padded to at most 1 MiB).
fn payload_len(item: &crate::item::Item) -> usize {
    item.raw_payload.as_ref().map_or(0, |r| r.as_bytes().len())
}

/// What the maker returned, if it may travel: PNG or JPEG, not empty, within `THUMBNAIL_MAX_BYTES`
/// and what is left of `budget`.
fn keep_thumbnail(t: Option<Thumbnail>, budget: &mut usize) -> Option<Thumbnail> {
    let t = t?;
    let raster = matches!(t.mime.as_str(), "image/png" | "image/jpeg");
    if !raster || t.data.is_empty() || t.data.len() > THUMBNAIL_MAX_BYTES || t.data.len() > *budget
    {
        return None;
    }
    *budget -= t.data.len();
    Some(t)
}

impl Engine {
    /// Takes the right to work on a received offer, or `None` if a thread of this device has it.
    pub(super) fn take_incoming(&self, id: &[u8; 16]) -> Option<IncomingGuard<'_>> {
        let mut set = lock(&self.incoming_running).ok()?;
        set.insert(*id).then(|| IncomingGuard {
            engine: self,
            id: *id,
        })
    }

    #[cfg(test)]
    pub(crate) fn crash_at(&self, step: AcceptStep) {
        if let Ok(mut s) = lock(&self.incoming_crash) {
            *s = Some(step);
        }
    }

    #[cfg(test)]
    fn crash_point(&self, step: AcceptStep) -> Result<()> {
        if lock(&self.incoming_crash)?
            .take_if(|s| *s == step)
            .is_some()
        {
            return Err(CoreError::Internal {
                reason: CRASH_REASON.into(),
            });
        }
        Ok(())
    }

    #[cfg(not(test))]
    #[allow(clippy::unused_self)]
    fn crash_point(&self, _step: AcceptStep) -> Result<()> {
        Ok(())
    }

    // -----------------------------------------------------------------------------------------
    // Accepting
    // -----------------------------------------------------------------------------------------

    /// Accepts a request: claims the offer, imports its files as an ordinary item of this person's
    /// space, and returns the id of that item (see the module documentation). `keep` applies the
    /// sender's suggested keep time as an expiry of the item (`now + keep_secs`, computed here);
    /// without it, or when the sender suggested none, the item never expires.
    ///
    /// **Blocks** for the whole import (a download and an upload of up to 100 MiB): run it off the main
    /// thread. Errors, all typed ([`CoreError::code`]): `offer_not_found`, `offer_closed` (already
    /// answered, or ended at the relay: the request is closed accordingly), `offer_expired`,
    /// `offer_claimed` (another device holds it, or this one is already on it),
    /// `not_accepted` / `contact_suspended` (the link is not usable), `offer_file_invalid` (a file does
    /// not authenticate: the offer is rejected for good), and the network's own failure, after which
    /// the request is `pending` again and nothing is left behind (once the item is posted and only the
    /// commit is left, the request stays `accepting` and the next sync commits it).
    pub fn accept_offer(&self, offer_id: &str, keep: bool) -> Result<String> {
        self.accept_offer_with(offer_id, keep, None)
    }

    /// [`accept_offer`](Self::accept_offer), with the app's maker of thumbnails: each image of the
    /// offer (up to `THUMBNAIL_SOURCE_MAX_BYTES`) gets a thumbnail made here, by this person's own
    /// device, as for the files they send. A maker that fails or returns nothing only costs the
    /// thumbnail.
    pub fn accept_offer_with(
        &self,
        offer_id: &str,
        keep: bool,
        thumbnails: Option<ThumbnailMaker<'_>>,
    ) -> Result<String> {
        let a = self.require_contacts()?;
        let id = parse_uuid(offer_id, "offer id")?;
        let Some(_guard) = self.take_incoming(&id) else {
            return Err(contact(ContactError::OfferClaimed));
        };
        let req = self.open_request(&id)?;
        self.accept_request(&a, req, keep, thumbnails)
    }

    /// The request, if it can still be answered: `offer_not_found`, `offer_expired`, `offer_closed`.
    /// One whose 7 days are over is closed here (a claim of this device included).
    fn open_request(&self, id: &[u8; 16]) -> Result<ContactRequestRow> {
        let req = self
            .store
            .read(|db| db.contact_request(id))?
            .ok_or(contact(ContactError::OfferNotFound))?;
        match req.state {
            RequestState::Pending | RequestState::Claimed => {}
            RequestState::Expired => return Err(contact(ContactError::OfferExpired)),
            _ => return Err(contact(ContactError::OfferClosed)),
        }
        let now = u64::try_from(self.clock.now_ms()).unwrap_or(0);
        if now >= req.expires_at_ms {
            if let Some(item) = &req.item_id {
                self.drop_import(item);
            }
            self.store.tx(|db| {
                if req.state == RequestState::Claimed {
                    db.release_contact_request(id)?;
                }
                db.set_contact_request_item(id, None)?;
                db.expire_contact_requests(now).map(|_| ())
            })?;
            self.notify();
            return Err(contact(ContactError::OfferExpired));
        }
        Ok(req)
    }

    fn accept_request(
        &self,
        a: &Arc<Active>,
        req: ContactRequestRow,
        keep: bool,
        thumbnails: Option<ThumbnailMaker<'_>>,
    ) -> Result<String> {
        let offer = req.offer_id;
        let offer_s = format_uuid(&offer);
        let (link, set) = self
            .store
            .read(|db| incoming_link(db, a, &req.peer_space))?;
        // What an earlier try left, read before anything is asked: an item the relay has only needs
        // its commit (a second press of "accept" after the receipt was lost), a queued one only needs
        // to be sent, and an id that was ever dropped is never used again.
        let mut resume = false;
        let mut keep_id = req.item_id.clone();
        if let Some(item) = &req.item_id {
            match self.store.read(|db| db.item(item))?.map(|r| r.send_status) {
                Some(Some(SendStatus::Sent)) => {
                    self.settle_posted(&offer, &req.peer_space, item, false)?;
                    return Ok(item.clone());
                }
                Some(Some(SendStatus::Queued)) => resume = true,
                Some(_) => {
                    self.drop_import(item);
                    keep_id = None;
                }
                None => {
                    self.drop_staged_files(item);
                    if self.store.read(|db| db.is_tombstoned(item))? {
                        keep_id = None;
                    }
                }
            }
        }
        // The id of the new item is this device's own and is stored before anything is asked.
        let item_id = match keep_id {
            Some(i) => i,
            None => {
                let i = new_item_id()?;
                self.store
                    .tx(|db| db.set_contact_request_item(&offer, Some(&i)).map(|_| ()))?;
                i
            }
        };
        // The relay's list of the offer, to open it again: no blob.
        let listing = self.authed(|| self.transport.contact_inbox())?;
        let Some(entry) = listing
            .offers
            .iter()
            .find(|o| o.offer_id.eq_ignore_ascii_case(&offer_s))
        else {
            return Err(self.close_ended(&offer, Some(&listing)));
        };
        if entry.state == InboxOfferState::Claimed && !entry.claimed_by_me {
            self.mark_elsewhere(&offer);
            return Err(contact(ContactError::OfferClaimed));
        }
        let opened = self.reopen(a, &req, &link, &set, entry)?;
        // What the link says of the sending device now, not when the offer arrived.
        self.store.tx(|db| {
            db.set_contact_request_sender_confirmed(&offer, opened.sender_confirmed)
                .map(|_| ())
        })?;
        let lease = match self.authed(|| self.transport.contact_claim(&offer_s)) {
            Ok(l) => l,
            Err(e) => return Err(self.claim_refused(&offer, e)),
        };
        self.store.tx(|db| {
            db.claim_contact_request(&offer, &item_id, u64::try_from(lease).unwrap_or(0))?;
            db.set_contact_request_reason(&offer, None).map(|_| ())
        })?;
        self.notify();
        let mut lease = lease;
        self.import_and_commit(
            a, &req, &link, &opened, &item_id, keep, resume, &mut lease, thumbnails,
        )?;
        Ok(item_id)
    }

    /// The stored envelope, opened again with the relay's current list of its blobs.
    fn reopen(
        &self,
        a: &Active,
        req: &ContactRequestRow,
        link: &ContactLinkRow,
        set: &AcceptedSet,
        entry: &InboxOffer,
    ) -> Result<OpenedOffer> {
        let envelope = req
            .envelope
            .as_deref()
            .ok_or_else(|| CoreError::input("this request holds no envelope"))?;
        let mut blobs = Vec::with_capacity(entry.blobs.len());
        for b in &entry.blobs {
            blobs.push((
                parse_uuid(&b.blob_id, "blob id")
                    .map_err(|_| contact(ContactError::OfferBlobMismatch))?,
                b.size,
            ));
        }
        let own_space = parse_uuid(&a.space_id, "space id")?;
        let ledger = Ledger::from_entries(
            self.store
                .read(|db| db.contact_ledger_entries(&req.peer_space))?,
        );
        open_offer_listed(
            envelope,
            &blobs,
            &OfferLink::new(
                req.peer_space,
                own_space,
                link.peer_anchor,
                link.own_anchor,
                set,
            ),
            &a.keys,
            u64::try_from(self.clock.now_ms()).unwrap_or(0),
            &ledger,
        )
    }

    /// What a refused claim means: another device holds the offer, it ended, or it is gone.
    fn claim_refused(&self, offer: &[u8; 16], e: RelayError) -> CoreError {
        match e.contact_failure() {
            Some(ContactFailure::OfferClaimed) => {
                self.mark_elsewhere(offer);
                contact(ContactError::OfferClaimed)
            }
            Some(ContactFailure::OfferClosed | ContactFailure::NotAccepted) => {
                self.close_ended(offer, None)
            }
            _ => e.into(),
        }
    }

    /// The request shows that another device of the person holds the offer.
    fn mark_elsewhere(&self, offer: &[u8; 16]) {
        let _ = self.store.tx(|db| {
            db.set_contact_request_reason(offer, Some(CLAIMED_ELSEWHERE))
                .map(|_| ())
        });
        self.notify();
    }

    /// The relay says the offer is over (or does not know it): the request is closed with what the
    /// relay reports (`listing`, read now if not given), and the caller is told `offer_closed`.
    fn close_ended(&self, offer: &[u8; 16], listing: Option<&ContactInbox>) -> CoreError {
        let fetched;
        let listing = match listing {
            Some(l) => Some(l),
            None => {
                fetched = self.authed(|| self.transport.contact_inbox()).ok();
                fetched.as_ref()
            }
        };
        let id = format_uuid(offer);
        let outcome = listing
            .and_then(|l| {
                l.closed
                    .iter()
                    .find(|c| c.offer_id.eq_ignore_ascii_case(&id))
            })
            .map(|c| c.outcome);
        let now = u64::try_from(self.clock.now_ms()).unwrap_or(0);
        let _ = self.store.tx(|db| {
            if let Some(item) = db.contact_request(offer)?.and_then(|r| r.item_id) {
                if !db.item_exists(&item)? {
                    db.set_contact_request_item(offer, None)?;
                }
            }
            db.close_contact_request_by_relay(offer, relay_reason(outcome), now)
                .map(|_| ())
        });
        self.notify();
        contact(ContactError::OfferClosed)
    }

    /// Import, post, commit; what fails before the item exists gives the offer back. **Once the item
    /// is stored it is never dropped on a network error**: the relay may hold it already (the answer
    /// was lost), so the request stays claimed with its item id and the next read sends it again
    /// (the post is idempotent) and commits. Only an item the outbox gave up on gives the offer back.
    #[allow(clippy::too_many_arguments)]
    fn import_and_commit(
        &self,
        a: &Arc<Active>,
        req: &ContactRequestRow,
        link: &ContactLinkRow,
        opened: &OpenedOffer,
        item_id: &str,
        keep: bool,
        resume: bool,
        lease: &mut i64,
        thumbnails: Option<ThumbnailMaker<'_>>,
    ) -> Result<()> {
        self.crash_point(AcceptStep::Claimed)?;
        if !resume {
            self.drop_staged_files(item_id);
            if let Err(e) =
                self.stage_and_enqueue(a, req, link, opened, item_id, keep, lease, thumbnails)
            {
                return Err(self.give_back(req, item_id, e));
            }
            self.crash_point(AcceptStep::Enqueued)?;
        }
        self.send_queued(req, item_id)?;
        self.crash_point(AcceptStep::Posted)?;
        self.settle_posted(&req.offer_id, &req.peer_space, item_id, true)
    }

    /// Sends the queued item through the ordinary outbox and waits for the relay to have it.
    fn send_queued(&self, req: &ContactRequestRow, item_id: &str) -> Result<()> {
        match self.dispatch(item_id)? {
            DispatchOutcome::Sent => Ok(()),
            // The outbox gave it up (the relay refuses it for good), or it is gone: nothing is held.
            DispatchOutcome::Failed | DispatchOutcome::NotFound => Err(self.give_back(
                req,
                item_id,
                CoreError::Network {
                    reason: "the item could not be sent".into(),
                },
            )),
            // Not known to be at the relay or not: it stays, queued, and the next read goes on.
            DispatchOutcome::RetryLater => Err(CoreError::Network {
                reason: "the item is queued: the next sync sends it".into(),
            }),
        }
    }

    /// Re-encrypts the files and makes the item, queued in the outbox (nothing is sent yet).
    #[allow(clippy::too_many_arguments)]
    fn stage_and_enqueue(
        &self,
        a: &Arc<Active>,
        req: &ContactRequestRow,
        link: &ContactLinkRow,
        opened: &OpenedOffer,
        item_id: &str,
        keep: bool,
        lease: &mut i64,
        thumbnails: Option<ThumbnailMaker<'_>>,
    ) -> Result<()> {
        let offer_s = format_uuid(&req.offer_id);
        // A hidden item has no thumbnail: no decrypted image is handed to the app (§7.6).
        let thumbnails = thumbnails.filter(|_| !opened.manifest.hidden);
        // The message is the one read when the offer arrived (§6.6): its blob is never imported as a
        // file. A request without its preview (it should not happen) reads it again from the relay.
        let message = match self
            .store
            .read(|db| db.contact_request_preview(&a.lsk, &req.offer_id))?
        {
            Some(p) => p.message,
            None => self.read_offer_message(&offer_s, opened)?,
        };
        let mut staged = Vec::with_capacity(opened.manifest.files.len());
        // The thumbnails, in the order of the files, within the budget of one item. Each one is made
        // as soon as its file is staged, and the decrypted bytes are dropped (zeroed) right after:
        // never more than one image in memory. No image is kept once the budget is spent.
        let mut budget = THUMBNAILS_BUDGET_BYTES;
        let mut made: Vec<Option<Thumbnail>> = Vec::with_capacity(opened.manifest.files.len());
        for (idx, file) in opened.manifest.files.iter().enumerate() {
            let mime = mime_for(&sanitize_name(&file.name));
            let image = thumbnails.is_some()
                && budget > 0
                && mime.starts_with("image/")
                && file.size <= THUMBNAIL_SOURCE_MAX_BYTES;
            let mut one =
                self.stage_blob(&req.offer_id, &offer_s, opened, item_id, idx, lease, image)?;
            let plain = one.plain.take();
            let t = match (thumbnails, plain.as_deref()) {
                // The maker is the app's code: a panic there (where panics unwind) only costs the
                // thumbnail.
                (Some(make), Some(bytes)) => {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make(mime, bytes)))
                        .ok()
                        .flatten()
                }
                _ => None,
            };
            drop(plain);
            made.push(keep_thumbnail(t, &mut budget));
            staged.push(one);
        }
        self.crash_point(AcceptStep::Staged)?;
        // The request may have been closed meanwhile (the contact was removed, another device
        // answered): nothing is queued then.
        if !self
            .store
            .read(|db| db.contact_request(&req.offer_id))?
            .is_some_and(|r| {
                r.state == RequestState::Claimed
                    || (r.state == RequestState::Pending && r.item_id.as_deref() == Some(item_id))
            })
        {
            return Err(contact(ContactError::OfferClosed));
        }
        let now = self.clock.now_ms();
        let mut local = LocalImport {
            new_item_id: item_id.to_owned(),
            device_id: a.device_id.clone(),
            now_ms: u64::try_from(now).unwrap_or(0),
            files: staged
                .iter()
                .zip(made)
                .map(|(s, thumbnail)| ImportedFile {
                    blob_id: s.blob_id.clone(),
                    key: s.key.clone(),
                    nonce_prefix: s.nonce_prefix,
                    thumbnail,
                })
                .collect(),
            petname: if link.petname.is_empty() {
                link.presented_name.clone()
            } else {
                link.petname.clone()
            },
            level: link.level.unwrap_or(VerificationLevel::Remote),
            apply_keep: keep,
            message,
        };
        // A long message leaves less room for the thumbnails: the last ones are left out until the
        // item fits (the sender left room for the rest, §6.6).
        let mut item = project(opened, &local)?;
        while payload_len(&item) >= MAX_PAYLOAD_LEN {
            let Some(t) = local.files.iter_mut().rev().find(|f| f.thumbnail.is_some()) else {
                break;
            };
            t.thumbnail = None;
            item = project(opened, &local)?;
        }
        let uploads: Vec<BlobUpload> = staged
            .iter()
            .map(|s| BlobUpload {
                blob_id: s.blob_id.clone(),
                size: encrypted_attachment_len(s.size),
                path: s.rel.clone(),
            })
            .collect();
        self.store_queued_item(&item, &uploads, self.limits().max_envelope_bytes, now, 0)?;
        self.notify();
        Ok(())
    }

    /// Reads one blob with ranged requests, decrypts it under the offer's keys and AAD, and writes it
    /// re-encrypted as attachment `idx` of the new item (`files/{item}_{idx}.enc`). `keep_plain`:
    /// the decrypted bytes are also kept in memory, for a thumbnail.
    #[allow(clippy::too_many_arguments)]
    fn stage_blob(
        &self,
        offer: &[u8; 16],
        offer_s: &str,
        opened: &OpenedOffer,
        item_id: &str,
        idx: usize,
        lease: &mut i64,
        keep_plain: bool,
    ) -> Result<StagedFile> {
        let file = &opened.manifest.files[idx];
        let index = u32::try_from(idx).map_err(|_| CoreError::input("too many files"))?;
        let blob_s = format_uuid(&file.blob_id);
        let wire_size = opened.blob_sizes[idx];
        let dec = opened.chunk_decryptor(index)?;
        let enc = ChunkEncryptor::new(item_id, index)?;
        let rel = encrypted_file_name(item_id, index);
        let dest = self.store.file_path(&rel);
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut out = std::fs::File::create(&dest)?;
        // What the relay holds is read as the offer says; what does not authenticate is the offer's
        // fault, whatever the cause.
        let invalid = |e: CoreError| match e {
            CoreError::DecryptionFailed
            | CoreError::StreamTruncated
            | CoreError::StreamTrailingData => contact(ContactError::OfferFileInvalid),
            other => other,
        };
        let part = self
            .limits()
            .max_upload_part_bytes
            .clamp(CHUNK_CIPHERTEXT_SIZE as u64, PART_MAX);
        let mut kept = keep_plain
            .then(|| Zeroizing::new(Vec::with_capacity(usize::try_from(file.size).unwrap_or(0))));
        let result: Result<crate::stream::FinalizedAttachment> = (|| {
            let mut offset = 0u64;
            while offset < wire_size {
                self.renew_lease(offer, offer_s, lease)?;
                let len = part.min(wire_size - offset);
                let data = self
                    .authed(|| {
                        self.transport
                            .contact_download(offer_s, &blob_s, offset, len)
                    })
                    .map_err(CoreError::from)?;
                if data.is_empty() || data.len() as u64 > len {
                    return Err(CoreError::Network {
                        reason: "the relay answered a range it was not asked".into(),
                    });
                }
                let plain = Zeroizing::new(dec.update(&data).map_err(invalid)?);
                out.write_all(&enc.update(&plain)?)?;
                if let Some(k) = kept.as_mut() {
                    if u64::try_from(k.len().saturating_add(plain.len())).unwrap_or(u64::MAX)
                        > file.size
                    {
                        return Err(contact(ContactError::OfferFileInvalid));
                    }
                    k.extend_from_slice(&plain);
                }
                offset += data.len() as u64;
            }
            dec.finalize().map_err(invalid)?;
            let fin = enc.finalize()?;
            out.write_all(&fin.ciphertext)?;
            out.sync_all()?;
            // The length is the one the signed manifest authenticates.
            if fin.size != file.size {
                return Err(contact(ContactError::OfferFileInvalid));
            }
            Ok(fin)
        })();
        match result {
            Ok(fin) => Ok(StagedFile {
                blob_id: new_blob_id()?,
                key: Zeroizing::new(to_array::<32>(&fin.file_key, "file key")?),
                nonce_prefix: to_array::<19>(&fin.nonce_prefix, "nonce prefix")?,
                rel,
                size: fin.size,
                plain: kept,
            }),
            Err(e) => {
                drop(out);
                let _ = std::fs::remove_file(&dest);
                Err(e)
            }
        }
    }

    /// Claims again when the lease runs short: the relay allows two hours in all.
    fn renew_lease(&self, offer: &[u8; 16], offer_s: &str, lease: &mut i64) -> Result<()> {
        if *lease - self.server_now_ms() > LEASE_MARGIN_MS {
            return Ok(());
        }
        match self.authed(|| self.transport.contact_claim(offer_s)) {
            Ok(next) => {
                self.store.tx(|db| {
                    db.set_contact_request_lease(offer, u64::try_from(next).unwrap_or(0))
                        .map(|_| ())
                })?;
                *lease = next;
                Ok(())
            }
            Err(e) => Err(self.claim_refused(offer, e)),
        }
    }

    /// An import that failed before the item was posted: the offer is given back (the claim is
    /// released, the staged files and the queued item are dropped, the request is `pending`), or, for
    /// a file that does not authenticate, rejected for good. The error is returned as it was.
    fn give_back(&self, req: &ContactRequestRow, item_id: &str, e: CoreError) -> CoreError {
        if is_crash(&e) {
            return e;
        }
        let offer_s = format_uuid(&req.offer_id);
        self.drop_import(item_id);
        if matches!(e, CoreError::Contact(ContactError::OfferFileInvalid)) {
            let _ = self.reject_locally(req, ContactError::OfferFileInvalid);
            return e;
        }
        let _ = self.authed(|| self.transport.contact_release(&offer_s));
        let _ = self.store.tx(|db| {
            if let Some(row) = db.contact_request(&req.offer_id)? {
                if row.state == RequestState::Claimed {
                    db.release_contact_request(&req.offer_id)?;
                }
            }
            db.set_contact_request_item(&req.offer_id, None).map(|_| ())
        });
        self.notify();
        e
    }

    /// Refuses an offer this device read **after** its signature verified, without asking the user:
    /// attributed, so it is in the ledger and published (`rejected`), and the relay is told.
    fn reject_locally(&self, req: &ContactRequestRow, why: ContactError) -> Result<()> {
        let now = self.clock.now_ms();
        self.with_crypto(|c, db, a| {
            let at = u64::try_from(now).unwrap_or(0);
            db.answer_contact_request(&req.offer_id, RequestAnswer::Rejected, at)?;
            db.set_contact_request_closing_reason(&req.offer_id, why.code())?;
            db.set_contact_request_item(&req.offer_id, None)?;
            publish_outcome(
                c,
                db,
                a,
                &req.peer_space,
                &req.offer_id,
                OutcomeKind::Rejected,
                now,
            )
        })?;
        let _ = self.authed(|| self.transport.contact_refuse(&format_uuid(&req.offer_id)));
        self.notify();
        Ok(())
    }

    /// The item is posted: commit it (claiming again first when this device no longer holds the
    /// claim), then the request is accepted **by the receipt** and by nothing else. A network
    /// failure, or another device's live lease, leaves the request as it is and nothing is published:
    /// the next read goes on. What the relay says of an offer that is over decides the request, but
    /// the item this device holds is always kept (see [`Self::commit_refused`]).
    fn settle_posted(
        &self,
        offer: &[u8; 16],
        peer: &[u8; 16],
        item_id: &str,
        claimed: bool,
    ) -> Result<()> {
        let offer_s = format_uuid(offer);
        if claimed {
            // The upload may have outlasted the lease: renew it, a refusal is the relay's to judge at
            // the commit.
            let mut lease = self
                .store
                .read(|db| db.contact_request(offer))?
                .and_then(|r| r.lease_expires_at_ms)
                .map_or(0, |l| i64::try_from(l).unwrap_or(0));
            let _ = self.renew_lease(offer, &offer_s, &mut lease);
        } else {
            match self.authed(|| self.transport.contact_claim(&offer_s)) {
                Ok(lease) => self.store.tx(|db| {
                    db.claim_contact_request(offer, item_id, u64::try_from(lease).unwrap_or(0))
                        .map(|_| ())
                })?,
                Err(e) => return self.commit_refused(offer, peer, e),
            }
        }
        match self.authed(|| self.transport.contact_commit(&offer_s, item_id)) {
            Ok(()) => self.finish_accepted(offer, peer),
            Err(RelayError::Api(p)) if p.status == 422 => {
                self.repost_and_commit(offer, peer, item_id)
            }
            Err(e) => self.commit_refused(offer, peer, e),
        }
    }

    /// The relay refused a claim or a commit of an item this device holds.
    ///
    /// * `offer_claimed`: another device holds a live lease. The request is left as it is, nothing is
    ///   published, the next read tries again.
    /// * `offer_closed` / `not_accepted`: the offer is over. If the relay says it was **accepted** the
    ///   request is accepted (the person has the files); anything else closes the request with what the
    ///   relay says, **never as accepted or refused, never in the ledger** (only an `OfferOutcome` of
    ///   the person's own devices says that). The posted item is kept either way.
    /// * anything else (the network): the request is left as it is.
    fn commit_refused(&self, offer: &[u8; 16], peer: &[u8; 16], e: RelayError) -> Result<()> {
        match e.contact_failure() {
            Some(ContactFailure::OfferClaimed) => Err(contact(ContactError::OfferClaimed)),
            Some(ContactFailure::OfferClosed) => match self.closed_outcome(offer)? {
                Some(ClosedOutcome::Accepted) => self.finish_accepted(offer, peer),
                other => self.close_keeping_item(offer, other),
            },
            Some(ContactFailure::NotAccepted) => self.close_keeping_item(offer, None),
            _ => Err(e.into()),
        }
    }

    /// What the relay reports of an offer that ended (its list of the last 48 hours).
    fn closed_outcome(&self, offer: &[u8; 16]) -> Result<Option<ClosedOutcome>> {
        let id = format_uuid(offer);
        let inbox = self.authed(|| self.transport.contact_inbox())?;
        Ok(inbox
            .closed
            .iter()
            .find(|c| c.offer_id.eq_ignore_ascii_case(&id))
            .map(|c| c.outcome))
    }

    /// Closes a request the relay ended, keeping the item this device holds as an ordinary item.
    fn close_keeping_item(&self, offer: &[u8; 16], outcome: Option<ClosedOutcome>) -> Result<()> {
        let now = u64::try_from(self.clock.now_ms()).unwrap_or(0);
        self.store.tx(|db| {
            db.close_contact_request_by_relay(offer, relay_reason(outcome), now)?;
            db.set_contact_request_item(offer, None).map(|_| ())
        })?;
        self.notify();
        Ok(())
    }

    /// The relay answered `422` to a commit: it does not hold the item this device thinks it posted.
    /// The same item (same id, nothing new) is queued and sent again, and the commit is made once more.
    fn repost_and_commit(&self, offer: &[u8; 16], peer: &[u8; 16], item_id: &str) -> Result<()> {
        self.requeue_item(item_id)?;
        match self.dispatch(item_id)? {
            DispatchOutcome::Sent => {}
            _ => {
                return Err(CoreError::Network {
                    reason: "the item is queued again: the next sync sends it".into(),
                })
            }
        }
        match self.authed(|| self.transport.contact_commit(&format_uuid(offer), item_id)) {
            Ok(()) => self.finish_accepted(offer, peer),
            // Still refused: the item stays, queued or posted, and the next read looks again.
            Err(RelayError::Api(p)) if p.status == 422 => Err(CoreError::Relay {
                status: p.status,
                code: p.code,
            }),
            Err(e) => self.commit_refused(offer, peer, e),
        }
    }

    /// Queues an item this device holds again (same id, same files), to be sent again.
    fn requeue_item(&self, item_id: &str) -> Result<()> {
        let a = self.active()?;
        let row = self
            .store
            .read(|db| db.item(item_id))?
            .ok_or_else(|| CoreError::input("no such item"))?;
        let sealed = row
            .sealed
            .as_ref()
            .ok_or_else(|| CoreError::input("this item cannot be read"))?;
        let item = a.lsk.open_item(sealed, item_id)?;
        let files = self.store.read(|db| db.files(item_id))?;
        let mut uploads = Vec::with_capacity(item.attachments.len());
        for (idx, att) in item.attachments.iter().enumerate() {
            let path = files
                .iter()
                .find(|f| usize::try_from(f.idx).ok() == Some(idx))
                .and_then(|f| f.path.clone())
                .ok_or_else(|| CoreError::input("a file of this item is not available"))?;
            uploads.push(BlobUpload {
                blob_id: att.blob_id.clone(),
                size: att.blob_len(),
                path,
            });
        }
        self.store_queued_item(
            &item,
            &uploads,
            self.limits().max_envelope_bytes,
            self.clock.now_ms(),
            0,
        )
    }

    /// The item exists and the relay agrees (or has nothing more to say): the request is accepted, in
    /// one transaction with its ledger entry and the record of the person's other devices.
    fn finish_accepted(&self, offer: &[u8; 16], peer: &[u8; 16]) -> Result<()> {
        let now = self.clock.now_ms();
        self.with_crypto(|c, db, a| {
            match db.contact_request(offer)? {
                Some(r) if !r.state.is_terminal() => {
                    db.answer_contact_request(
                        offer,
                        RequestAnswer::Accepted,
                        u64::try_from(now).unwrap_or(0),
                    )?;
                    publish_outcome(c, db, a, peer, offer, OutcomeKind::Accepted, now)?;
                }
                // Answered meanwhile (the contact was removed, another device's outcome arrived):
                // that answer stands.
                _ => {}
            }
            Ok(())
        })?;
        self.notify();
        Ok(())
    }

    // -----------------------------------------------------------------------------------------
    // Refusing
    // -----------------------------------------------------------------------------------------

    /// Refuses a request: the relay is told (the sender reads "not accepted"), the request is closed,
    /// its envelope and names are dropped, and the refusal is in the ledger and published for the
    /// person's other devices. Nothing is ever refused or accepted by itself.
    ///
    /// A request whose item is already posted is not refused: the item is the person's copy, so the
    /// call commits it (the request is accepted) rather than delete what was sent.
    ///
    /// Errors: `offer_not_found`, `offer_expired`, `offer_closed`, `offer_claimed` (another device
    /// is accepting it), and the network's own failure (the request stays as it was).
    pub fn refuse_offer(&self, offer_id: &str) -> Result<()> {
        self.require_contacts()?;
        let id = parse_uuid(offer_id, "offer id")?;
        let Some(_guard) = self.take_incoming(&id) else {
            return Err(contact(ContactError::OfferClaimed));
        };
        let req = self.open_request(&id)?;
        // An item the relay already has is the person's copy: "refuse" then commits it (accepted), it
        // never deletes what was posted.
        if let Some(item) = &req.item_id {
            let posted = self
                .store
                .read(|db| db.item(item))?
                .is_some_and(|r| r.send_status == Some(SendStatus::Sent));
            if posted {
                return self.settle_posted(&id, &req.peer_space, item, false);
            }
        }
        let offer_s = format_uuid(&id);
        match self.authed(|| self.transport.contact_refuse(&offer_s)) {
            Ok(()) => {}
            // Gone at the relay: the person's answer stands.
            Err(e) if e.is_not_accepted() => {}
            Err(e) => {
                return Err(match e.contact_failure() {
                    Some(ContactFailure::OfferClaimed) => {
                        self.mark_elsewhere(&id);
                        contact(ContactError::OfferClaimed)
                    }
                    Some(ContactFailure::OfferClosed) => self.close_ended(&id, None),
                    _ => e.into(),
                })
            }
        }
        // A claim of this device with staged files: dropped with the answer.
        if let Some(item) = &req.item_id {
            self.drop_import(item);
        }
        let now = self.clock.now_ms();
        self.with_crypto(|c, db, a| {
            db.answer_contact_request(
                &id,
                RequestAnswer::Refused,
                u64::try_from(now).unwrap_or(0),
            )?;
            db.set_contact_request_item(&id, None)?;
            publish_outcome(c, db, a, &req.peer_space, &id, OutcomeKind::Refused, now)
        })?;
        self.notify();
        Ok(())
    }

    // -----------------------------------------------------------------------------------------
    // What an import leaves on disk
    // -----------------------------------------------------------------------------------------

    /// Removes the staged files of an import (`files/{item}_{i}.enc`) **unless the item exists**:
    /// then they are its files.
    fn drop_staged_files(&self, item_id: &str) {
        if self
            .store
            .read(|db| db.item_exists(item_id))
            .unwrap_or(true)
        {
            return;
        }
        for idx in 0..MAX_OFFER_FILES {
            let rel = encrypted_file_name(item_id, u32::try_from(idx).unwrap_or(0));
            let _ = std::fs::remove_file(self.store.file_path(&rel));
        }
    }

    /// Drops what an import made and never posted: the queued item (its operation, rows and files)
    /// and any staged file. An item the relay has is never touched.
    fn drop_import(&self, item_id: &str) {
        if let Ok(Some(row)) = self.store.read(|db| db.item(item_id)) {
            if row.send_status != Some(SendStatus::Sent)
                && !matches!(self.cancel_if_queued(item_id), Ok(true))
            {
                let _ = self.delete_local(item_id);
            }
        }
        self.drop_staged_files(item_id);
    }

    // -----------------------------------------------------------------------------------------
    // Recovery
    // -----------------------------------------------------------------------------------------

    /// The requests that carry the id of an item: waiting or claimed (a try that was cut), answered
    /// otherwise (an answer that came while a try ran), or accepted (the item may be gone since).
    fn unfinished_imports(&self) -> Result<Vec<ContactRequestRow>> {
        self.store.read(|db| db.contact_requests_for_recovery())
    }

    /// At start, without the relay: the staged files of an import whose item never existed are
    /// dropped (and an answered request forgets its item id). The request itself is left as it is: the
    /// next read of the inbox gives the claim back at the relay and returns it to `pending`
    /// ([`recover_incoming`](Self::recover_incoming)), or commits an item the outbox has sent.
    pub(crate) fn recover_incoming_local(&self) -> Result<()> {
        for req in self.unfinished_imports()? {
            let Some(_guard) = self.take_incoming(&req.offer_id) else {
                continue;
            };
            let exists = match &req.item_id {
                Some(i) => self.store.read(|db| db.item_exists(i))?,
                None => false,
            };
            if exists {
                continue;
            }
            if let Some(item) = &req.item_id {
                self.drop_staged_files(item);
            }
            if req.state.is_terminal() {
                let _ = self
                    .store
                    .tx(|db| db.set_contact_request_item(&req.offer_id, None).map(|_| ()));
            }
        }
        Ok(())
    }

    /// Finishes or gives back what a crash, or an answer that was lost, cut (see the module
    /// documentation). Run at the start of every read of the inbox. A failure of one request does not
    /// stop the others; the first is returned.
    pub(super) fn recover_incoming(&self) -> Result<()> {
        let mut first = None;
        for req in self.unfinished_imports()? {
            let Some(_guard) = self.take_incoming(&req.offer_id) else {
                continue;
            };
            if let Err(e) = self.recover_one(&req) {
                first.get_or_insert(e);
            }
        }
        first.map_or(Ok(()), Err)
    }

    fn recover_one(&self, req: &ContactRequestRow) -> Result<()> {
        let Some(item_id) = req.item_id.as_deref() else {
            self.forget_import(req, true);
            return Ok(());
        };
        if req.state == RequestState::Accepted {
            if !self.store.read(|db| db.item_exists(item_id))? {
                self.forget_import(req, true);
            }
            return Ok(());
        }
        let Some(row) = self.store.read(|db| db.item(item_id))? else {
            self.forget_import(req, true);
            return Ok(());
        };
        if req.state.is_terminal() {
            // Answered otherwise while a try ran: what it made is dropped, an item the relay has stays
            // as an ordinary item the request no longer owns.
            if row.send_status == Some(SendStatus::Sent) {
                let _ = self
                    .store
                    .tx(|db| db.set_contact_request_item(&req.offer_id, None).map(|_| ()));
            } else {
                self.forget_import(req, false);
            }
            return Ok(());
        }
        match row.send_status {
            Some(SendStatus::Sent) => {}
            // Queued: the outbox sends it (it has its own back-off); one more try now. A relay that
            // cannot be reached is not a reason to give the item up: it is looked at again at the
            // next read.
            Some(SendStatus::Queued) => match self.dispatch(item_id)? {
                DispatchOutcome::Sent => {}
                DispatchOutcome::RetryLater => return Ok(()),
                _ => {
                    self.forget_import(req, true);
                    return Ok(());
                }
            },
            // Failed, or expired before it could be sent: given up.
            _ => {
                self.forget_import(req, true);
                return Ok(());
            }
        }
        self.settle_posted(&req.offer_id, &req.peer_space, item_id, false)
    }

    /// Gives an import back: the item it made (never posted) and its staged files are dropped, the
    /// claim is released (at the relay too when `relay`), and a waiting request is `pending` again
    /// with no item id.
    fn forget_import(&self, req: &ContactRequestRow, relay: bool) {
        if let Some(item) = &req.item_id {
            self.drop_import(item);
        }
        if relay && req.state == RequestState::Claimed {
            let _ = self.authed(|| self.transport.contact_release(&format_uuid(&req.offer_id)));
        }
        let _ = self.store.tx(|db| {
            if let Some(row) = db.contact_request(&req.offer_id)? {
                if row.state == RequestState::Claimed {
                    db.release_contact_request(&req.offer_id)?;
                }
            }
            db.set_contact_request_item(&req.offer_id, None).map(|_| ())
        });
        self.notify();
    }
}
