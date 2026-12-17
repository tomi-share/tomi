//! Receiving offers from a contact: reading the inbox and the requests it becomes
//! (`spec/contacts-v1.md` §6.7, §7.1 to §7.3; `spec/api-v1.md` §4.15.4).
//!
//! | what | entry point |
//! |------|-------------|
//! | read the inbox, open what arrived, close what ended | [`Engine::sync_inbox`] (also at the end of every [`Engine::sync`], and on an `inbox` doorbell) |
//! | the requests, with their names opened on demand | [`Engine::list_requests`], [`Engine::request`] |
//! | answer one | [`Engine::accept_offer`], [`Engine::refuse_offer`] (`accept`) |
//!
//! ## What reading the inbox does
//!
//! For every offer the relay lists for this device the envelope is read (at most 16 KiB; a bigger
//! one is refused) and, once it opened, **the blob of its message alone** (§6.6, at most 1 MiB
//! padded, which the relay serves to the recipient's devices before any claim). No file is fetched:
//! the relay serves those only to a device that holds the claim, and this module never claims. A
//! message blob that does not authenticate or does not read is `offer_malformed` (not attributed:
//! the relay could have changed it); one that cannot be fetched now leaves the offer for the next
//! read. The envelope is opened by [`open_offer_listed`]
//! in the order of §6.7, with the link of the sender the relay names and that link's **accepted**
//! device set (the sender's other devices, a new one included, are warnings, not refusals). If the
//! signing device is not in that set the contact's set is fetched **once** (per contact and per read)
//! and the offer is opened again. What comes out is
//!
//! * a **request** (`pending`): the sender, the message, the sanitised names, the sizes, the count,
//!   the total and the suggested keep time. All of it is stored **sealed** under the local key;
//!   the envelope (ciphertext sealed to this device) is kept to open again at acceptance. Nothing is
//!   written in the clear that a person would call content;
//! * an offer this device **refused locally** (`rejected`), kept listed with a stable reason, never
//!   imported. Two kinds, which are not the same thing:
//!   * a refusal returned **before the signature verified** (`offer_malformed`,
//!     `offer_not_for_link`, `offer_decryption_failed`, **`offer_secret_refused`**,
//!     `offer_blob_mismatch`, `offer_stale`, `offer_sender_unknown`, `offer_signature_invalid`...) can
//!     be produced by the relay, or by anybody able to deposit, without the contact having sent
//!     anything. It is **not attributed to the contact** ([`RequestView::contact`] is `None`: "from the
//!     relay or an unknown sender"), is **never written to the ledger** and is never published as an
//!     `OfferOutcome`. A sender device that is not known yet and an offer format this build does not
//!     know are judged again at the next read;
//!   * a refusal **after** the signature verified (the offer exceeds the limits of this person's relay):
//!     attributed, in the ledger and published as an `OfferOutcome` (`rejected`).
//!
//!   The relay is told (`refuse`) of what is refused for good, so that the sender reads "not accepted"
//!   and the budget is freed; a request is never accepted by itself.
//! * nothing at all, for an offer whose id the ledger holds (**`offer_replayed`**: a relay that
//!   shows again an answered offer, or one that another device of the person answered), for a
//!   contact that is removed, blocked, suspended or whose devices are not known yet. A removed or
//!   blocked contact never shows up as the sender of a request.
//!
//! The offers this device holds as requests are then compared with the relay's list: one another
//! device of the person is accepting is marked "handled elsewhere", one the relay closed (accepted or
//! refused on another device, withdrawn, expired) is closed here with the ledger entry of that outcome.
//!
//! ## Locks
//!
//! None is held across a relay call. One reader at a time (`Engine::inbox_running`); the work on a
//! single offer is exclusive through `Engine::incoming_running`, which this module only reads.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::Ordering;

use zeroize::Zeroizing;

use crate::contacts::{
    decode_message, encode_message, is_executable_name, item_overhead_max, open_offer_listed,
    ContactError, Ledger, LinkState, LinkTrust, OfferLink, OfferMessage, OfferPreview, OpenedOffer,
    OutcomeKind, VerificationLevel, OFFER_ENVELOPE_MAX, OFFER_TTL_SECS,
};
use crate::crypto::{format_uuid, parse_uuid};
use crate::error::{CoreError, Result};
use crate::format::{CHUNK_CIPHERTEXT_SIZE, MAX_PAYLOAD_LEN};
use crate::runtime::contact_transport::{ClosedOutcome, ContactInbox, InboxOffer, InboxOfferState};
use crate::runtime::diagnostics::Domain;
use crate::runtime::engine::{lock, Active, Engine};
use crate::runtime::store::{
    ContactLinkRow, ContactRequestRow, NewContactRequest, RequestAnswer, RequestState,
    UnattributedRefusal, CLAIMED_ELSEWHERE,
};

use super::accept::{publish_outcome, relay_reason};
use super::offers::check_limits;
use super::{peer_bytes, peer_string};

/// Whether the item that accepting this offer makes can hold its message: the message as an item
/// writes it plus the most the recipient adds (ids, provenance, one entry per file), under 1 MiB like
/// any item (`contacts-v1.md` §6.6). A sender that follows the spec never fails it; one that does not
/// is refused here, before a byte of its files is downloaded, not at acceptance.
fn fits_an_item(message: &OfferMessage, files: &[crate::contacts::ManifestFile]) -> bool {
    if message.is_empty() {
        return true;
    }
    let names: Vec<String> = files.iter().map(|f| f.name.clone()).collect();
    encode_message(message)
        .and_then(|padded| Ok(crate::envelope::unpad_payload(&padded)?.len()))
        .is_ok_and(|len| len + item_overhead_max(&names) < MAX_PAYLOAD_LEN)
}

/// What one read of the inbox did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InboxReport {
    /// Offers that became requests waiting for the user.
    pub new_requests: u32,
    /// Offers kept as refused locally (with or without the signature having verified).
    pub rejected: u32,
    /// Offers the ledger already holds (`offer_replayed`): nothing was created for them.
    pub replayed: u32,
    /// Requests closed because the relay says the offer ended.
    pub closed: u32,
    /// The relay could not be reached: nothing changed.
    pub offline: bool,
    /// Steps that failed after the list was read (an offer that could not be stored, a recovery that
    /// could not reach the relay): the first one is in the diagnostic, the next read tries again.
    pub failed: u32,
}

/// Where a request stands, for the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestStatus {
    /// Waiting for the user.
    Pending,
    /// The user accepted it and this device is importing the files (it holds the claim).
    Accepting,
    /// Accepted: the files are an ordinary item ([`RequestView::item_id`]).
    Accepted,
    /// Refused by the user.
    Refused,
    /// Refused by this device without asking ([`RequestView::reason`] says why).
    Rejected,
    /// The offer reached its 7 days, or the relay dropped it, before it was answered.
    Expired,
}

/// The contact an attributed request comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestContact {
    pub peer_space_id: String,
    /// What this person calls the contact, **now**.
    pub petname: String,
    /// How the link was verified last.
    pub level: Option<VerificationLevel>,
    /// The offer was signed by a device of the contact that nobody confirmed yet ("from a new
    /// device of ..."): a warning that cannot be skipped (`contacts-v1.md` §3.4).
    pub from_new_device: bool,
}

/// What the user is shown before consenting: sanitised names, sizes, count, total, the suggested
/// keep time (`contacts-v1.md` §7.1). Opened from the sealed copy on demand; `Debug` never prints
/// a name.
#[derive(Clone, PartialEq, Eq)]
pub struct RequestPreview {
    /// A hidden offer (`contacts-v1.md` §7.6): `message`, `names` and `sizes` are **empty**; only
    /// `count`, `total_bytes`, `keep_secs` and `has_executable` say something.
    pub hidden: bool,
    /// One of the files is a program by its name ([`is_executable_name`]).
    pub has_executable: bool,
    /// The sanitised title, text and link (`contacts-v1.md` §7.1). The text is shown as text,
    /// never rendered from HTML.
    pub message: OfferMessage,
    pub names: Vec<String>,
    pub sizes: Vec<u64>,
    pub count: usize,
    pub total_bytes: u64,
    /// The sender's **suggestion**; applied only if the user accepts with `keep`.
    pub keep_secs: Option<u64>,
}

impl std::fmt::Debug for RequestPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RequestPreview")
            .field("hidden", &self.hidden)
            .field("count", &self.count)
            .field("total_bytes", &self.total_bytes)
            .finish_non_exhaustive()
    }
}

impl From<OfferPreview> for RequestPreview {
    fn from(p: OfferPreview) -> Self {
        let has_executable = p.names.iter().any(|n| is_executable_name(n));
        // Nothing of a hidden offer reaches a screen before it is accepted: it stops here.
        if p.hidden {
            return Self {
                hidden: true,
                has_executable,
                message: OfferMessage::default(),
                names: Vec::new(),
                sizes: Vec::new(),
                count: p.count,
                total_bytes: p.total_bytes,
                keep_secs: p.keep_secs,
            };
        }
        Self {
            hidden: false,
            has_executable,
            message: p.message,
            names: p.names,
            sizes: p.sizes,
            count: p.count,
            total_bytes: p.total_bytes,
            keep_secs: p.keep_secs,
        }
    }
}

/// A received offer, for a list or a sheet.
#[derive(Clone, PartialEq, Eq)]
pub struct RequestView {
    pub offer_id: String,
    /// The contact it comes from; `None` when the refusal was returned before the signature
    /// verified: it is shown as coming from the relay or from an unknown sender.
    pub contact: Option<RequestContact>,
    pub status: RequestStatus,
    /// When this device read it.
    pub received_at_ms: u64,
    /// When the relay drops the offer (7 days after the deposit).
    pub expires_at_ms: u64,
    /// Another device of the person is accepting it.
    pub handled_elsewhere: bool,
    /// A stable code: why this device refused it without asking, or how the relay closed it.
    pub reason: Option<String>,
    /// The item the files became, once accepted (and, while accepting, the one being made).
    pub item_id: Option<String>,
    /// The sealed names, sizes and count, opened now: present while the request is open.
    pub preview: Option<RequestPreview>,
}

// Names are content (golden rule 3): never in a log.
impl std::fmt::Debug for RequestView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RequestView")
            .field("offer_id", &self.offer_id)
            .field("status", &self.status)
            .field("attributed", &self.contact.is_some())
            .field("handled_elsewhere", &self.handled_elsewhere)
            .field("reason", &self.reason)
            .finish_non_exhaustive()
    }
}

/// A refusal that depends on **this device** (its clock, its keys, its build, what it knows of the
/// sender): another device of the person may judge the same offer otherwise, so the relay is **not**
/// told, and a later read judges it again (the clock may be set right, the device set may have caught
/// up, an update may know the format): its row is replaced.
fn is_retryable(reason: Option<&str>) -> bool {
    matches!(
        reason,
        Some(
            "offer_not_for_me"
                | "offer_decryption_failed"
                | "offer_stale"
                | "offer_sender_unknown"
                | "offer_unsupported"
        )
    )
}

/// When a request lapses: what the relay says, but never later than the signed time of the sender plus
/// the lifetime of an offer and the margin of §6.1 (a relay cannot keep a request alive for ever),
/// and that time itself when the relay says nothing usable.
fn bounded_expiry(relay_ms: i64, signed_created_ms: u64) -> u64 {
    let lifetime = OFFER_TTL_SECS.saturating_mul(1000);
    let latest = signed_created_ms.saturating_add(lifetime + 86_400_000);
    match u64::try_from(relay_ms) {
        Ok(r) if r > 0 => r.min(latest),
        _ => signed_created_ms.saturating_add(lifetime),
    }
}

/// Clears `Engine::inbox_running` when a read ends, whatever way.
struct Reading<'a>(&'a Engine);

impl Drop for Reading<'_> {
    fn drop(&mut self) {
        self.0.inbox_running.store(false, Ordering::SeqCst);
    }
}

impl Engine {
    /// Reads the inbox of this device and applies it (see the module documentation): new requests,
    /// refusals, the offers the relay closed, then an acceptance a crash cut. **No blob is fetched.**
    ///
    /// A relay that cannot be reached is not an error (`InboxReport::offline`: nothing changed, the
    /// next read tries again). `contacts_unavailable` on a relay without the feature. One reader at
    /// a time: a second call while one runs returns an empty report.
    pub fn sync_inbox(&self) -> Result<InboxReport> {
        let a = self.require_contacts_local()?;
        let mut report = InboxReport::default();
        if self.blocked().is_some() {
            return Ok(report);
        }
        if self.inbox_running.swap(true, Ordering::SeqCst) {
            return Ok(report);
        }
        let _reading = Reading(self);
        // What was acceptance in flight when the process stopped, first (finished or given back).
        let recovery = self.recover_incoming();
        // Before the read, so that a doorbell that arrives meanwhile sets it again.
        self.clear_inbox_may_have_changed();
        let inbox = match self.authed(|| self.transport.contact_inbox()) {
            Ok(i) => i,
            Err(e) if e.is_offline() => {
                self.mark_inbox_stale();
                report.offline = true;
                return Ok(report);
            }
            Err(e) if e.is_not_accepted() => return Ok(report),
            Err(e) => {
                self.mark_inbox_stale();
                return Err(e.into());
            }
        };
        let now = self.clock.now_ms();
        // The read itself worked: what failed on the way is counted and left in the diagnostic, so that
        // one offer or one recovery that cannot be done now never hides what was learnt.
        let mut failures: Vec<CoreError> = recovery.err().into_iter().collect();
        if let Err(e) = self.reconcile_requests(&inbox, now, &mut report) {
            failures.push(e);
        }
        let mut refreshed = BTreeSet::new();
        for offer in &inbox.offers {
            if let Err(e) = self.receive_offer(&a, offer, now, &mut refreshed, &mut report) {
                failures.push(e);
            }
        }
        report.failed = u32::try_from(failures.len()).unwrap_or(u32::MAX);
        if let Some(first) = failures.first() {
            self.mark_inbox_stale();
            self.note(Domain::Contacts, first.code());
            let _ = self
                .store
                .tx(|db| self.diag(db, "inbox_step_failed", first.code()));
        }
        if report.new_requests + report.rejected + report.closed > 0 {
            self.notify();
        }
        Ok(report)
    }

    /// [`sync_inbox`](Self::sync_inbox) as a sync runs it: only when the relay offers contacts,
    /// nothing can fail the caller. Returns the number of new requests.
    pub(crate) fn receive_offers_if_due(&self) -> u32 {
        if !self.contacts_available() || self.blocked().is_some() || !self.is_provisioned() {
            return 0;
        }
        self.sync_inbox().map_or(0, |r| r.new_requests)
    }

    /// Whether a thread works on this offer right now (accepting, refusing, recovering).
    pub(super) fn incoming_busy(&self, offer: &[u8; 16]) -> bool {
        lock(&self.incoming_running).is_ok_and(|s| s.contains(offer))
    }

    // -----------------------------------------------------------------------------------------
    // One offer of the listing
    // -----------------------------------------------------------------------------------------

    pub(super) fn receive_offer(
        &self,
        a: &Active,
        offer: &InboxOffer,
        now: i64,
        refreshed: &mut BTreeSet<[u8; 16]>,
        report: &mut InboxReport,
    ) -> Result<()> {
        let (Ok(offer_id), Ok(peer)) = (
            parse_uuid(&offer.offer_id, "offer id"),
            peer_bytes(&offer.sender_space_id),
        ) else {
            // A row of a relay that does not speak the API: nobody to attribute or refuse it to.
            return Ok(());
        };
        let known = self.store.read(|db| db.contact_request(&offer_id))?;
        let mut retry = false;
        if let Some(req) = &known {
            match req.state {
                // Waiting here: the only thing the listing may change is who holds it.
                RequestState::Pending | RequestState::Claimed => return Ok(()),
                RequestState::RejectedLocal
                    if !req.attributed && is_retryable(req.reason.as_deref()) =>
                {
                    retry = true;
                }
                _ => return Ok(()),
            }
        }

        // The link the relay says this comes from. A removed, blocked, suspended or unverified
        // contact is not a sender of requests: the offer is left where it is.
        let Some((link, set)) = self.store.read(|db| {
            let Some(link) = db.contact_link(&a.lsk, &peer)? else {
                return Ok(None);
            };
            if link.status != LinkState::Active
                || link.blocked
                || db.contact_anchor_blocked(&link.peer_anchor)?
            {
                return Ok(None);
            }
            Ok(match db.link_trust(&peer)? {
                Some(LinkTrust::Active(set)) => Some((link, set)),
                _ => None,
            })
        })?
        else {
            return Ok(());
        };

        let created = u64::try_from(offer.created_at_ms).unwrap_or(0);
        let expires = bounded_expiry(offer.expires_at_ms, created);
        let refuse = |this: &Self, e: ContactError, report: &mut InboxReport| {
            this.keep_unattributed(
                offer,
                &offer_id,
                &peer,
                (created, expires),
                e,
                retry,
                report,
            )
        };

        // The envelope is the only thing that was fetched, and it is capped.
        if offer.envelope.is_empty()
            || offer.envelope.len() > OFFER_ENVELOPE_MAX
            || offer.envelope_size > OFFER_ENVELOPE_MAX as u64
        {
            return refuse(self, ContactError::OfferMalformed, report);
        }
        let mut blobs = Vec::with_capacity(offer.blobs.len());
        for b in &offer.blobs {
            match parse_uuid(&b.blob_id, "blob id") {
                Ok(id) => blobs.push((id, b.size)),
                Err(_) => return refuse(self, ContactError::OfferBlobMismatch, report),
            }
        }

        let own_space = parse_uuid(&a.space_id, "space id")?;
        let ledger = Ledger::from_entries(self.store.read(|db| db.contact_ledger_entries(&peer))?);
        let now_u = u64::try_from(now).unwrap_or(0);
        let open = |set: &crate::contacts::AcceptedSet| {
            open_offer_listed(
                &offer.envelope,
                &blobs,
                &OfferLink::new(peer, own_space, link.peer_anchor, link.own_anchor, set),
                &a.keys,
                now_u,
                &ledger,
            )
        };
        let mut opened = open(&set);
        // The signing device is not in the accepted set: ask the relay for the contact's set once,
        // and judge again (`contacts-v1.md` §6.7 step 6).
        if matches!(
            &opened,
            Err(CoreError::Contact(ContactError::OfferSenderUnknown))
        ) && refreshed.insert(peer)
            && self.refresh_contact_devices(&peer_string(&peer)).is_ok()
        {
            if let Some(LinkTrust::Active(fresh)) = self.store.read(|db| db.link_trust(&peer))? {
                opened = open(&fresh);
            }
        }

        match opened {
            Ok(opened) => {
                // A network failure is returned as it is: the offer stays for the next read.
                let message = match self.read_offer_message(&offer.offer_id, &opened) {
                    Ok(m) => m,
                    Err(CoreError::Contact(e)) => return refuse(self, e, report),
                    Err(other) => return Err(other),
                };
                self.keep_request(offer, &opened, message, now_u, retry, report)
            }
            Err(CoreError::Contact(ContactError::OfferReplayed)) => {
                report.replayed += 1;
                // An answer of this person that the relay does not know: say it (not an acceptance:
                // the relay may be mid-way through one).
                let outcome = ledger.outcome_of(&offer_id, now_u);
                if offer.state == InboxOfferState::Pending && outcome == Some(OutcomeKind::Refused)
                {
                    let _ = self.authed(|| self.transport.contact_refuse(&offer.offer_id));
                }
                Ok(())
            }
            Err(CoreError::Contact(e)) => refuse(self, e, report),
            Err(other) => Err(other),
        }
    }

    /// The message of an offer (§6.6), read from its blob, which the relay serves to the recipient's
    /// devices before any claim: decrypted under the offer's key and chunk AAD, then read like the
    /// payload of an item. A blob that does not authenticate or does not read is `offer_malformed`;
    /// a failure to fetch it is returned as a network or relay error (never a contact error), so that
    /// the offer is read again later. An offer without a message has an empty one.
    pub(super) fn read_offer_message(
        &self,
        offer_s: &str,
        opened: &OpenedOffer,
    ) -> Result<OfferMessage> {
        let (Some(m), Some((blob_id, wire_size)), Some(dec)) = (
            opened.manifest.message.as_ref(),
            opened.message_blob(),
            opened.message_decryptor()?,
        ) else {
            return Ok(OfferMessage::default());
        };
        let malformed = |_| CoreError::Contact(ContactError::OfferMalformed);
        let blob_s = format_uuid(&blob_id);
        let part = self
            .limits()
            .max_upload_part_bytes
            .clamp(CHUNK_CIPHERTEXT_SIZE as u64, super::accept::PART_MAX);
        // At most 1 MiB (the manifest says so), allocated once so that no copy is left behind.
        let mut plain = Zeroizing::new(Vec::with_capacity(usize::try_from(m.size).unwrap_or(0)));
        let mut offset = 0u64;
        while offset < wire_size {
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
            let chunk = Zeroizing::new(dec.update(&data).map_err(malformed)?);
            plain.extend_from_slice(&chunk);
            offset += data.len() as u64;
        }
        dec.finalize().map_err(malformed)?;
        decode_message(&plain).map_err(malformed)
    }

    /// Keeps an offer refused before its signature verified (not attributed, not in the ledger),
    /// and tells the relay unless the refusal may not be final.
    #[allow(clippy::too_many_arguments)]
    fn keep_unattributed(
        &self,
        offer: &InboxOffer,
        offer_id: &[u8; 16],
        peer: &[u8; 16],
        (created, expires): (u64, u64),
        why: ContactError,
        replacing: bool,
        report: &mut InboxReport,
    ) -> Result<()> {
        let now = u64::try_from(self.clock.now_ms()).unwrap_or(0);
        let reason = why.code();
        // Judged again and refused for the same reason: nothing to write.
        if replacing
            && self
                .store
                .read(|db| db.contact_request(offer_id))?
                .is_some_and(|r| r.reason.as_deref() == Some(reason))
        {
            return Ok(());
        }
        let written = self.store.tx(|db| {
            if replacing {
                db.delete_unattributed_refusal(offer_id)?;
            }
            db.put_unattributed_refusal(&UnattributedRefusal {
                offer_id: *offer_id,
                peer_space: *peer,
                created_at_ms: created,
                received_at_ms: now,
                expires_at_ms: expires,
                reason,
            })
        })?;
        if written && !replacing {
            report.rejected += 1;
        }
        // What depends on this device (its clock, its keys, its build, the devices it knows of the sender) is
        // kept as it is on the relay: another device of the person may take the offer, and a later read
        // judges it again. What is the same on every device (a malformed or forged offer, one that says
        // `secret`) is refused for good, so that the sender reads "not accepted" and the budget is freed.
        if !is_retryable(Some(reason)) && offer.state == InboxOfferState::Pending {
            let _ = self.authed(|| self.transport.contact_refuse(&offer.offer_id));
        }
        Ok(())
    }

    /// Stores an offer that opened as a request, or, if it exceeds what this person's relay takes,
    /// as a refusal made after the signature verified (attributed: ledger and `OfferOutcome`).
    #[allow(clippy::too_many_arguments)]
    fn keep_request(
        &self,
        offer: &InboxOffer,
        opened: &OpenedOffer,
        message: OfferMessage,
        now: u64,
        replacing: bool,
        report: &mut InboxReport,
    ) -> Result<()> {
        let limits = self.limits();
        let sizes: Vec<u64> = opened.manifest.files.iter().map(|f| f.size).collect();
        let too_large = check_limits(
            &sizes,
            limits.max_blob_bytes,
            limits.max_item_blob_bytes,
            limits.max_blobs_per_item,
        )
        .is_err()
            || !fits_an_item(&message, &opened.manifest.files);
        let preview = opened.preview(message);
        let elsewhere = offer.state == InboxOfferState::Claimed && !offer.claimed_by_me;
        let expires = bounded_expiry(offer.expires_at_ms, opened.created_at_ms);
        let rejected = self.with_crypto(|c, db, a| {
            if replacing {
                db.delete_unattributed_refusal(&opened.offer_id)?;
            }
            let inserted = db.put_contact_request(
                &a.lsk,
                &NewContactRequest {
                    offer_id: opened.offer_id,
                    peer_space: opened.sender_space,
                    sender_device: opened.sender_device,
                    sender_confirmed: opened.sender_confirmed,
                    created_at_ms: opened.created_at_ms,
                    received_at_ms: now,
                    expires_at_ms: expires,
                    envelope: &offer.envelope,
                    preview: &preview,
                },
            )?;
            if !inserted {
                return Ok(None);
            }
            if too_large {
                let at = i64::try_from(now).unwrap_or(i64::MAX);
                db.answer_contact_request(&opened.offer_id, RequestAnswer::Rejected, now)?;
                db.set_contact_request_closing_reason(
                    &opened.offer_id,
                    ContactError::OfferTooLarge.code(),
                )?;
                publish_outcome(
                    c,
                    db,
                    a,
                    &opened.sender_space,
                    &opened.offer_id,
                    OutcomeKind::Rejected,
                    at,
                )?;
                return Ok(Some(true));
            }
            if elsewhere {
                db.set_contact_request_reason(&opened.offer_id, Some(CLAIMED_ELSEWHERE))?;
            }
            Ok(Some(false))
        })?;
        match rejected {
            Some(true) => {
                report.rejected += 1;
                if offer.state == InboxOfferState::Pending {
                    let _ = self.authed(|| self.transport.contact_refuse(&offer.offer_id));
                }
            }
            Some(false) => report.new_requests += 1,
            None => {}
        }
        Ok(())
    }

    // -----------------------------------------------------------------------------------------
    // Requests already held, against the relay's list
    // -----------------------------------------------------------------------------------------

    /// Marks the requests another device is accepting, and closes the ones the relay ended. A request
    /// this device is working on, or whose acceptance was cut by a crash (it has its item id), is
    /// left to the recovery (`recover_incoming`).
    fn reconcile_requests(
        &self,
        inbox: &ContactInbox,
        now: i64,
        report: &mut InboxReport,
    ) -> Result<()> {
        let listed: BTreeMap<String, &InboxOffer> = inbox
            .offers
            .iter()
            .map(|o| (o.offer_id.to_ascii_lowercase(), o))
            .collect();
        let closed: BTreeMap<String, ClosedOutcome> = inbox
            .closed
            .iter()
            .map(|c| (c.offer_id.to_ascii_lowercase(), c.outcome))
            .collect();
        let now_u = u64::try_from(now).unwrap_or(0);
        for req in self.store.read(|db| db.open_contact_requests())? {
            if req.state != RequestState::Pending
                || req.item_id.is_some()
                || self.incoming_busy(&req.offer_id)
            {
                continue;
            }
            let id = format_uuid(&req.offer_id);
            match listed.get(&id) {
                Some(o) => {
                    let elsewhere = o.state == InboxOfferState::Claimed && !o.claimed_by_me;
                    let marked = req.reason.as_deref() == Some(CLAIMED_ELSEWHERE);
                    if elsewhere != marked {
                        let reason = elsewhere.then_some(CLAIMED_ELSEWHERE);
                        self.store
                            .tx(|db| db.set_contact_request_reason(&req.offer_id, reason))?;
                        self.notify();
                    }
                }
                None => {
                    let Some(c) = closed.get(&id) else { continue };
                    // What the relay says is not what the person did: a word, no ledger entry. The
                    // `OfferOutcome` of the person's own devices sets accepted or refused.
                    let reason = relay_reason(Some(*c));
                    if self
                        .store
                        .tx(|db| db.close_contact_request_by_relay(&req.offer_id, reason, now_u))?
                    {
                        report.closed += 1;
                    }
                }
            }
        }
        Ok(())
    }

    // -----------------------------------------------------------------------------------------
    // Reading the requests
    // -----------------------------------------------------------------------------------------

    /// The requests this device holds, newest first: waiting, being accepted, answered (an answered
    /// one stays listed for 30 days, a refusal made without asking with its reason). The names of the
    /// files are opened from their sealed copy for this call only.
    pub fn list_requests(&self) -> Result<Vec<RequestView>> {
        let a = self.require_contacts_local()?;
        self.store.read(|db| {
            let mut rows = db.contact_requests(None)?;
            rows.reverse();
            let mut previews = db.open_contact_request_previews(&a.lsk)?;
            let mut links: HashMap<[u8; 16], Option<ContactLinkRow>> = HashMap::new();
            let mut trusts: HashMap<[u8; 16], Option<LinkTrust>> = HashMap::new();
            let mut out = Vec::with_capacity(rows.len());
            for row in rows {
                let open = matches!(row.state, RequestState::Pending | RequestState::Claimed);
                let contact = if row.attributed {
                    // Only open requests re-check the live trust store: answered requests keep
                    // their stored confirmation bit without deserialising/verifying `link_trust`.
                    let confirmed = if open {
                        let trust = match trusts.entry(row.peer_space) {
                            std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                            std::collections::hash_map::Entry::Vacant(e) => {
                                e.insert(db.link_trust(&row.peer_space)?)
                            }
                        };
                        match trust {
                            Some(LinkTrust::Active(set)) => set
                                .entry(&row.sender_device)
                                .map_or(row.sender_confirmed, |e| e.confirmed),
                            _ => row.sender_confirmed,
                        }
                    } else {
                        row.sender_confirmed
                    };
                    let link = match links.entry(row.peer_space) {
                        std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                        std::collections::hash_map::Entry::Vacant(e) => {
                            e.insert(db.contact_link(&a.lsk, &row.peer_space)?)
                        }
                    };
                    link.as_ref().map(|l| RequestContact {
                        peer_space_id: peer_string(&row.peer_space),
                        petname: l.petname.clone(),
                        level: l.level,
                        from_new_device: !confirmed,
                    })
                } else {
                    None
                };
                let preview = if open && row.has_preview {
                    previews.remove(&row.offer_id).map(RequestPreview::from)
                } else {
                    None
                };
                out.push(build_request_view(row, contact, preview));
            }
            Ok(out)
        })
    }

    /// Forgets an answered request (accepted, refused, refused locally, expired): only the row, never
    /// the ledger, so the offer stays `offer_replayed`. A request that waits or is being accepted is
    /// refused with `invalid_input`; an unknown one with `offer_not_found`.
    pub fn dismiss_request(&self, offer_id: &str) -> Result<()> {
        self.require_contacts_local()?;
        let id = parse_uuid(offer_id, "offer id")?;
        let row = self
            .store
            .read(|db| db.contact_request(&id))?
            .ok_or(CoreError::Contact(ContactError::OfferNotFound))?;
        if !row.state.is_terminal() {
            return Err(CoreError::input(
                "a request that is not answered cannot be dismissed",
            ));
        }
        self.store
            .tx(|db| db.delete_answered_contact_request(&id).map(|_| ()))?;
        self.notify();
        Ok(())
    }

    /// One request (`offer_not_found` if this device holds none by that id).
    pub fn request(&self, offer_id: &str) -> Result<RequestView> {
        let a = self.require_contacts_local()?;
        let id = parse_uuid(offer_id, "offer id")?;
        self.store.read(|db| {
            let row = db
                .contact_request(&id)?
                .ok_or(CoreError::Contact(ContactError::OfferNotFound))?;
            let open = matches!(row.state, RequestState::Pending | RequestState::Claimed);
            let contact = if row.attributed {
                let confirmed = if open {
                    match db.link_trust(&row.peer_space)? {
                        Some(LinkTrust::Active(set)) => set
                            .entry(&row.sender_device)
                            .map_or(row.sender_confirmed, |e| e.confirmed),
                        _ => row.sender_confirmed,
                    }
                } else {
                    row.sender_confirmed
                };
                db.contact_link(&a.lsk, &row.peer_space)?
                    .map(|l| RequestContact {
                        peer_space_id: peer_string(&row.peer_space),
                        petname: l.petname,
                        level: l.level,
                        from_new_device: !confirmed,
                    })
            } else {
                None
            };
            let preview = if row.has_preview && open {
                db.contact_request_preview(&a.lsk, &row.offer_id)?
                    .map(RequestPreview::from)
            } else {
                None
            };
            Ok(build_request_view(row, contact, preview))
        })
    }
}

fn build_request_view(
    row: ContactRequestRow,
    contact: Option<RequestContact>,
    preview: Option<RequestPreview>,
) -> RequestView {
    let pending = matches!(row.state, RequestState::Pending | RequestState::Claimed);
    let elsewhere =
        row.state == RequestState::Pending && row.reason.as_deref() == Some(CLAIMED_ELSEWHERE);
    RequestView {
        offer_id: format_uuid(&row.offer_id),
        contact,
        status: match row.state {
            RequestState::Pending => RequestStatus::Pending,
            RequestState::Claimed => RequestStatus::Accepting,
            RequestState::Accepted => RequestStatus::Accepted,
            RequestState::Refused => RequestStatus::Refused,
            RequestState::RejectedLocal => RequestStatus::Rejected,
            RequestState::Expired => RequestStatus::Expired,
        },
        received_at_ms: row.received_at_ms,
        expires_at_ms: row.expires_at_ms,
        handled_elsewhere: elsewhere,
        reason: row.reason.filter(|r| !(pending && r == CLAIMED_ELSEWHERE)),
        item_id: match row.state {
            RequestState::Claimed | RequestState::Accepted => row.item_id,
            _ => None,
        },
        preview,
    }
}

#[cfg(test)]
mod fit_tests {
    use super::fits_an_item;
    use crate::contacts::{OfferMessage, OfferText};

    #[test]
    fn a_message_fits_an_item_only_with_room_for_what_the_recipient_adds() {
        assert!(fits_an_item(&OfferMessage::default(), &[]));
        let small = OfferMessage {
            text: Some(OfferText::plain("a")),
            ..Default::default()
        };
        assert!(fits_an_item(&small, &[]));
        let big = OfferMessage {
            text: Some(OfferText::plain(
                "a".repeat(crate::format::MAX_PAYLOAD_LEN - 1_000),
            )),
            ..Default::default()
        };
        assert!(!fits_an_item(&big, &[]));
    }
}
