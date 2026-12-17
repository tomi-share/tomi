//! Who a send goes to: the rules of the "Recipient" control of the composer and of the picker, with no
//! window in them. The webview only draws what [`RecipientState`] and [`PickerModel`] say.
//!
//! This is the Windows copy of the Android `RecipientLogic` (`apps/android/.../ui/send/`, the reference
//! suite is `RecipientLogicTest.kt`) and of the Apple `RecipientLogic`, with the same rules and the same
//! cases in the tests (AGENTS.md, "Duplicated on purpose"):
//!
//! * the recipient is the person's own devices (the default, and the only value the quick paths use) or
//!   a contact, who has to accept; it is **never restored from memory**: a new draft starts on "My
//!   devices";
//! * a contact gets what the person's own devices get: a title, a text (plain or Markdown, never HTML),
//!   a link, files, any combination that is not empty, within the same limit as an item (1 MiB for
//!   the title, the text and the link together: no limit of its own per part). **Hidden content goes
//!   hidden, or not at all**: only to a contact whose Tomi reads it, after a confirmation that names them
//!   and an authentication (`commands.rs`). A contact whose Tomi is older cannot be chosen for it, and
//!   nothing offers to send it unhidden instead. The core checks the same: this is a hint for the screen,
//!   never the only guard;
//! * the expiry of a contact has no "After reading" and means a **suggestion** the contact may or may
//!   not apply: it becomes the keep time handed to the core;
//! * who can be chosen: a suspended link, a contact with no confirmed device and a half-done block are
//!   shown disabled with the reason; a chosen contact that went away in the meantime is back to "My
//!   devices" and the screen says so (nothing is sent to anybody else);
//! * the picker: with no search, "My devices" first (the composer only), the contacts last sent to, the
//!   favourites and everybody by letter; with a search only the letters, which hold the answers (accents
//!   and case ignored, like the list of the contacts).
//!
//! **Not ported from Android and Apple**, on purpose: the row of three chips and its "All" chip (the
//! Windows control is one listbox, as the mock-up draws it), and the two flags that describe a share
//! intent (content flagged as sensitive by the sending app, files left out before the screen saw them):
//! a PC has neither, and the composer lists every file it refused.
//!
//! The names are content (AGENTS.md, golden rule 3): nothing here logs or keeps one, and the `Debug` of
//! every type that holds one is redacted. **No safety code, no device and no key** is in any of these
//! types: the popover may choose a recipient and shows nothing else of a contact.

use serde::{Deserialize, Serialize};

use crate::contact_view::{
    self, filter_contacts_keyed, group_keyed_by_letter, initial_of, ContactFilter,
};
use crate::contacts::{Contact, ContactFailure, ContactLinkState};
use crate::expiry::{self, ExpiryChoice};

/// Whether a contact can be chosen right now, and why not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ContactAvailability {
    Ready,
    Blocked,
    Suspended,
    NotReady,
    /// The content is hidden and the contact's Tomi does not read hidden content yet.
    NoHidden,
}

/// Whether `contact` can be chosen, whatever the content is.
pub fn availability(contact: &Contact) -> ContactAvailability {
    if contact.blocked {
        ContactAvailability::Blocked
    } else if contact.state == ContactLinkState::Suspended {
        ContactAvailability::Suspended
    } else if !contact.can_send {
        ContactAvailability::NotReady
    } else {
        ContactAvailability::Ready
    }
}

/// [`availability`] for a content that is `hidden` or not: what the picker shows.
pub fn availability_for(contact: &Contact, hidden: bool) -> ContactAvailability {
    match availability(contact) {
        ContactAvailability::Ready if hidden && !contact.can_send_hidden => {
            ContactAvailability::NoHidden
        }
        other => other,
    }
}

/// Whether `contact` can be chosen as the recipient right now, by the rules of the picker: the relay
/// offers contacts (`offered`, what the picker reads) and the link works ([`availability`] is
/// [`ContactAvailability::Ready`]). The draft decides the rest ([`availability_for`]). The "Send" button
/// of a contact's page is shown only when this is true.
pub fn can_choose(contact: &Contact, offered: bool) -> bool {
    offered && availability(contact) == ContactAvailability::Ready
}

/// Who a send goes to. [`Recipient::Contact`] holds the space id of the contact (an identifier, never a
/// name).
#[derive(Clone, PartialEq, Eq)]
pub enum Recipient {
    MyDevices,
    Contact(String),
}

impl Recipient {
    /// `None` is the person's own devices.
    pub fn of(peer: Option<&str>) -> Self {
        peer.map_or(Self::MyDevices, |p| Self::Contact(p.to_owned()))
    }

    pub fn is_contact(&self) -> bool {
        matches!(self, Self::Contact(_))
    }
}

impl std::fmt::Debug for Recipient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MyDevices => f.write_str("Recipient::MyDevices"),
            Self::Contact(_) => f.write_str("Recipient::Contact(<redacted>)"),
        }
    }
}

/// `recipient` as it can still be used: a contact that is gone, blocked, suspended or that cannot
/// receive any more is [`Recipient::MyDevices`] (the caller tells the person); the others stay, the one
/// whose Tomi cannot read a content that became hidden included ([`RecipientHint::HiddenNotSupported`]).
pub fn resolve(recipient: &Recipient, contacts: &[Contact]) -> Recipient {
    let Recipient::Contact(peer) = recipient else {
        return recipient.clone();
    };
    match contacts.iter().find(|c| &c.peer_space_id == peer) {
        Some(c) if availability(c) == ContactAvailability::Ready => recipient.clone(),
        _ => Recipient::MyDevices,
    }
}

/// Why nothing can be sent to `peer` now, for a content that is `hidden` or not; `None` when it can.
pub fn refusal(contacts: &[Contact], peer: &str, hidden: bool) -> Option<ContactFailure> {
    let Some(c) = contacts.iter().find(|c| c.peer_space_id == peer) else {
        return Some(ContactFailure::ContactNotFound);
    };
    match availability_for(c, hidden) {
        ContactAvailability::Ready => None,
        ContactAvailability::Blocked => Some(ContactFailure::ContactBlocked),
        ContactAvailability::Suspended => Some(ContactFailure::Suspended),
        ContactAvailability::NotReady => Some(ContactFailure::NoConfirmedRecipient),
        ContactAvailability::NoHidden => Some(ContactFailure::HiddenNotSupported),
    }
}

/// What the line under the "Recipient" control says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum RecipientHint {
    None,
    /// A contact is chosen: the contact accepts first, and the transfer can be withdrawn until they
    /// answer.
    Approval,
    /// The content is hidden and the contact chosen has a Tomi that cannot read it: nothing is sent.
    HiddenNotSupported,
}

/// What the rest of the form does for the chosen recipient.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipientRules {
    /// The draft can be sent as it is to this recipient.
    pub can_send: bool,
    pub hint: RecipientHint,
    /// The expiry choices, in order. For a contact: no "After reading".
    pub expiry_options: Vec<ExpiryChoice>,
    /// The expiry is a suggestion the contact may or may not apply.
    pub expiry_is_suggestion: bool,
}

/// What the form holds, as far as the recipient cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormShape {
    /// A title, a text or a link: anything that is not a file.
    pub has_text: bool,
    /// An attachment.
    pub has_files: bool,
    /// The "Hide content" switch.
    pub secret: bool,
}

/// The rules for `recipient`; `receives_hidden`: the contact chosen can be sent hidden content
/// ([`Contact::can_send_hidden`]; it means nothing for the person's own devices).
pub fn rules(recipient: &Recipient, receives_hidden: bool, form: FormShape) -> RecipientRules {
    let FormShape {
        has_text,
        has_files,
        secret,
    } = form;
    match recipient {
        Recipient::MyDevices => RecipientRules {
            can_send: true,
            hint: RecipientHint::None,
            expiry_options: expiry::options_for(secret, has_files),
            expiry_is_suggestion: false,
        },
        Recipient::Contact(_) => {
            let hint = if secret && !receives_hidden {
                RecipientHint::HiddenNotSupported
            } else {
                RecipientHint::Approval
            };
            RecipientRules {
                // Something to send: a title, a text, a link or a file.
                can_send: hint == RecipientHint::Approval && (has_text || has_files),
                hint,
                expiry_options: expiry::options_for_contact(),
                expiry_is_suggestion: true,
            }
        }
    }
}

/// The suggestion for the core: seconds, `None` for "Never" and for the person's own devices.
pub fn keep_secs(recipient: &Recipient, choice: ExpiryChoice) -> Option<u64> {
    if recipient.is_contact() {
        expiry::keep_secs(choice)
    } else {
        None
    }
}

/// The contact the composer shows as chosen.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChosenContact {
    pub peer_space_id: String,
    pub petname: String,
}

impl std::fmt::Debug for ChosenContact {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ChosenContact(<redacted>)")
    }
}

/// What the composer reads for its "Recipient" control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipientState {
    /// The control is only there when there is somebody to choose: with no contact (or contacts not
    /// offered) every screen is as it was.
    pub show_section: bool,
    /// The contact chosen, still able to receive; `None` is the person's own devices.
    pub chosen: Option<ChosenContact>,
    /// The person had chosen a contact who cannot receive any more: the recipient is back to "My
    /// devices", and the screen says so.
    pub gone: bool,
    pub rules: RecipientRules,
}

/// The state of the control for the contacts the core lists (none while the relay does not offer
/// contacts), the contact the person chose and what the form holds.
pub fn state(contacts: &[Contact], peer: Option<&str>, form: FormShape) -> RecipientState {
    let wanted = Recipient::of(peer);
    let resolved = resolve(&wanted, contacts);
    let contact = match &resolved {
        Recipient::Contact(p) => contacts.iter().find(|c| &c.peer_space_id == p),
        Recipient::MyDevices => None,
    };
    RecipientState {
        show_section: !contacts.is_empty(),
        gone: wanted != resolved,
        rules: rules(&resolved, contact.is_some_and(|c| c.can_send_hidden), form),
        chosen: contact.map(|c| ChosenContact {
            peer_space_id: c.peer_space_id.clone(),
            petname: c.petname.clone(),
        }),
    }
}

// ---------------------------------------------------------------- the picker

/// A contact in the picker. No code, no device, no key.
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickerContact {
    pub peer_space_id: String,
    pub petname: String,
    pub initial: String,
    pub favourite: bool,
    pub availability: ContactAvailability,
}

impl PickerContact {
    fn of(c: &Contact, hidden: bool) -> Self {
        Self {
            peer_space_id: c.peer_space_id.clone(),
            petname: c.petname.clone(),
            initial: initial_of(&c.petname),
            favourite: c.favourite,
            availability: availability_for(c, hidden),
        }
    }
}

impl std::fmt::Debug for PickerContact {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PickerContact")
            .field("availability", &self.availability)
            .finish_non_exhaustive()
    }
}

/// The part of the picker a row belongs to (a contact can be in Recent, Favourites and its letter).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PickerPart {
    Recent,
    Favourite,
    Contact,
}

impl PickerPart {
    fn name(self) -> &'static str {
        match self {
            Self::Recent => "recent",
            Self::Favourite => "favourite",
            Self::Contact => "contact",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PickerKind {
    /// The "My devices" row, first when the picker offers it.
    MyDevices,
    RecentHeader,
    FavouritesHeader,
    /// The title of the alphabetical part, with the number of contacts.
    AllHeader {
        count: usize,
    },
    Letter {
        letter: String,
    },
    Row {
        part: PickerPart,
        contact: PickerContact,
    },
}

/// One line of the picker. `key` is unique in the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickerEntry {
    pub key: String,
    #[serde(flatten)]
    pub kind: PickerKind,
}

impl PickerEntry {
    fn new(key: impl Into<String>, kind: PickerKind) -> Self {
        Self {
            key: key.into(),
            kind,
        }
    }

    fn row(part: PickerPart, c: &Contact, hidden: bool) -> Self {
        Self::new(
            format!("{}:{}", part.name(), c.peer_space_id),
            PickerKind::Row {
                part,
                contact: PickerContact::of(c, hidden),
            },
        )
    }
}

/// The lines of the picker for a search, and its index rail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickerModel {
    pub entries: Vec<PickerEntry>,
    pub letters: Vec<String>,
    /// The index rail is only worth its width on a long list.
    pub shows_index: bool,
    /// How many contacts match the search (a contact in several parts counts once).
    pub matching: usize,
    /// How many contacts there are, whatever the search says (the placeholder of the search field).
    pub total: usize,
}

impl PickerModel {
    /// Where the header of `letter` stands.
    #[cfg(test)]
    pub fn index_of_letter(&self, letter: &str) -> Option<usize> {
        self.entries
            .iter()
            .position(|e| matches!(&e.kind, PickerKind::Letter { letter: l } if l == letter))
    }
}

/// The lines of the picker for a search (accent and case insensitive, like the list of the contacts).
/// With no search: `my_devices` first when the picker offers it, then the contacts last sent to, the
/// favourites, and everybody by letter. With a search: only the letters, which hold the answers.
/// `hidden`: what is sent is hidden, so a contact who cannot read it is shown disabled.
pub fn picker_model(
    contacts: &[Contact],
    query: &str,
    my_devices: bool,
    hidden: bool,
) -> PickerModel {
    let searching = !query.trim().is_empty();
    let matching = filter_contacts_keyed(contacts, ContactFilter::All, query);
    let sections = group_keyed_by_letter(&matching);
    let mut entries = Vec::new();
    if my_devices && !searching {
        entries.push(PickerEntry::new("my-devices", PickerKind::MyDevices));
    }
    if !searching {
        let recents = contact_view::recents(contacts);
        if !recents.is_empty() {
            entries.push(PickerEntry::new("recent-header", PickerKind::RecentHeader));
            entries.extend(
                recents
                    .into_iter()
                    .map(|c| PickerEntry::row(PickerPart::Recent, c, hidden)),
            );
        }
        let favourites: Vec<&Contact> = matching
            .iter()
            .filter(|(_, c)| c.favourite)
            .map(|(_, c)| *c)
            .collect();
        if !favourites.is_empty() {
            entries.push(PickerEntry::new(
                "favourites-header",
                PickerKind::FavouritesHeader,
            ));
            entries.extend(
                favourites
                    .into_iter()
                    .map(|c| PickerEntry::row(PickerPart::Favourite, c, hidden)),
            );
        }
        if !contacts.is_empty() {
            entries.push(PickerEntry::new(
                "all-header",
                PickerKind::AllHeader {
                    count: contacts.len(),
                },
            ));
        }
    }
    for (letter, members) in &sections {
        entries.push(PickerEntry::new(
            format!("letter:{letter}"),
            PickerKind::Letter {
                letter: letter.clone(),
            },
        ));
        entries.extend(
            members
                .iter()
                .map(|c| PickerEntry::row(PickerPart::Contact, c, hidden)),
        );
    }
    let letters: Vec<String> = sections.into_iter().map(|(l, _)| l).collect();
    PickerModel {
        shows_index: letters.len() >= contact_view::INDEX_MIN_SECTIONS,
        matching: matching.len(),
        total: contacts.len(),
        entries,
        letters,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contacts::{ContactDevice, SafetyCode, VerificationLevel};

    const SECS: i64 = 1_000;

    fn peer(n: u32) -> String {
        format!("00000000-0000-4000-8000-00000000000{n}")
    }

    fn contact(
        n: u32,
        name: &str,
        used: Option<i64>,
        favourite: bool,
        state: ContactLinkState,
    ) -> Contact {
        Contact {
            peer_space_id: peer(n),
            petname: name.into(),
            presented_name: name.into(),
            state,
            level: Some(VerificationLevel::InPerson),
            favourite,
            blocked: false,
            last_used: used.map(|s| s * SECS),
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

    fn plain(n: u32, name: &str) -> Contact {
        contact(n, name, None, false, ContactLinkState::Active)
    }

    fn lea() -> Recipient {
        Recipient::Contact(peer(1))
    }

    fn form(has_text: bool, has_files: bool, secret: bool) -> FormShape {
        FormShape {
            has_text,
            has_files,
            secret,
        }
    }

    // ---- the rules of the form ----

    #[test]
    fn my_devices_is_the_default_and_sends_everything() {
        assert_eq!(Recipient::of(None), Recipient::MyDevices);
        let r = rules(&Recipient::MyDevices, false, form(true, false, false));
        assert!(r.can_send);
        assert_eq!(r.hint, RecipientHint::None);
        assert!(!r.expiry_is_suggestion);
    }

    #[test]
    fn a_contact_gets_a_message_files_or_both() {
        for (has_text, has_files) in [(false, true), (true, true), (true, false)] {
            let r = rules(&lea(), true, form(has_text, has_files, false));
            assert!(r.can_send, "text {has_text}, files {has_files}");
            assert_eq!(r.hint, RecipientHint::Approval);
        }
    }

    #[test]
    fn an_empty_draft_does_not_go_to_a_contact() {
        let r = rules(&lea(), true, form(false, false, false));
        assert!(!r.can_send);
        // The line still says how it works.
        assert_eq!(r.hint, RecipientHint::Approval);
    }

    #[test]
    fn hidden_content_goes_only_to_a_contact_who_can_read_it() {
        for (has_text, has_files) in [(false, true), (true, true), (true, false)] {
            let r = rules(&lea(), true, form(has_text, has_files, true));
            assert!(r.can_send, "text {has_text}, files {has_files}");
            assert_eq!(r.hint, RecipientHint::Approval);
            let old = rules(&lea(), false, form(has_text, has_files, true));
            assert!(!old.can_send);
            assert_eq!(old.hint, RecipientHint::HiddenNotSupported);
        }
        // Empty, hidden or not, nothing goes.
        assert!(!rules(&lea(), true, form(false, false, true)).can_send);
        // Never "After reading", hidden or not.
        assert!(!rules(&lea(), true, form(true, false, true))
            .expiry_options
            .contains(&ExpiryChoice::AfterFirstRead));
        // Content that is not hidden does not need it.
        assert!(rules(&lea(), false, form(true, false, false)).can_send);
        // The person's own devices still get it, and say nothing.
        let mine = rules(&Recipient::MyDevices, false, form(true, false, true));
        assert!(mine.can_send);
        assert_eq!(mine.hint, RecipientHint::None);
    }

    #[test]
    fn a_contact_who_cannot_read_hidden_content_is_disabled_for_it_and_stays_chosen() {
        let old = Contact {
            can_send_hidden: false,
            ..plain(1, "Léa")
        };
        assert_eq!(availability_for(&old, false), ContactAvailability::Ready);
        assert_eq!(availability_for(&old, true), ContactAvailability::NoHidden);
        assert_eq!(
            availability_for(&plain(1, "Léa"), true),
            ContactAvailability::Ready
        );
        // The other reasons come first.
        let blocked = Contact {
            blocked: true,
            ..old.clone()
        };
        assert_eq!(
            availability_for(&blocked, true),
            ContactAvailability::Blocked
        );
        // What a send answers.
        let all = std::slice::from_ref(&old);
        assert_eq!(refusal(all, &peer(1), false), None);
        assert_eq!(
            refusal(all, &peer(1), true),
            Some(ContactFailure::HiddenNotSupported)
        );
        assert_eq!(
            refusal(all, &peer(9), true),
            Some(ContactFailure::ContactNotFound)
        );
        assert_eq!(
            refusal(&[blocked], &peer(1), true),
            Some(ContactFailure::ContactBlocked)
        );
        // What the picker says, by the content.
        for (hidden, expected) in [
            (false, ContactAvailability::Ready),
            (true, ContactAvailability::NoHidden),
        ] {
            let model = picker_model(std::slice::from_ref(&old), "", false, hidden);
            assert!(model.entries.iter().any(|e| matches!(
                &e.kind,
                PickerKind::Row { contact, .. } if contact.availability == expected
            )));
        }
        // Content that becomes hidden under a chosen contact does not change the recipient behind the
        // person's back: the screen says why nothing goes.
        let s = state(
            std::slice::from_ref(&old),
            Some(&peer(1)),
            form(true, false, true),
        );
        assert!(!s.gone && s.chosen.is_some() && !s.rules.can_send);
        assert_eq!(s.rules.hint, RecipientHint::HiddenNotSupported);
        let s = state(&[plain(1, "Léa")], Some(&peer(1)), form(true, false, true));
        assert!(s.rules.can_send);
    }

    #[test]
    fn the_expiry_choices_of_a_contact_drop_after_reading_and_mean_a_suggestion() {
        use ExpiryChoice::*;
        let r = rules(&lea(), true, form(false, true, false));
        assert_eq!(r.expiry_options, vec![Never, Hour1, Day1, Day7, Day30]);
        assert!(!r.expiry_options.contains(&AfterFirstRead));
        assert!(r.expiry_is_suggestion);
        // For the person's own devices the options are the ones of always.
        assert_eq!(
            rules(&Recipient::MyDevices, false, form(true, false, true)).expiry_options,
            expiry::options_for(true, false)
        );
    }

    #[test]
    fn the_keep_time_is_only_for_a_contact() {
        assert_eq!(keep_secs(&Recipient::MyDevices, ExpiryChoice::Day7), None);
        assert_eq!(keep_secs(&lea(), ExpiryChoice::Day7), Some(7 * 86_400));
        assert_eq!(keep_secs(&lea(), ExpiryChoice::Never), None);
        assert_eq!(keep_secs(&lea(), ExpiryChoice::AfterFirstRead), None);
    }

    // ---- who can be chosen ----

    #[test]
    fn a_suspended_link_a_contact_with_no_confirmed_device_and_a_blocked_one_cannot_be_chosen() {
        assert_eq!(availability(&plain(1, "Léa")), ContactAvailability::Ready);
        assert_eq!(
            availability(&contact(1, "Léa", None, false, ContactLinkState::Suspended)),
            ContactAvailability::Suspended
        );
        assert_eq!(
            availability(&Contact {
                can_send: false,
                ..plain(1, "Léa")
            }),
            ContactAvailability::NotReady
        );
        assert_eq!(
            availability(&Contact {
                blocked: true,
                ..plain(1, "Léa")
            }),
            ContactAvailability::Blocked
        );
    }

    #[test]
    fn a_contact_can_be_chosen_only_while_the_relay_offers_contacts_and_its_link_works() {
        assert!(can_choose(&plain(1, "Léa"), true));
        assert!(!can_choose(&plain(1, "Léa"), false), "contacts not offered");
        assert!(!can_choose(
            &contact(1, "Léa", None, false, ContactLinkState::Suspended),
            true
        ));
        assert!(!can_choose(
            &Contact {
                can_send: false,
                ..plain(1, "Léa")
            },
            true
        ));
        assert!(!can_choose(
            &Contact {
                blocked: true,
                ..plain(1, "Léa")
            },
            true
        ));
    }

    #[test]
    fn a_chosen_contact_that_is_gone_or_cannot_receive_any_more_is_back_to_my_devices() {
        let contacts = vec![
            plain(1, "Léa"),
            contact(2, "Marc", None, false, ContactLinkState::Suspended),
        ];
        assert_eq!(
            resolve(&Recipient::MyDevices, &contacts),
            Recipient::MyDevices
        );
        assert_eq!(resolve(&lea(), &contacts), lea());
        assert_eq!(
            resolve(&Recipient::Contact(peer(2)), &contacts),
            Recipient::MyDevices
        );
        assert_eq!(
            resolve(&Recipient::Contact(peer(9)), &contacts),
            Recipient::MyDevices
        );
    }

    #[test]
    fn the_state_follows_a_rename_and_says_when_the_contact_is_gone() {
        let shape = form(false, true, false);
        let renamed = state(&[plain(1, "Léa M.")], Some(&peer(1)), shape);
        assert!(renamed.show_section);
        assert!(!renamed.gone);
        assert_eq!(renamed.chosen.as_ref().unwrap().petname, "Léa M.");
        assert!(renamed.rules.can_send);

        let gone = state(&[plain(2, "Marc")], Some(&peer(1)), shape);
        assert!(gone.gone);
        assert!(gone.chosen.is_none());
        // Back on the person's own devices: nothing is blocked.
        assert_eq!(gone.rules.hint, RecipientHint::None);

        let none = state(&[plain(2, "Marc")], None, shape);
        assert!(!none.gone);
        assert!(none.chosen.is_none());
    }

    #[test]
    fn the_section_is_hidden_with_no_contact() {
        assert!(!state(&[], None, form(true, false, false)).show_section);
        assert!(state(&[plain(1, "Léa")], None, form(true, false, false)).show_section);
        // A contact chosen before the contacts went away is not kept.
        assert!(state(&[], Some(&peer(1)), form(false, true, false)).gone);
    }

    #[test]
    fn nothing_here_prints_a_name() {
        assert!(!format!("{:?}", lea()).contains("0001"));
        let s = state(&[plain(1, "Léa")], Some(&peer(1)), form(false, true, false));
        assert!(!format!("{s:?}").contains("Léa"));
        let model = picker_model(&[plain(1, "Léa")], "", true, false);
        assert!(!format!("{model:?}").contains("Léa"));
    }

    // ---- the picker ----

    fn shape(model: &PickerModel) -> Vec<String> {
        model
            .entries
            .iter()
            .map(|e| match &e.kind {
                PickerKind::MyDevices => "devices".to_owned(),
                PickerKind::RecentHeader => "recent".to_owned(),
                PickerKind::FavouritesHeader => "favourites".to_owned(),
                PickerKind::AllHeader { count } => format!("all:{count}"),
                PickerKind::Letter { letter } => format!("letter:{letter}"),
                PickerKind::Row { contact, .. } => format!("row:{}", contact.petname),
            })
            .collect()
    }

    #[test]
    fn the_picker_lists_my_devices_the_recents_the_favourites_then_everybody_by_letter() {
        let all = vec![
            contact(1, "Alice", Some(5), false, ContactLinkState::Active),
            contact(2, "Bruno", None, true, ContactLinkState::Active),
            plain(3, "Camille"),
        ];
        let model = picker_model(&all, "", true, false);
        assert_eq!(
            shape(&model),
            [
                "devices",
                "recent",
                "row:Alice",
                "favourites",
                "row:Bruno",
                "all:3",
                "letter:A",
                "row:Alice",
                "letter:B",
                "row:Bruno",
                "letter:C",
                "row:Camille",
            ]
        );
        assert_eq!(model.letters, ["A", "B", "C"]);
        assert_eq!(model.total, 3);
        // Every line has a key of its own, a contact in three parts included.
        let mut keys: Vec<&str> = model.entries.iter().map(|e| e.key.as_str()).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), model.entries.len());
    }

    #[test]
    fn the_recents_are_the_last_three_sent_to_most_recent_first() {
        let all = vec![
            contact(1, "Adrien", Some(10), false, ContactLinkState::Active),
            contact(2, "Bruno", Some(40), false, ContactLinkState::Active),
            contact(3, "Camille", Some(30), false, ContactLinkState::Active),
            contact(4, "Dina", Some(20), false, ContactLinkState::Active),
        ];
        let model = picker_model(&all, "", false, false);
        let recents: Vec<String> = shape(&model)
            .into_iter()
            .skip(1)
            .take_while(|s| s.starts_with("row:"))
            .collect();
        assert_eq!(recents, ["row:Bruno", "row:Camille", "row:Dina"]);
    }

    #[test]
    fn the_picker_of_an_item_has_no_my_devices_row() {
        let model = picker_model(&[plain(1, "Alice")], "", false, false);
        assert!(model
            .entries
            .iter()
            .all(|e| e.kind != PickerKind::MyDevices));
    }

    #[test]
    fn the_search_ignores_accents_and_case_and_shows_only_the_answers() {
        let all = vec![
            contact(1, "Élodie", Some(3), false, ContactLinkState::Active),
            plain(2, "Bruno"),
            plain(3, "Elodie Martin"),
        ];
        let model = picker_model(&all, "elo", true, false);
        let rows: Vec<String> = shape(&model)
            .into_iter()
            .filter(|s| s.starts_with("row:"))
            .collect();
        assert_eq!(rows, ["row:Élodie", "row:Elodie Martin"]);
        // A search wants the answer, not a second copy of it: no my devices, no recents, no favourites.
        assert!(model.entries.iter().all(|e| !matches!(
            e.kind,
            PickerKind::MyDevices | PickerKind::RecentHeader | PickerKind::FavouritesHeader
        )));
        assert_eq!(model.matching, 2);
        assert_eq!(model.total, 3);
        assert!(picker_model(&all, "zzz", true, false).entries.is_empty());
        // A blank search is no search.
        assert_eq!(
            picker_model(&all, "  ", true, false),
            picker_model(&all, "", true, false)
        );
    }

    #[test]
    fn the_index_rail_appears_on_a_long_list_and_finds_a_letter() {
        let all: Vec<Contact> = ('A'..='G')
            .zip(1u32..)
            .map(|(l, n)| plain(n, &format!("{l}-name")))
            .collect();
        let model = picker_model(&all, "", false, false);
        assert!(model.shows_index);
        let at = model.index_of_letter("D").unwrap();
        assert_eq!(
            model.entries[at].kind,
            PickerKind::Letter { letter: "D".into() }
        );
        assert_eq!(model.index_of_letter("Z"), None);
        assert!(!picker_model(&all[..2], "", false, false).shows_index);
    }

    #[test]
    fn a_contact_who_cannot_receive_is_in_the_picker_with_its_reason() {
        let all = vec![
            plain(1, "Alice"),
            contact(2, "Bruno", None, false, ContactLinkState::Suspended),
            Contact {
                blocked: true,
                ..plain(3, "Camille")
            },
            Contact {
                can_send: false,
                ..plain(4, "Dina")
            },
        ];
        let model = picker_model(&all, "", false, false);
        let reasons: Vec<ContactAvailability> = model
            .entries
            .iter()
            .filter_map(|e| match &e.kind {
                PickerKind::Row { contact, .. } => Some(contact.availability),
                _ => None,
            })
            .collect();
        assert_eq!(
            reasons,
            [
                ContactAvailability::Ready,
                ContactAvailability::Suspended,
                ContactAvailability::Blocked,
                ContactAvailability::NotReady
            ]
        );
    }

    #[test]
    fn the_commands_of_the_control_are_registered_written_and_called_by_the_page() {
        let lib = include_str!("lib.rs");
        let commands = include_str!("commands.rs");
        let api = include_str!("../../src/lib/api.ts");
        for name in ["recipient_state", "recipient_picker", "send_to_contact"] {
            assert!(
                lib.contains(&format!("commands::{name},")),
                "{name} is not registered"
            );
            let from = commands
                .find(&format!("pub async fn {name}("))
                .unwrap_or_else(|| panic!("{name} is not written"));
            let rest = &commands[from + 1..];
            let body = &rest[..rest.find("#[tauri::command]").unwrap_or(rest.len())];
            // The popover composes and may choose a recipient: it is not the big window only, and nothing
            // here reads a code.
            assert!(!body.contains("history_only"), "{name} refuses the popover");
            assert!(!body.contains("safety_code"), "{name} reads a safety code");
            assert!(
                api.contains(&format!("\"{name}\"")),
                "{name} is not called by api.ts"
            );
        }
    }

    #[test]
    fn the_shape_that_reaches_the_window_has_a_kind_and_a_key() {
        let model = picker_model(&[plain(1, "Alice")], "", true, false);
        let json = serde_json::to_value(&model).unwrap();
        let first = &json["entries"][0];
        assert_eq!(first["kind"], "myDevices");
        assert_eq!(first["key"], "my-devices");
        let row = json["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["kind"] == "row")
            .unwrap();
        assert_eq!(row["part"], "contact");
        assert_eq!(row["contact"]["availability"], "ready");
        // No code, no device in a contact of the picker.
        assert!(row["contact"].get("safetyCode").is_none());
        assert!(row["contact"].get("devices").is_none());
    }
}
