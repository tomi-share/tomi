//! What the window shows of the requests: the rules of the Requests screen, with no window in them. The
//! webview only draws what [`RequestsView`] says and sends the answers.
//!
//! This is the Windows copy of the Android `RequestLogic` and `RequestsViewModel`
//! (`apps/android/.../ui/contacts/`) and of the Apple `RequestLogic`, with the same rules and the same cases
//! in the tests. The recipient accepts or refuses EVERY transfer: there is no "accept all" and no
//! auto-accept. Before consent the card shows the message of the offer (its title, its link and its text: plain
//! or Markdown, never HTML) and the names, sizes and count of the files, all from the capped envelope; no file is
//! downloaded and nothing is decoded: no preview, no thumbnail. A request may be a message with no file. A
//! hidden one (`spec/contacts-v1.md` 7.6) only says so, with how many files and their total size: its title,
//! its text, its link and the names of its files are shown to nobody before consent.
//!
//! * newest first; the first pending request is expanded and the others collapsed; only an expanded card has
//!   its buttons;
//! * the warnings are on the card with the buttons and cannot be dismissed: a request that could not be
//!   attributed, a new device of the contact nobody confirmed, a program or a script among the files
//!   ([`crate::executable_names`]);
//! * "Keep them for N only" is unticked by default, shown only when the sender suggested a keep time, and
//!   handed to the core only when ticked AND suggested: a stale tick never becomes an expiry;
//! * accept is off while another device accepts, for a suspended contact and for a request nobody sent;
//! * block refuses the request first, so that the sender reads "not accepted" even if the block cannot
//!   reach the relay;
//! * what a failed call says is the recipient's point of view, unlike the sender's.
//!
//! The names (of a contact, of a file) are content: nothing here logs one, and the `Debug` of every view that
//! holds one is redacted.

use std::collections::HashSet;

use serde::Serialize;

use crate::contacts::{
    Contact, ContactFailure, ContactLinkState, ContactRequest, ContactsCore, OfferMessage,
    RequestStatus, VerificationLevel,
};
use crate::error::AppError;
use crate::executable_names;

/// The limits the footer states: what the relay keeps for one contact, and how long an unanswered offer lives
/// (`spec/contacts-v1.md` 6.1).
pub const MAX_PENDING_PER_CONTACT: u32 = 5;
pub const OFFER_LIFETIME_DAYS: u32 = 7;

/// What a request must tell the person before they can consent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RequestWarning {
    /// The core could not attribute the request to a contact (it was judged before its signature verified).
    UnknownSender,
    /// At least one file is a program or a script.
    Executable,
}

/// How an answered request reads in the "Answered" section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AnsweredLine {
    Accepted,
    Refused,
    Expired,
    /// Refused by this device without asking, for a reason that could not be verified: one line for all of
    /// them, the reason is not shown.
    RejectedUnverified,
}

// ---------------------------------------------------------------- the rules

/// Newest first, whatever order the core gave (a request that came later sorts first; equal times keep the
/// core's order).
pub fn newest_first(requests: &[ContactRequest]) -> Vec<&ContactRequest> {
    let mut all: Vec<&ContactRequest> = requests.iter().collect();
    all.sort_by_key(|r| std::cmp::Reverse(r.received_at));
    all
}

/// A request that still waits for an answer, or whose files this device is importing.
pub fn is_open(r: &ContactRequest) -> bool {
    matches!(r.status, RequestStatus::Pending | RequestStatus::Accepting)
}

/// The open requests, newest first.
pub fn open(requests: &[ContactRequest]) -> Vec<&ContactRequest> {
    newest_first(requests)
        .into_iter()
        .filter(|r| is_open(r))
        .collect()
}

/// The answered ones (accepted, refused, refused without asking, expired), newest first.
pub fn answered(requests: &[ContactRequest]) -> Vec<&ContactRequest> {
    newest_first(requests)
        .into_iter()
        .filter(|r| !is_open(r))
        .collect()
}

/// What the counters (the title, the contacts row, the banner of the feed, the notification, the popover)
/// count: requests that wait for an answer.
pub fn pending_count(requests: &[ContactRequest]) -> usize {
    requests
        .iter()
        .filter(|r| r.status == RequestStatus::Pending)
        .count()
}

/// The card that is expanded: the one the person opened if it is still open, else the first pending request
/// (the newest), else the first open one. The others are collapsed.
pub fn expanded_id<'a>(open: &[&'a ContactRequest], chosen: Option<&str>) -> Option<&'a str> {
    open.iter()
        .find(|r| Some(r.offer_id.as_str()) == chosen)
        .or_else(|| open.iter().find(|r| r.status == RequestStatus::Pending))
        .or_else(|| open.first())
        .map(|r| r.offer_id.as_str())
}

/// The warnings of `r`, in the order they are shown. Computed from what the core says, never from what the
/// person did.
pub fn warnings(r: &ContactRequest) -> Vec<RequestWarning> {
    let mut out = Vec::new();
    if r.from.is_none() {
        out.push(RequestWarning::UnknownSender);
    }
    if r.preview.as_ref().is_some_and(|p| {
        // The core says it for a hidden request, whose names are not here.
        p.has_executable
            || p.files
                .iter()
                .any(|f| executable_names::is_executable(&f.name))
    }) {
        out.push(RequestWarning::Executable);
    }
    out
}

/// Whether the accepted copies get the sender's suggested keep time. Only when the person ticked the box AND
/// the sender suggested one: the box is not shown otherwise, and a stale tick must never turn into an expiry.
/// The default is no expiry.
pub fn keep_applies(r: &ContactRequest, ticked: bool) -> bool {
    ticked
        && r.preview
            .as_ref()
            .is_some_and(|p| p.keep_suggestion_secs.is_some())
}

/// Accept is off while this device is importing (status `Accepting`) or a call of the screen is running, while
/// another device of the person is accepting it, while the link with the contact is suspended (nothing is
/// accepted from a suspended contact), and for a request that could not be attributed to a contact
/// (`spec/contacts-v1.md` 7.3: nothing unattributed is imported: a safety net, the core refuses such a request
/// already).
pub fn can_accept(r: &ContactRequest, contact_suspended: bool, working: bool) -> bool {
    r.status == RequestStatus::Pending
        && r.from.is_some()
        && !r.handled_elsewhere
        && !contact_suspended
        && !working
}

/// Refuse stays possible while another device is accepting; it is not once this device holds the claim, or
/// while a call runs.
pub fn can_refuse(r: &ContactRequest, working: bool) -> bool {
    r.status == RequestStatus::Pending && !working
}

/// Block needs a contact: a request that could not be attributed has none to block.
pub fn can_block(r: &ContactRequest, working: bool) -> bool {
    can_refuse(r, working) && r.from.is_some()
}

/// The line of an answered request. A request this device refused without asking has several stable reasons,
/// all of which read "could not be verified" (the sender, the relay or this device's clock may be at fault:
/// nothing to act on). A local refusal with no reason is what a removed or blocked contact leaves behind: it
/// reads as a refusal.
pub fn answered_line(r: &ContactRequest) -> AnsweredLine {
    match r.status {
        RequestStatus::Accepted => AnsweredLine::Accepted,
        RequestStatus::Refused => AnsweredLine::Refused,
        RequestStatus::Expired => AnsweredLine::Expired,
        RequestStatus::Rejected => match r.reason.as_deref() {
            None => AnsweredLine::Refused,
            Some(_) => AnsweredLine::RejectedUnverified,
        },
        // Not an answer: an open request is never listed as answered. A harmless reading if it ever is.
        RequestStatus::Pending | RequestStatus::Accepting => AnsweredLine::Refused,
    }
}

/// The failure a click that cannot go through is refused with, before anything is sent: `None` when it can.
/// The recipient's point of view, in the order of the screen's rules.
pub fn accept_refusal(r: &ContactRequest, contact_suspended: bool) -> Option<ContactFailure> {
    if r.from.is_none() {
        Some(ContactFailure::Unexpected)
    } else if r.handled_elsewhere {
        Some(ContactFailure::Claimed)
    } else if contact_suspended {
        Some(ContactFailure::Suspended)
    } else if r.status != RequestStatus::Pending {
        Some(ContactFailure::Closed)
    } else {
        None
    }
}

/// What the person is told when a call of the screen does not go through. It is the recipient's point of
/// view, unlike the sender's (`ContactFailure::app_code`): an offer that ended reads "already over", and a
/// request another device is accepting says so, instead of "can't be withdrawn". Nothing here names a
/// contact or a file.
pub fn failure_code(f: ContactFailure) -> &'static str {
    match f {
        ContactFailure::Claimed => "error.request_claimed",
        ContactFailure::OfferExpired
        | ContactFailure::Closed
        | ContactFailure::OfferNotFound
        | ContactFailure::NotAccepted => "error.contact_offer_over",
        other => other.app_code(),
    }
}

/// [`failure_code`] as the error of a command.
pub fn request_error(f: ContactFailure) -> AppError {
    AppError::with(failure_code(f), serde_json::json!({ "reason": f.code() }))
}

// ---------------------------------------------------------------- what the window draws

/// The contact a request comes from, as the card says it.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SenderView {
    /// What this person calls the contact, now.
    pub petname: String,
    pub initial: String,
    pub level: Option<VerificationLevel>,
}

impl std::fmt::Debug for SenderView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SenderView")
            .field("level", &self.level)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileView {
    pub name: String,
    pub size: u64,
    /// The name is a program or a script: marked.
    pub program: bool,
}

impl std::fmt::Debug for FileView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FileView(<redacted>)")
    }
}

/// One open request.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestCard {
    pub offer_id: String,
    /// `None`: it could not be attributed, shown as an unknown sender.
    pub sender: Option<SenderView>,
    /// Waiting for the person, or being imported by this device.
    pub accepting: bool,
    /// The title, the link and the text sent with it (Markdown rendered when `markdown`, else plain
    /// text). Empty for a request that carries files only.
    pub message: OfferMessage,
    /// None for a message alone, and for hidden content.
    pub files: Vec<FileView>,
    /// How many files there are, the names of hidden ones being unknown.
    pub file_count: u32,
    pub total_bytes: u64,
    /// Hidden content: the card says so and names nothing of it.
    pub hidden: bool,
    pub received_at: i64,
    pub expires_at: i64,
    /// The sender's suggestion to keep the files, in seconds: the box is only there when it is.
    pub keep_suggestion_secs: Option<u64>,
    pub handled_elsewhere: bool,
    pub warnings: Vec<RequestWarning>,
    /// The link with the sender is suspended: nothing is accepted from them.
    pub suspended: bool,
    /// Expanded: shows the files, the warnings and the buttons.
    pub expanded: bool,
    pub can_accept: bool,
    pub can_refuse: bool,
    pub can_block: bool,
}

impl std::fmt::Debug for RequestCard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RequestCard")
            .field("offer_id", &self.offer_id)
            .field("attributed", &self.sender.is_some())
            .field("warnings", &self.warnings)
            .finish_non_exhaustive()
    }
}

/// One answered request, with its "Clear".
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnsweredCard {
    pub offer_id: String,
    pub sender: Option<SenderView>,
    pub line: AnsweredLine,
    pub received_at: i64,
}

impl std::fmt::Debug for AnsweredCard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnsweredCard")
            .field("offer_id", &self.offer_id)
            .field("line", &self.line)
            .finish_non_exhaustive()
    }
}

/// What the Requests screen shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestsView {
    /// The relay offers contacts and this PC can use them; when it is `false` everything else is empty.
    pub available: bool,
    /// The requests waiting for an answer (the chip of the title).
    pub pending_count: usize,
    /// Waiting for an answer or being accepted, newest first.
    pub open: Vec<RequestCard>,
    /// The answered ones, newest first.
    pub answered: Vec<AnsweredCard>,
    pub max_pending_per_contact: u32,
    pub offer_lifetime_days: u32,
}

impl RequestsView {
    pub fn unavailable() -> Self {
        Self {
            available: false,
            pending_count: 0,
            open: Vec::new(),
            answered: Vec::new(),
            max_pending_per_contact: MAX_PENDING_PER_CONTACT,
            offer_lifetime_days: OFFER_LIFETIME_DAYS,
        }
    }
}

fn sender_of(r: &ContactRequest) -> Option<SenderView> {
    r.from.as_ref().map(|f| SenderView {
        initial: crate::contact_view::initial_of(&f.petname),
        petname: f.petname.clone(),
        level: f.level,
    })
}

/// The screen for `requests`, with `contacts` to tell a suspended link. `chosen` is the card the person opened.
pub fn build(
    requests: &[ContactRequest],
    contacts: &[Contact],
    chosen: Option<&str>,
) -> RequestsView {
    let suspended: HashSet<&str> = contacts
        .iter()
        .filter(|c| c.state == ContactLinkState::Suspended)
        .map(|c| c.peer_space_id.as_str())
        .collect();
    let open = open(requests);
    let expanded = expanded_id(&open, chosen).map(str::to_owned);
    RequestsView {
        available: true,
        pending_count: pending_count(requests),
        open: open
            .into_iter()
            .map(|r| {
                let contact_suspended = r
                    .from
                    .as_ref()
                    .is_some_and(|f| suspended.contains(f.peer_space_id.as_str()));
                RequestCard {
                    offer_id: r.offer_id.clone(),
                    sender: sender_of(r),
                    accepting: r.status == RequestStatus::Accepting,
                    message: r
                        .preview
                        .as_ref()
                        .map(|p| p.message.clone())
                        .unwrap_or_default(),
                    files: r
                        .preview
                        .as_ref()
                        .map(|p| {
                            p.files
                                .iter()
                                .map(|f| FileView {
                                    name: f.name.clone(),
                                    size: f.size,
                                    program: executable_names::is_executable(&f.name),
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    file_count: r.preview.as_ref().map_or(0, |p| p.file_count),
                    total_bytes: r.preview.as_ref().map_or(0, |p| p.total_bytes),
                    hidden: r.preview.as_ref().is_some_and(|p| p.hidden),
                    received_at: r.received_at,
                    expires_at: r.expires_at,
                    keep_suggestion_secs: r.preview.as_ref().and_then(|p| p.keep_suggestion_secs),
                    handled_elsewhere: r.handled_elsewhere,
                    warnings: warnings(r),
                    suspended: contact_suspended,
                    expanded: expanded.as_deref() == Some(r.offer_id.as_str()),
                    can_accept: can_accept(r, contact_suspended, false),
                    can_refuse: can_refuse(r, false),
                    can_block: can_block(r, false),
                }
            })
            .collect(),
        answered: answered(requests)
            .into_iter()
            .map(|r| AnsweredCard {
                offer_id: r.offer_id.clone(),
                sender: sender_of(r),
                line: answered_line(r),
                received_at: r.received_at,
            })
            .collect(),
        max_pending_per_contact: MAX_PENDING_PER_CONTACT,
        offer_lifetime_days: OFFER_LIFETIME_DAYS,
    }
}

// ---------------------------------------------------------------- the answers

/// The screen of the window: the requests and the contacts read from the core.
pub async fn view(
    core: &dyn ContactsCore,
    chosen: Option<&str>,
) -> Result<RequestsView, ContactFailure> {
    if !core.available() {
        return Ok(RequestsView::unavailable());
    }
    let (requests, contacts) = (core.requests().await?, core.list().await?);
    Ok(build(&requests, &contacts, chosen))
}

async fn find(
    core: &dyn ContactsCore,
    offer_id: &str,
) -> Result<(ContactRequest, bool), ContactFailure> {
    let request = core
        .requests()
        .await?
        .into_iter()
        .find(|r| r.offer_id == offer_id)
        .ok_or(ContactFailure::OfferNotFound)?;
    let suspended =
        match &request.from {
            Some(f) => core.list().await?.iter().any(|c| {
                c.peer_space_id == f.peer_space_id && c.state == ContactLinkState::Suspended
            }),
            None => false,
        };
    Ok((request, suspended))
}

/// Accepts: the files become an ordinary item of this person's space, whose id comes back. With `keep` false,
/// which is the default, the item never expires; the sender's suggestion is applied only when the box was
/// ticked and the sender suggested one ([`keep_applies`]). Refused here, before anything is sent, what the
/// card would not let the person do.
pub async fn accept(
    core: &dyn ContactsCore,
    offer_id: &str,
    keep: bool,
) -> Result<String, ContactFailure> {
    let (request, suspended) = find(core, offer_id).await?;
    if let Some(refusal) = accept_refusal(&request, suspended) {
        return Err(refusal);
    }
    core.accept(offer_id, keep_applies(&request, keep)).await
}

/// Refuses: the sender reads "not accepted" and nothing else.
pub async fn refuse(core: &dyn ContactsCore, offer_id: &str) -> Result<(), ContactFailure> {
    core.refuse(offer_id).await
}

/// Refuses the request, then blocks its sender (removes the contact and refuses any new exchange with it).
/// The refusal comes first so that the sender reads "not accepted" even if the block cannot reach the relay;
/// a refusal that fails is not a reason to keep the block from going through, because removing the link
/// closes the request all the same. A block that fails is the failure of the call, and the contact is then
/// listed as blocked (the core sets the flag first): blocking again, from its page, retries.
pub async fn block(core: &dyn ContactsCore, offer_id: &str) -> Result<(), ContactFailure> {
    let (request, _) = find(core, offer_id).await?;
    let Some(from) = request.from else {
        // A request that could not be attributed has no one to block.
        return Err(ContactFailure::ContactNotFound);
    };
    if request.status != RequestStatus::Pending {
        return Err(ContactFailure::Closed);
    }
    // Closed with the link below if it fails.
    let _ = core.refuse(offer_id).await;
    core.block(&from.peer_space_id).await
}

/// Forgets an answered request.
pub async fn dismiss(core: &dyn ContactsCore, offer_id: &str) -> Result<(), ContactFailure> {
    core.dismiss_request(offer_id).await
}

#[cfg(test)]
mod tests;
