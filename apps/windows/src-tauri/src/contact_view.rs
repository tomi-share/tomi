//! What the window shows of the contacts: the rules of the list and of the page of a contact, with
//! no window in them. The webview only draws what [`ContactListView`] and [`ContactSheet`] say.
//!
//! This is the Windows copy of the Android `ContactListLogic`, `OfferCards` and `PetnameInput`
//! (`apps/android/.../ui/contacts/`) and of the Apple `ContactListLogic`: the same rules and the same
//! cases in the tests (AGENTS.md, "Duplicated on purpose"). The rules are in Rust, not in the
//! webview, because the project has no test setup for TypeScript and the heuristics of the Windows
//! app live here (`detect.rs`).
//!
//! * the search ignores accents and case, in both directions: every word typed is found, in any
//!   order, in the name this person gave or in the name the contact presents;
//! * three filters (all, favourites, to verify again) whose counts are over every contact, whatever
//!   the search says;
//! * the letters of the names without their accents, a last section `#` for the others, an index
//!   rail from five letters;
//! * the recents (the three contacts last sent to) only on the full list of a long address book;
//! * the second line of a row says the most urgent thing first.
//!
//! One difference with Android: the diacritics dropped by the search are the combining marks of the
//! Latin, Greek and Cyrillic scripts (the blocks "Combining Diacritical Marks"), not every
//! non-spacing mark. Both the query and the names go through it, so a language that writes its own
//! marks (Devanagari, Thai) is simply compared as written.
//!
//! The names are content (AGENTS.md, golden rule 3): nothing here logs or keeps one, and the
//! `Debug` of every view that holds one is redacted. **Neither the list nor the page carries the
//! safety code or a device of the contact**: the code is read on its own, by the window only, when
//! the person presses "Show" (`contacts_safety_code`), and a contact's devices are not this person's
//! business (the core trusts every device of the contact's accepted device set).

use std::collections::BTreeMap;

use icu_normalizer::DecomposingNormalizer;
use serde::{Deserialize, Serialize};

use crate::contacts::{
    Contact, ContactLinkState, ContactRequest, OfferMessage, OfferState, OutgoingOffer,
    RequestStatus, VerificationLevel,
};
use crate::recipient;

/// How many contacts the "Recent" section shows.
pub const RECENTS_MAX: usize = 3;
/// A short list does not need a "Recent" section: it would only repeat what is on screen.
pub const RECENTS_MIN_CONTACTS: usize = 8;
/// The index rail appears from this many letters.
pub const INDEX_MIN_SECTIONS: usize = 5;
/// The section of a name that starts with no letter (a digit, an emoji...). Always last.
pub const OTHER_SECTION: &str = "#";
/// What a person may type as the name of a contact, in bytes (UTF-8): the core refuses more.
pub const PETNAME_MAX_BYTES: usize = 255;

/// The chips of the contact list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContactFilter {
    #[default]
    All,
    Favourites,
    ToVerify,
}

/// What each chip counts: always over every contact, whatever the search says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactCounts {
    pub all: usize,
    pub favourites: usize,
    pub to_verify: usize,
}

/// What the second line of a row (and the page) says about a contact, most urgent first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ContactStatus {
    Suspended,
    NeedsVerification,
    InPerson,
    Remote,
    None,
}

// ---------------------------------------------------------------- text

/// Letters that do not decompose in Unicode but that a person types without their stroke.
fn special(c: char) -> Option<&'static str> {
    Some(match c {
        'ß' => "ss",
        'ł' => "l",
        'ø' => "o",
        'đ' => "d",
        'æ' => "ae",
        'œ' => "oe",
        'ı' => "i",
        _ => return None,
    })
}

/// A combining diacritic of the Latin, Greek and Cyrillic scripts.
fn is_diacritic(c: char) -> bool {
    matches!(c as u32,
        0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/// `text` without its accents, in lower case, to compare what a person types with what is stored
/// ("Élodie" and "elodie" are the same). Only the combining marks are dropped, so the base letters
/// are all kept.
pub fn fold(text: &str) -> String {
    let decomposed = DecomposingNormalizer::new_nfd()
        .normalize(text)
        .to_lowercase();
    let mut out = String::with_capacity(decomposed.len());
    for c in decomposed.chars() {
        if is_diacritic(c) {
            continue;
        }
        match special(c) {
            Some(s) => out.push_str(s),
            None => out.push(c),
        }
    }
    out
}

/// Whether `contact` answers the pre-folded query `words`, given its already-folded `petname`.
fn matches_folded(folded_petname: &str, contact: &Contact, words: &[&str]) -> bool {
    if words.is_empty() {
        return true;
    }
    // Since each query word contains no whitespace, matching across `"{petname} {presented}"` is
    // equivalent to each word appearing in either name. Skip folding `presented_name` when
    // `petname` already matches every word or equals `presented_name`.
    if words.iter().all(|w| folded_petname.contains(w)) {
        return true;
    }
    if contact.presented_name == contact.petname {
        return false;
    }
    let folded_presented = fold(&contact.presented_name);
    words
        .iter()
        .all(|w| folded_petname.contains(w) || folded_presented.contains(w))
}

/// Whether `contact` answers the search: every word typed is found, in any order, in the name this
/// person gave or the name the contact presents. A blank search matches everything.
#[cfg(test)]
pub fn matches(contact: &Contact, query: &str) -> bool {
    let folded = fold(query);
    let words: Vec<&str> = folded.split_whitespace().collect();
    if words.is_empty() {
        return true;
    }
    matches_folded(&fold(&contact.petname), contact, &words)
}

fn letter_from_folded(folded: &str) -> String {
    match folded.trim().chars().next() {
        Some(c) if c.is_alphabetic() => c.to_uppercase().collect(),
        _ => OTHER_SECTION.to_owned(),
    }
}

/// The section a name belongs to: its first letter without accent, in upper case, or
/// [`OTHER_SECTION`].
#[cfg(test)]
pub fn letter_of(name: &str) -> String {
    letter_from_folded(&fold(name.trim()))
}

/// What the round avatar shows: the first character of the name, as it is written.
pub fn initial_of(name: &str) -> String {
    match name.trim().chars().next() {
        Some(c) => c.to_uppercase().collect(),
        None => "?".to_owned(),
    }
}

/// `raw` as it can be kept while typing: control characters removed, then cut so that it fits in
/// [`PETNAME_MAX_BYTES`], never inside a character. Whitespace around the name is left alone while
/// typing; [`petname_submitted`] trims it.
pub fn petname_clamp(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.chars().filter(|c| !c.is_control()) {
        if out.len() + c.len_utf8() > PETNAME_MAX_BYTES {
            break;
        }
        out.push(c);
    }
    out
}

/// The name to send to the core, or `None` when there is nothing to save (blank).
pub fn petname_submitted(raw: &str) -> Option<String> {
    let name = petname_clamp(raw).trim().to_owned();
    (!name.is_empty()).then_some(name)
}

// ---------------------------------------------------------------- the rules of the list

/// "To verify again": the link is suspended, or the core says it needs a new verification.
pub fn needs_reverification(c: &Contact) -> bool {
    c.state == ContactLinkState::Suspended || c.needs_verification
}

pub fn status_of(c: &Contact) -> ContactStatus {
    if c.state == ContactLinkState::Suspended {
        ContactStatus::Suspended
    } else if c.needs_verification {
        ContactStatus::NeedsVerification
    } else {
        match c.level {
            Some(VerificationLevel::InPerson) => ContactStatus::InPerson,
            Some(VerificationLevel::Remote) => ContactStatus::Remote,
            None => ContactStatus::None,
        }
    }
}

pub fn counts(contacts: &[Contact]) -> ContactCounts {
    ContactCounts {
        all: contacts.len(),
        favourites: contacts.iter().filter(|c| c.favourite).count(),
        to_verify: contacts.iter().filter(|c| needs_reverification(c)).count(),
    }
}

/// The contacts that pass `filter` and the search, paired with their folded `petname` (computed
/// once per contact for matching, sorting, and letter grouping).
pub(crate) fn filter_contacts_keyed<'a>(
    contacts: &'a [Contact],
    filter: ContactFilter,
    query: &str,
) -> Vec<(String, &'a Contact)> {
    let folded_query = fold(query);
    let words: Vec<&str> = folded_query.split_whitespace().collect();
    let mut keyed: Vec<(String, &Contact)> = contacts
        .iter()
        .filter(|c| match filter {
            ContactFilter::All => true,
            ContactFilter::Favourites => c.favourite,
            ContactFilter::ToVerify => needs_reverification(c),
        })
        .filter_map(|c| {
            let folded_petname = fold(&c.petname);
            matches_folded(&folded_petname, c, &words).then_some((folded_petname, c))
        })
        .collect();
    keyed.sort_by(|(fa, a), (fb, b)| {
        fa.cmp(fb)
            .then_with(|| a.petname.cmp(&b.petname))
            .then_with(|| a.peer_space_id.cmp(&b.peer_space_id))
    });
    keyed
}

/// The contacts that pass `filter` and the search, in the order of the list (by name, then by space
/// id so that two equal names keep a stable place).
#[cfg(test)]
pub fn filter_contacts<'a>(
    contacts: &'a [Contact],
    filter: ContactFilter,
    query: &str,
) -> Vec<&'a Contact> {
    filter_contacts_keyed(contacts, filter, query)
        .into_iter()
        .map(|(_, c)| c)
        .collect()
}

/// The contacts last sent to, most recent first.
pub fn recents(contacts: &[Contact]) -> Vec<&Contact> {
    let mut used: Vec<&Contact> = contacts.iter().filter(|c| c.last_used.is_some()).collect();
    used.sort_by_key(|c| std::cmp::Reverse(c.last_used));
    used.truncate(RECENTS_MAX);
    used
}

/// The requests that wait for an answer, which the "N pending requests" row counts.
pub fn pending_requests(requests: &[ContactRequest]) -> usize {
    requests
        .iter()
        .filter(|r| r.status == RequestStatus::Pending)
        .count()
}

/// One line of the list: what the window draws for a contact. No code, no device, no key.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactRow {
    pub peer_space_id: String,
    pub petname: String,
    /// What the round avatar shows.
    pub initial: String,
    pub status: ContactStatus,
    pub favourite: bool,
    pub level: Option<VerificationLevel>,
}

impl std::fmt::Debug for ContactRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContactRow")
            .field("status", &self.status)
            .field("favourite", &self.favourite)
            .finish_non_exhaustive()
    }
}

impl ContactRow {
    fn of(c: &Contact) -> Self {
        Self {
            peer_space_id: c.peer_space_id.clone(),
            petname: c.petname.clone(),
            initial: initial_of(&c.petname),
            status: status_of(c),
            favourite: c.favourite,
            level: c.level,
        }
    }
}

/// A letter of the list and its contacts, in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactSection {
    pub letter: String,
    pub contacts: Vec<ContactRow>,
}

/// `contacts` (already ordered, with their folded `petname`) cut in letters; [`OTHER_SECTION`]
/// last. Shared by the list and by the picker of a recipient.
pub(crate) fn group_keyed_by_letter<'a>(
    contacts: &[(String, &'a Contact)],
) -> Vec<(String, Vec<&'a Contact>)> {
    let mut by_letter: BTreeMap<(bool, String), Vec<&'a Contact>> = BTreeMap::new();
    for (folded, c) in contacts {
        let letter = letter_from_folded(folded);
        by_letter
            .entry((letter == OTHER_SECTION, letter))
            .or_default()
            .push(*c);
    }
    by_letter
        .into_iter()
        .map(|((_, letter), contacts)| (letter, contacts))
        .collect()
}

/// `contacts` (already ordered, with their folded `petname`) cut in letters, as rows.
fn sections(contacts: &[(String, &Contact)]) -> Vec<ContactSection> {
    group_keyed_by_letter(contacts)
        .into_iter()
        .map(|(letter, contacts)| ContactSection {
            letter,
            contacts: contacts.into_iter().map(ContactRow::of).collect(),
        })
        .collect()
}

/// What the list shows for a filter and a search: the recents, then the letters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactListView {
    /// The relay offers contacts and this PC can use them. When it is `false` everything else is
    /// empty: the window hides the contacts.
    pub available: bool,
    pub counts: ContactCounts,
    pub recents: Vec<ContactRow>,
    pub sections: Vec<ContactSection>,
    /// How many contacts match (the recents are not counted twice).
    pub matching: usize,
    /// The index rail is only worth its width on a long list.
    pub shows_index: bool,
    /// The requests that wait for an answer: a count, until the requests screen exists.
    pub pending_requests: usize,
}

impl ContactListView {
    pub fn unavailable() -> Self {
        Self {
            available: false,
            counts: ContactCounts {
                all: 0,
                favourites: 0,
                to_verify: 0,
            },
            recents: Vec::new(),
            sections: Vec::new(),
            matching: 0,
            shows_index: false,
            pending_requests: 0,
        }
    }

    /// The letters of the index rail, in order (the page reads them off `sections`).
    #[cfg(test)]
    pub fn letters(&self) -> Vec<&str> {
        self.sections.iter().map(|s| s.letter.as_str()).collect()
    }
}

/// The list for a filter and a search. The "Recent" section is only there on the full list of a long
/// enough address book, with no search: a search or a filter wants the answer, not a second copy of
/// it.
pub fn build_list(
    contacts: &[Contact],
    requests: &[ContactRequest],
    filter: ContactFilter,
    query: &str,
) -> ContactListView {
    let shown = filter_contacts_keyed(contacts, filter, query);
    let with_recents = filter == ContactFilter::All
        && query.trim().is_empty()
        && contacts.len() >= RECENTS_MIN_CONTACTS;
    let sections = sections(&shown);
    ContactListView {
        available: true,
        counts: counts(contacts),
        recents: if with_recents {
            recents(contacts).into_iter().map(ContactRow::of).collect()
        } else {
            Vec::new()
        },
        matching: shown.len(),
        shows_index: sections.len() >= INDEX_MIN_SECTIONS,
        sections,
        pending_requests: pending_requests(requests),
    }
}

// ---------------------------------------------------------------- the page of a contact

/// What the page says first about a contact that needs attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Attention {
    None,
    Suspended,
    NeedsVerification,
}

/// The contact at the top of its page.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetContact {
    pub peer_space_id: String,
    pub petname: String,
    pub initial: String,
    /// What the contact says they are called, only when it adds something to the name this person
    /// gave: nothing verifies it, so the page shows it as a claim.
    pub presents_as: Option<String>,
    pub level: Option<VerificationLevel>,
    pub favourite: bool,
    /// Local only: set on this device, the link may not be closed at the relay yet. Blocking again
    /// is the retry.
    pub blocked: bool,
    pub suspended: bool,
    pub attention: Attention,
    /// The "Send" button is shown: the picker of the composer would let this contact be chosen right
    /// now (the relay offers contacts and the link works, [`recipient::can_choose`]).
    pub can_send: bool,
}

impl std::fmt::Debug for SheetContact {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SheetContact")
            .field("attention", &self.attention)
            .field("can_send", &self.can_send)
            .finish_non_exhaustive()
    }
}

/// The one line that says where a sent offer stands. It is the state of the offer, never what the
/// recipient did with the files: refused, ended, removed and blocked all read "Not accepted".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum OfferLabel {
    Uploading,
    Pending,
    Accepted,
    NotAccepted,
    Withdrawn,
    /// A withdrawal that the core has not settled at the relay yet: it cannot be cleared until the
    /// next sync.
    Withdrawing,
    Failed,
}

/// What a card of the "Sent" list offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum OfferAction {
    /// Takes the offer back: the recipient has not answered yet.
    Withdraw,
    /// Clears the card from this device once the offer is finished; the recipient's copy is never
    /// touched.
    Dismiss,
    None,
}

/// What follows the state on a card of a sent offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum OfferDetail {
    /// "expires in 6 d": the offer waits and the relay drops it then.
    ExpiresIn,
    /// The time of the last change: the offer is over.
    ChangedAt,
    None,
}

pub fn offer_label(o: &OutgoingOffer) -> OfferLabel {
    if is_being_withdrawn(o) {
        return OfferLabel::Withdrawing;
    }
    match o.state {
        OfferState::Uploading => OfferLabel::Uploading,
        OfferState::Pending => OfferLabel::Pending,
        OfferState::Accepted => OfferLabel::Accepted,
        OfferState::NotAccepted => OfferLabel::NotAccepted,
        OfferState::Withdrawn => OfferLabel::Withdrawn,
        OfferState::Failed => OfferLabel::Failed,
    }
}

/// A withdrawal that the core has not settled at the relay yet: the offer reads "Withdrawn" but
/// cannot be cleared until the next sync.
pub fn is_being_withdrawn(o: &OutgoingOffer) -> bool {
    o.state == OfferState::Withdrawn && !o.dismissable
}

/// What the card offers: "Withdraw" while the core says the offer can be taken back, "Clear" only
/// when the core says it can be cleared now, nothing otherwise.
pub fn offer_action(o: &OutgoingOffer) -> OfferAction {
    if o.withdrawable {
        OfferAction::Withdraw
    } else if o.dismissable {
        OfferAction::Dismiss
    } else {
        OfferAction::None
    }
}

pub fn offer_detail(o: &OutgoingOffer) -> OfferDetail {
    match o.state {
        OfferState::Pending | OfferState::Uploading => OfferDetail::ExpiresIn,
        OfferState::Accepted | OfferState::NotAccepted | OfferState::Failed => {
            OfferDetail::ChangedAt
        }
        OfferState::Withdrawn if is_being_withdrawn(o) => OfferDetail::None,
        OfferState::Withdrawn => OfferDetail::ChangedAt,
    }
}

/// The first file name the card shows, `None` when this device does not know any (an offer another
/// device of the person made).
pub fn first_name(o: &OutgoingOffer) -> Option<&str> {
    o.names
        .iter()
        .map(String::as_str)
        .find(|n| !n.trim().is_empty())
}

/// The line a card of a sent offer shows when it has no file name to show: the title sent with it,
/// else (no file is named) its link, else the first line of its text. `None`: the card names its first
/// file, or says how many files there are.
pub fn offer_heading(o: &OutgoingOffer) -> Option<String> {
    let nonblank = |s: &Option<String>| {
        s.as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned)
    };
    if let Some(title) = nonblank(&o.message.title) {
        return Some(title);
    }
    if first_name(o).is_some() {
        return None;
    }
    nonblank(&o.message.url).or_else(|| {
        o.message
            .text
            .as_deref()
            .and_then(|t| t.lines().map(str::trim).find(|l| !l.is_empty()))
            .map(|l| l.chars().take(HEADING_MAX_CHARS).collect())
    })
}

/// How much of the first line of a text the card shows (the detail shows all of it).
const HEADING_MAX_CHARS: usize = 120;

/// One file of a sent offer, for its detail. `size` is `None` when this device does not know it (an
/// offer another device made).
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SentFile {
    pub name: String,
    pub size: Option<u64>,
}

impl std::fmt::Debug for SentFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SentFile(<redacted>)")
    }
}

/// One offer sent to a contact. The names of the files and the message are content: shown on this
/// window, and nowhere else. The card itself is compact (`heading` or `first_name`, the state, the
/// recipient); the rest is for its detail.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfferCard {
    pub offer_id: String,
    pub first_name: Option<String>,
    /// [`offer_heading`]: shown instead of the file name.
    pub heading: Option<String>,
    pub file_count: u32,
    pub total_bytes: u64,
    pub label: OfferLabel,
    pub action: OfferAction,
    pub detail: OfferDetail,
    pub created_at: i64,
    pub expires_at: i64,
    pub changed_at: i64,
    /// The message sent with it, for the detail: all of it on the device that sent it, the title
    /// only otherwise.
    pub message: OfferMessage,
    /// It carried a title, a text or a link.
    pub has_message: bool,
    /// The files this device knows the names of, in order, with their sizes when known.
    pub files: Vec<SentFile>,
    /// Hidden content: the card and its detail say so and name nothing of it.
    pub hidden: bool,
}

impl std::fmt::Debug for OfferCard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OfferCard")
            .field("offer_id", &self.offer_id)
            .field("label", &self.label)
            .field("action", &self.action)
            .finish_non_exhaustive()
    }
}

impl OfferCard {
    /// The card of an offer: the one of the page of a contact and of the feed.
    pub fn of(o: &OutgoingOffer) -> Self {
        Self {
            offer_id: o.offer_id.clone(),
            first_name: first_name(o).map(str::to_owned),
            heading: offer_heading(o),
            file_count: o.file_count,
            total_bytes: o.total_bytes,
            label: offer_label(o),
            action: offer_action(o),
            detail: offer_detail(o),
            created_at: o.created_at,
            expires_at: o.expires_at,
            changed_at: o.changed_at,
            message: o.message.clone(),
            has_message: o.has_message,
            files: o
                .names
                .iter()
                .enumerate()
                .filter(|(_, n)| !n.trim().is_empty())
                .map(|(i, n)| SentFile {
                    name: n.clone(),
                    size: o.sizes.get(i).copied(),
                })
                .collect(),
            hidden: o.hidden,
        }
    }
}

/// The page of one contact: who they are, and the offers sent to them (newest first). Not their
/// devices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContactSheet {
    pub contact: SheetContact,
    pub offers: Vec<OfferCard>,
}

/// `offered`: the relay offers contacts, as the picker of the composer reads it.
pub fn build_sheet(contact: &Contact, offers: &[OutgoingOffer], offered: bool) -> ContactSheet {
    let suspended = contact.state == ContactLinkState::Suspended;
    let presented = contact.presented_name.trim();
    let presents_as = (!presented.is_empty() && fold(presented) != fold(contact.petname.trim()))
        .then(|| presented.to_owned());
    ContactSheet {
        contact: SheetContact {
            peer_space_id: contact.peer_space_id.clone(),
            petname: contact.petname.clone(),
            initial: initial_of(&contact.petname),
            presents_as,
            level: contact.level,
            favourite: contact.favourite,
            blocked: contact.blocked,
            suspended,
            attention: if suspended {
                Attention::Suspended
            } else if contact.needs_verification {
                Attention::NeedsVerification
            } else {
                Attention::None
            },
            can_send: recipient::can_choose(contact, offered),
        },
        offers: offers
            .iter()
            .filter(|o| o.peer_space_id == contact.peer_space_id)
            .map(OfferCard::of)
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contacts::{ContactDevice, SafetyCode};

    fn contact(name: &str) -> Contact {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Contact {
            peer_space_id: format!("00000000-0000-4000-8000-{n:012}"),
            petname: name.into(),
            presented_name: name.into(),
            state: ContactLinkState::Active,
            level: Some(VerificationLevel::InPerson),
            favourite: false,
            blocked: false,
            last_used: None,
            safety_code: SafetyCode::new("4821 7390 1156 0942 6638"),
            devices: vec![ContactDevice {
                fingerprint: "0101 0101 0000 0000".into(),
                capable: true,
                confirmed: true,
            }],
            needs_verification: false,
            can_send: true,
            can_send_hidden: true,
        }
    }

    fn fav(name: &str) -> Contact {
        Contact {
            favourite: true,
            ..contact(name)
        }
    }

    fn names(rows: &[ContactRow]) -> Vec<&str> {
        rows.iter().map(|r| r.petname.as_str()).collect()
    }

    fn request(status: RequestStatus) -> ContactRequest {
        ContactRequest {
            offer_id: "o".into(),
            from: None,
            status,
            received_at: 0,
            expires_at: 0,
            handled_elsewhere: false,
            reason: None,
            item_id: None,
            preview: None,
        }
    }

    // ---- search ----

    #[test]
    fn fold_drops_accents_and_case_and_keeps_the_letters() {
        assert_eq!(fold("Élodie"), "elodie");
        assert_eq!(fold("ÇAĞLAR"), "caglar");
        assert_eq!(fold("Łukasz"), "lukasz");
        assert_eq!(fold("Straße"), "strasse");
        assert_eq!(fold("Adrien Roux"), "adrien roux");
        // A letter without a Latin base stays itself.
        assert_eq!(fold("Иван"), "иван");
        // A precomposed letter and its decomposed form are the same.
        assert_eq!(fold("e\u{301}lodie"), "elodie");
        // A script that writes its own marks is compared as written.
        assert_eq!(fold("कि"), "कि");
    }

    #[test]
    fn search_ignores_accents_and_case_in_both_directions() {
        let elodie = contact("Élodie");
        let adrien = contact("Adrien");
        for query in ["elo", "ÉLO", "élodie", "ELODIE", "  elodie  "] {
            assert!(matches(&elodie, query), "{query}");
            assert!(!matches(&adrien, query), "{query}");
        }
        // The stored name has no accent, the person types one.
        assert!(matches(&contact("Lea"), "Léa"));
    }

    #[test]
    fn every_word_typed_must_be_found_in_any_order() {
        let adrien = contact("Adrien Roux");
        assert!(matches(&adrien, "roux adrien"));
        assert!(matches(&adrien, "dri ou"));
        assert!(!matches(&adrien, "adrien martin"));
    }

    #[test]
    fn the_name_the_contact_presents_is_searched_too_and_a_blank_search_matches_everyone() {
        let marc = Contact {
            presented_name: "Marcel Dupont".into(),
            ..contact("Marc du bureau")
        };
        assert!(matches(&marc, "dupont"));
        assert!(matches(&marc, ""));
        assert!(matches(&marc, "   "));
        assert!(!matches(&marc, "zoé"));
    }

    // ---- filters and counts ----

    fn suspended(name: &str) -> Contact {
        Contact {
            state: ContactLinkState::Suspended,
            ..fav(name)
        }
    }

    fn to_verify(name: &str) -> Contact {
        Contact {
            needs_verification: true,
            ..contact(name)
        }
    }

    #[test]
    fn the_filters_and_their_counts() {
        let all = vec![
            fav("Ana"),
            contact("Bea"),
            suspended("Cleo"),
            to_verify("Dan"),
        ];
        let c = counts(&all);
        assert_eq!((c.all, c.favourites, c.to_verify), (4, 2, 2));
        let shown = |f| {
            filter_contacts(&all, f, "")
                .iter()
                .map(|c| c.petname.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(shown(ContactFilter::All), ["Ana", "Bea", "Cleo", "Dan"]);
        assert_eq!(shown(ContactFilter::Favourites), ["Ana", "Cleo"]);
        assert_eq!(shown(ContactFilter::ToVerify), ["Cleo", "Dan"]);
    }

    #[test]
    fn a_filter_and_a_search_narrow_together_and_the_counts_do_not_follow_the_search() {
        let all = vec![
            fav("Ana"),
            fav("Anouk"),
            contact("Anton"),
            suspended("Cleo"),
        ];
        let view = build_list(&all, &[], ContactFilter::Favourites, "an");
        assert_eq!(view.sections.len(), 1);
        assert_eq!(names(&view.sections[0].contacts), ["Ana", "Anouk"]);
        // The chips count every contact, not what the search kept.
        assert_eq!(
            (
                view.counts.all,
                view.counts.favourites,
                view.counts.to_verify
            ),
            (4, 3, 1)
        );
        assert_eq!(view.matching, 2);
    }

    #[test]
    fn a_suspended_link_and_a_link_that_needs_verification_both_read_to_verify_again() {
        assert!(needs_reverification(&suspended("A")));
        assert!(needs_reverification(&to_verify("B")));
        assert!(!needs_reverification(&contact("C")));
    }

    #[test]
    fn the_status_line_says_the_most_urgent_thing_first() {
        let all_wrong = Contact {
            needs_verification: true,
            state: ContactLinkState::Suspended,
            ..contact("A")
        };
        assert_eq!(status_of(&all_wrong), ContactStatus::Suspended);
        let needs = Contact {
            needs_verification: true,
            ..contact("B")
        };
        assert_eq!(status_of(&needs), ContactStatus::NeedsVerification);
        // A contact's devices are not this person's business: a device that cannot receive files
        // yet says nothing in the list.
        let incapable = Contact {
            devices: vec![ContactDevice {
                fingerprint: "x".into(),
                capable: false,
                confirmed: true,
            }],
            ..contact("D")
        };
        assert_eq!(status_of(&incapable), ContactStatus::InPerson);
        let remote = Contact {
            level: Some(VerificationLevel::Remote),
            ..contact("E")
        };
        assert_eq!(status_of(&remote), ContactStatus::Remote);
        let none = Contact {
            level: None,
            ..contact("F")
        };
        assert_eq!(status_of(&none), ContactStatus::None);
    }

    // ---- letters ----

    #[test]
    fn sections_are_the_letters_of_the_names_without_their_accents_and_the_others_come_last() {
        let all: Vec<Contact> = [
            "Élodie",
            "Adrien",
            "Amélie",
            "42 rue",
            "Zoé",
            "😀 Smiley",
            "émile",
        ]
        .into_iter()
        .map(contact)
        .collect();
        let view = build_list(&all, &[], ContactFilter::All, "");
        assert_eq!(view.letters(), ["A", "E", "Z", "#"]);
        assert_eq!(names(&view.sections[0].contacts), ["Adrien", "Amélie"]);
        // Élodie and émile share the E, in the order of their names without accents.
        assert_eq!(names(&view.sections[1].contacts), ["Élodie", "émile"]);
        assert_eq!(names(&view.sections[3].contacts), ["42 rue", "😀 Smiley"]);
        assert_eq!(letter_of("Straße"), "S");
        assert_eq!(letter_of("   "), "#");
    }

    #[test]
    fn two_equal_names_keep_a_stable_place() {
        let (a, b) = (contact("Same"), contact("Same"));
        // Whatever order they come in, the one with the smaller space id is first.
        let (first, second) = if a.peer_space_id < b.peer_space_id {
            (&a, &b)
        } else {
            (&b, &a)
        };
        for given in [vec![a.clone(), b.clone()], vec![b.clone(), a.clone()]] {
            let shown = filter_contacts(&given, ContactFilter::All, "");
            assert_eq!(shown[0].peer_space_id, first.peer_space_id);
            assert_eq!(shown[1].peer_space_id, second.peer_space_id);
        }
    }

    #[test]
    fn the_index_lists_the_letters_in_the_list() {
        let all: Vec<Contact> = ["Ana", "Bea", "Cleo", "Dan", "Eve", "Fay"]
            .into_iter()
            .map(contact)
            .collect();
        let view = build_list(&all, &[], ContactFilter::All, "");
        assert_eq!(view.letters(), ["A", "B", "C", "D", "E", "F"]);
        assert!(view.shows_index);
        let short = build_list(&all[..INDEX_MIN_SECTIONS - 1], &[], ContactFilter::All, "");
        assert!(!short.shows_index);
    }

    #[test]
    fn an_empty_result_has_no_section() {
        let view = build_list(&[contact("Ana")], &[], ContactFilter::All, "zzz");
        assert!(view.sections.is_empty() && view.recents.is_empty());
        assert_eq!(view.matching, 0);
        assert_eq!(view.counts.all, 1);
        assert!(view.available);
    }

    // ---- recents ----

    fn address_book(size: usize, used: &[(usize, i64)]) -> Vec<Contact> {
        (0..size)
            .map(|i| {
                let letter = char::from(b'A' + u8::try_from(i).unwrap());
                Contact {
                    last_used: used.iter().find(|(n, _)| *n == i).map(|(_, t)| *t),
                    ..contact(&format!("Person {letter}"))
                }
            })
            .collect()
    }

    #[test]
    fn recents_are_the_contacts_last_sent_to_newest_first_at_most_three() {
        let book = address_book(10, &[(0, 100), (3, 400), (5, 300), (7, 200), (9, 50)]);
        let shown: Vec<_> = recents(&book).iter().map(|c| c.petname.clone()).collect();
        assert_eq!(shown, ["Person D", "Person F", "Person H"]);
    }

    #[test]
    fn the_recent_section_is_only_on_a_long_full_list_without_a_search() {
        let used = [(1, 10), (2, 20)];
        let long = address_book(RECENTS_MIN_CONTACTS, &used);
        let view = build_list(&long, &[], ContactFilter::All, "");
        assert_eq!(names(&view.recents), ["Person C", "Person B"]);
        // The section is not counted twice.
        assert_eq!(view.matching, long.len());
        assert!(build_list(&long, &[], ContactFilter::All, "person")
            .recents
            .is_empty());
        assert!(
            build_list(&long, &[], ContactFilter::All, "   ")
                .recents
                .len()
                == 2
        );
        assert!(build_list(&long, &[], ContactFilter::Favourites, "")
            .recents
            .is_empty());
        let short = address_book(RECENTS_MIN_CONTACTS - 1, &used);
        assert!(build_list(&short, &[], ContactFilter::All, "")
            .recents
            .is_empty());
    }

    // ---- the rest ----

    #[test]
    fn only_the_requests_that_wait_for_an_answer_are_pending() {
        let requests: Vec<_> = [
            RequestStatus::Pending,
            RequestStatus::Pending,
            RequestStatus::Accepting,
            RequestStatus::Accepted,
            RequestStatus::Refused,
            RequestStatus::Rejected,
            RequestStatus::Expired,
        ]
        .into_iter()
        .map(request)
        .collect();
        assert_eq!(pending_requests(&requests), 2);
        assert_eq!(pending_requests(&[]), 0);
        assert_eq!(
            build_list(&[contact("A")], &requests, ContactFilter::All, "").pending_requests,
            2
        );
    }

    #[test]
    fn the_avatar_shows_the_first_character_as_it_is_written() {
        assert_eq!(initial_of("  élodie"), "É");
        assert_eq!(initial_of("😀 Smiley"), "😀");
        assert_eq!(initial_of("   "), "?");
    }

    #[test]
    fn an_unavailable_list_is_empty_and_says_so() {
        let v = ContactListView::unavailable();
        assert!(!v.available && v.sections.is_empty() && v.recents.is_empty());
        assert_eq!((v.counts.all, v.pending_requests), (0, 0));
    }

    // ---- the page ----

    fn offer(state: OfferState, withdrawable: bool, dismissable: bool) -> OutgoingOffer {
        OutgoingOffer {
            offer_id: "o1".into(),
            peer_space_id: "p".into(),
            state,
            created_at: 1,
            changed_at: 2,
            expires_at: 3,
            file_count: 2,
            total_bytes: 10,
            names: vec!["a.pdf".into(), "b.pdf".into()],
            sizes: vec![4, 6],
            message: OfferMessage::default(),
            has_message: false,
            withdrawable,
            dismissable,
            hidden: false,
        }
    }

    #[test]
    fn a_card_shows_the_title_else_a_file_else_the_link_or_the_first_line_of_the_text() {
        let with = |title: Option<&str>, text: Option<&str>, url: Option<&str>, names: &[&str]| {
            let o = OutgoingOffer {
                names: names.iter().map(|s| (*s).into()).collect(),
                message: OfferMessage {
                    title: title.map(str::to_owned),
                    text: text.map(str::to_owned),
                    markdown: false,
                    url: url.map(str::to_owned),
                },
                ..offer(OfferState::Pending, true, false)
            };
            OfferCard::of(&o)
        };
        // The title wins, files or not.
        let c = with(Some(" Devis "), Some("x"), None, &["a.pdf"]);
        assert_eq!(c.heading.as_deref(), Some("Devis"));
        assert_eq!(c.first_name.as_deref(), Some("a.pdf"));
        // No title: the file name (the heading stays empty).
        assert_eq!(
            with(None, Some("x"), Some("https://e.org"), &["a.pdf"]).heading,
            None
        );
        // No title, no file: the link, else the first line of the text.
        assert_eq!(
            with(None, Some("x"), Some("https://e.org"), &[])
                .heading
                .as_deref(),
            Some("https://e.org")
        );
        assert_eq!(
            with(None, Some("\n  Bonjour  \nsuite"), None, &[])
                .heading
                .as_deref(),
            Some("Bonjour")
        );
        let long = "a".repeat(500);
        assert_eq!(
            with(None, Some(&long), None, &[])
                .heading
                .map(|h| h.chars().count()),
            Some(HEADING_MAX_CHARS)
        );
        // An offer another device made, with no title: nothing to name it by.
        assert_eq!(with(None, None, None, &["", ""]).heading, None);
    }

    #[test]
    fn the_detail_of_a_card_has_the_message_and_the_files_this_device_knows() {
        let mut o = offer(OfferState::Accepted, false, true);
        o.message = OfferMessage {
            title: Some("Devis".into()),
            text: Some("**Bonjour**".into()),
            markdown: true,
            url: Some("https://example.org/devis".into()),
        };
        o.has_message = true;
        let c = OfferCard::of(&o);
        assert_eq!(c.message, o.message);
        assert!(c.has_message);
        assert_eq!(c.created_at, 1);
        let files: Vec<_> = c.files.iter().map(|f| (f.name.as_str(), f.size)).collect();
        assert_eq!(files, [("a.pdf", Some(4)), ("b.pdf", Some(6))]);
        // Another device sent it: the first name only, no size.
        o.names = vec!["a.pdf".into(), String::new()];
        o.sizes = Vec::new();
        let files: Vec<_> = OfferCard::of(&o)
            .files
            .iter()
            .map(|f| (f.name.clone(), f.size))
            .collect();
        assert_eq!(files, [("a.pdf".to_owned(), None)]);
        // What a card prints names nothing.
        let printed = format!("{:?} {:?}", OfferCard::of(&o), OfferCard::of(&o).files);
        assert!(
            !printed.contains("a.pdf") && !printed.contains("Devis"),
            "{printed}"
        );
    }

    #[test]
    fn each_state_of_an_offer_has_its_own_words_and_not_accepted_is_the_single_wording() {
        let label = |s| offer_label(&offer(s, false, true));
        assert_eq!(label(OfferState::Uploading), OfferLabel::Uploading);
        assert_eq!(label(OfferState::Pending), OfferLabel::Pending);
        assert_eq!(label(OfferState::Accepted), OfferLabel::Accepted);
        assert_eq!(label(OfferState::NotAccepted), OfferLabel::NotAccepted);
        assert_eq!(label(OfferState::Withdrawn), OfferLabel::Withdrawn);
        assert_eq!(label(OfferState::Failed), OfferLabel::Failed);
    }

    #[test]
    fn an_offer_that_can_be_taken_back_offers_withdraw_one_that_can_be_cleared_offers_clear_any_other_nothing(
    ) {
        assert_eq!(
            offer_action(&offer(OfferState::Pending, true, false)),
            OfferAction::Withdraw
        );
        assert_eq!(
            offer_action(&offer(OfferState::Uploading, true, false)),
            OfferAction::Withdraw
        );
        assert_eq!(
            offer_action(&offer(OfferState::Pending, false, false)),
            OfferAction::None
        );
        assert_eq!(
            offer_action(&offer(OfferState::Uploading, false, false)),
            OfferAction::None
        );
        for finished in [
            OfferState::Accepted,
            OfferState::NotAccepted,
            OfferState::Withdrawn,
            OfferState::Failed,
        ] {
            assert_eq!(
                offer_action(&offer(finished, false, true)),
                OfferAction::Dismiss,
                "{finished:?}"
            );
        }
    }

    #[test]
    fn a_withdrawal_that_is_not_settled_reads_being_withdrawn_and_offers_nothing() {
        let unsettled = offer(OfferState::Withdrawn, false, false);
        assert!(is_being_withdrawn(&unsettled));
        assert_eq!(offer_label(&unsettled), OfferLabel::Withdrawing);
        assert_eq!(offer_action(&unsettled), OfferAction::None);
        assert_eq!(offer_detail(&unsettled), OfferDetail::None);
        let settled = offer(OfferState::Withdrawn, false, true);
        assert!(!is_being_withdrawn(&settled));
        assert_eq!(offer_label(&settled), OfferLabel::Withdrawn);
        assert_eq!(offer_action(&settled), OfferAction::Dismiss);
        assert_eq!(offer_detail(&settled), OfferDetail::ChangedAt);
        // Only a withdrawn offer can be being withdrawn.
        for s in [
            OfferState::Uploading,
            OfferState::Pending,
            OfferState::Accepted,
            OfferState::NotAccepted,
            OfferState::Failed,
        ] {
            assert!(!is_being_withdrawn(&offer(s, false, false)), "{s:?}");
        }
    }

    #[test]
    fn the_detail_says_how_long_an_offer_waits_or_when_it_ended() {
        assert_eq!(
            offer_detail(&offer(OfferState::Pending, true, false)),
            OfferDetail::ExpiresIn
        );
        assert_eq!(
            offer_detail(&offer(OfferState::Uploading, true, false)),
            OfferDetail::ExpiresIn
        );
        assert_eq!(
            offer_detail(&offer(OfferState::Accepted, false, true)),
            OfferDetail::ChangedAt
        );
        assert_eq!(
            offer_detail(&offer(OfferState::Failed, false, true)),
            OfferDetail::ChangedAt
        );
    }

    #[test]
    fn the_card_of_a_hidden_offer_says_so_and_names_nothing() {
        let card = OfferCard::of(&OutgoingOffer {
            names: Vec::new(),
            sizes: Vec::new(),
            hidden: true,
            ..offer(OfferState::Pending, true, false)
        });
        assert!(card.hidden && card.files.is_empty());
        assert!(card.first_name.is_none() && card.heading.is_none());
        assert_eq!((card.file_count, card.total_bytes), (2, 10));
        assert!(!OfferCard::of(&offer(OfferState::Pending, true, false)).hidden);
    }

    #[test]
    fn the_first_name_is_the_first_one_this_device_knows() {
        assert_eq!(
            first_name(&offer(OfferState::Pending, false, false)),
            Some("a.pdf")
        );
        let named = |names: &[&str]| OutgoingOffer {
            names: names.iter().map(|s| (*s).into()).collect(),
            ..offer(OfferState::Pending, false, false)
        };
        assert_eq!(first_name(&named(&["", "b.pdf"])), Some("b.pdf"));
        assert_eq!(first_name(&named(&["", " "])), None);
        assert_eq!(first_name(&named(&[])), None);
    }

    #[test]
    fn a_typed_name_loses_its_control_characters_and_is_cut_to_255_bytes() {
        assert_eq!(petname_clamp("Léa"), "Léa");
        assert_eq!(petname_clamp("a\u{0}b\n"), "ab");
        // Two bytes a letter: 127 letters and no half letter.
        let clamped = petname_clamp(&"é".repeat(200));
        assert!(clamped.len() <= PETNAME_MAX_BYTES);
        assert_eq!(clamped.chars().count(), 127);
        // Four bytes an emoji, never cut inside one.
        let emoji = petname_clamp(&format!("a{}", "😀".repeat(100)));
        assert!(emoji.len() <= PETNAME_MAX_BYTES);
        assert_eq!(emoji, format!("a{}", "😀".repeat(63)));
    }

    #[test]
    fn the_name_sent_to_the_core_is_trimmed_and_a_blank_one_is_not_sent() {
        assert_eq!(petname_submitted("  Léa  ").as_deref(), Some("Léa"));
        for blank in ["   ", "\n\t", ""] {
            assert_eq!(petname_submitted(blank), None, "{blank:?}");
        }
    }

    #[test]
    fn the_page_of_a_contact_says_what_needs_attention_and_nothing_of_its_devices() {
        let lea = Contact {
            presented_name: "Léa Durand".into(),
            devices: vec![
                ContactDevice {
                    fingerprint: "AAAA".into(),
                    capable: true,
                    confirmed: true,
                },
                ContactDevice {
                    fingerprint: "BBBB".into(),
                    capable: true,
                    confirmed: true,
                },
                ContactDevice {
                    fingerprint: "CCCC".into(),
                    capable: false,
                    confirmed: true,
                },
            ],
            ..contact("Léa")
        };
        let mine = OutgoingOffer {
            peer_space_id: lea.peer_space_id.clone(),
            ..offer(OfferState::Pending, true, false)
        };
        let theirs = OutgoingOffer {
            offer_id: "other".into(),
            peer_space_id: "someone else".into(),
            ..offer(OfferState::Pending, true, false)
        };
        let sheet = build_sheet(&lea, &[mine, theirs], true);
        let c = &sheet.contact;
        assert_eq!(c.initial, "L");
        // A claim that adds something is shown; one that only repeats the name is not.
        assert_eq!(c.presents_as.as_deref(), Some("Léa Durand"));
        assert_eq!(
            build_sheet(&contact("Léa"), &[], true).contact.presents_as,
            None
        );
        let accent = Contact {
            presented_name: " LEA ".into(),
            ..contact("Léa")
        };
        assert_eq!(build_sheet(&accent, &[], true).contact.presents_as, None);
        let blank = Contact {
            presented_name: "  ".into(),
            ..contact("Léa")
        };
        assert_eq!(build_sheet(&blank, &[], true).contact.presents_as, None);
        assert_eq!(c.attention, Attention::None);
        assert!(!c.suspended);
        // Only the offers sent to this contact.
        assert_eq!(sheet.offers.len(), 1);
        assert_eq!(sheet.offers[0].action, OfferAction::Withdraw);
        assert_eq!(sheet.offers[0].first_name.as_deref(), Some("a.pdf"));
        // No code, no key, no device.
        let json = serde_json::to_string(&sheet).unwrap();
        for forbidden in [
            "4821", "safety", "ed25519", "devices", "AAAA", "BBBB", "CCCC",
        ] {
            assert!(!json.contains(forbidden), "{forbidden} in {json}");
        }

        let suspended = build_sheet(&suspended("S"), &[], true).contact;
        assert_eq!(suspended.attention, Attention::Suspended);
        assert!(suspended.suspended);
        assert_eq!(
            build_sheet(&to_verify("V"), &[], true).contact.attention,
            Attention::NeedsVerification
        );
        let blocked = Contact {
            blocked: true,
            ..contact("B")
        };
        assert!(build_sheet(&blocked, &[], true).contact.blocked);
    }

    #[test]
    fn send_is_offered_for_a_contact_the_composer_lets_choose_and_follows_the_relay() {
        let lea = contact("Léa");
        assert!(build_sheet(&lea, &[], true).contact.can_send);
        assert!(
            !build_sheet(&lea, &[], false).contact.can_send,
            "contacts not offered"
        );
        // A suspended link, a contact with no confirmed device and a half-done block: not offered.
        for c in [
            suspended("S"),
            Contact {
                can_send: false,
                ..contact("N")
            },
            Contact {
                blocked: true,
                ..contact("B")
            },
        ] {
            assert!(!build_sheet(&c, &[], true).contact.can_send);
        }
    }

    #[test]
    fn the_list_and_the_page_carry_no_code_and_print_no_name() {
        let all = vec![fav("Léa Durand"), contact("Marc")];
        let view = build_list(&all, &[], ContactFilter::All, "");
        let json = serde_json::to_string(&view).unwrap();
        for forbidden in ["4821", "7390", "0101", "safety", "devices", "ed25519"] {
            assert!(!json.contains(forbidden), "{forbidden} in {json}");
        }
        let sheet = build_sheet(&all[0], &[offer(OfferState::Pending, true, false)], true);
        for text in [
            format!("{view:?}"),
            format!("{sheet:?}"),
            format!("{:?}", view.sections[0].contacts),
        ] {
            for name in ["Léa", "Durand", "Marc", "a.pdf", "0101"] {
                assert!(!text.contains(name), "{name} in {text}");
            }
        }
    }
}
