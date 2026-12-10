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
//!   a link, files, any combination that is not empty, within the limits of a contact (title 512, text
//!   10 240, link 2 048 UTF-8 bytes: over them the send is blocked and the screen says to shorten the
//!   message or send it as a file). **Hidden content never goes to a contact** (no contact can be chosen
//!   while the content is hidden, and the switch is off while one is chosen). The core refuses both too
//!   (`secret_not_allowed`, `offer_too_large`): this is a hint for the screen, never the only guard;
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

use crate::contact_view::{self, filter_contacts, group_by_letter, initial_of, ContactFilter};
use crate::contacts::{
    Contact, ContactLinkState, MESSAGE_TEXT_MAX_BYTES, MESSAGE_TITLE_MAX_BYTES,
    MESSAGE_URL_MAX_BYTES,
};
use crate::expiry::{self, ExpiryChoice};

/// Whether a contact can be chosen right now, and why not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ContactAvailability {
    Ready,
    Blocked,
    Suspended,
    NotReady,
}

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
/// receive any more is [`Recipient::MyDevices`] (the caller tells the person); the others stay.
pub fn resolve(recipient: &Recipient, contacts: &[Contact]) -> Recipient {
    let Recipient::Contact(peer) = recipient else {
        return recipient.clone();
    };
    match contacts.iter().find(|c| &c.peer_space_id == peer) {
        Some(c) if availability(c) == ContactAvailability::Ready => recipient.clone(),
        _ => Recipient::MyDevices,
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
    /// A contact is chosen but the title, the text or the link is over the limits of a contact: the
    /// message cannot go as it is (shorten it, or send it as a file).
    TooLong,
    /// The content is hidden: it never goes to a contact, so none can be chosen.
    HiddenContent,
}

/// What the rest of the form does for the chosen recipient.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecipientRules {
    /// The draft can be sent as it is to this recipient.
    pub can_send: bool,
    pub hint: RecipientHint,
    /// A contact can be chosen. False while the content is hidden.
    pub contacts_enabled: bool,
    /// The "Hide content" switch can be turned on. False while a contact is chosen.
    pub secret_switch_enabled: bool,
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
    /// The sizes of the title, the text and the link as they would be sent, in UTF-8 bytes (the
    /// limits of a contact are in bytes).
    #[serde(default)]
    pub title_bytes: usize,
    #[serde(default)]
    pub text_bytes: usize,
    #[serde(default)]
    pub url_bytes: usize,
}

impl FormShape {
    /// The title, the text or the link is over the limits of a contact.
    pub fn too_long(&self) -> bool {
        self.title_bytes > MESSAGE_TITLE_MAX_BYTES
            || self.text_bytes > MESSAGE_TEXT_MAX_BYTES
            || self.url_bytes > MESSAGE_URL_MAX_BYTES
    }
}

pub fn rules(recipient: &Recipient, form: FormShape) -> RecipientRules {
    let FormShape {
        has_text,
        has_files,
        secret,
        ..
    } = form;
    match recipient {
        Recipient::MyDevices => RecipientRules {
            can_send: true,
            hint: if secret {
                RecipientHint::HiddenContent
            } else {
                RecipientHint::None
            },
            contacts_enabled: !secret,
            secret_switch_enabled: true,
            expiry_options: expiry::options_for(secret, has_files),
            expiry_is_suggestion: false,
        },
        Recipient::Contact(_) => {
            let hint = if secret {
                RecipientHint::HiddenContent
            } else if form.too_long() {
                RecipientHint::TooLong
            } else {
                RecipientHint::Approval
            };
            RecipientRules {
                // Something to send: a title, a text, a link or a file.
                can_send: hint == RecipientHint::Approval && (has_text || has_files),
                hint,
                contacts_enabled: !secret,
                secret_switch_enabled: false,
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
    let chosen = match &resolved {
        Recipient::Contact(p) => {
            contacts
                .iter()
                .find(|c| &c.peer_space_id == p)
                .map(|c| ChosenContact {
                    peer_space_id: c.peer_space_id.clone(),
                    petname: c.petname.clone(),
                })
        }
        Recipient::MyDevices => None,
    };
    RecipientState {
        show_section: !contacts.is_empty(),
        gone: wanted != resolved,
        rules: rules(&resolved, form),
        chosen,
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
    fn of(c: &Contact) -> Self {
        Self {
            peer_space_id: c.peer_space_id.clone(),
            petname: c.petname.clone(),
            initial: initial_of(&c.petname),
            favourite: c.favourite,
            availability: availability(c),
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

    fn row(part: PickerPart, c: &Contact) -> Self {
        Self::new(
            format!("{}:{}", part.name(), c.peer_space_id),
            PickerKind::Row {
                part,
                contact: PickerContact::of(c),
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
pub fn picker_model(contacts: &[Contact], query: &str, my_devices: bool) -> PickerModel {
    let searching = !query.trim().is_empty();
    let matching = filter_contacts(contacts, ContactFilter::All, query);
    let sections = group_by_letter(&matching);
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
                    .map(|c| PickerEntry::row(PickerPart::Recent, c)),
            );
        }
        let favourites = filter_contacts(contacts, ContactFilter::Favourites, "");
        if !favourites.is_empty() {
            entries.push(PickerEntry::new(
                "favourites-header",
                PickerKind::FavouritesHeader,
            ));
            entries.extend(
                favourites
                    .into_iter()
                    .map(|c| PickerEntry::row(PickerPart::Favourite, c)),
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
                .map(|c| PickerEntry::row(PickerPart::Contact, c)),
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
            title_bytes: 0,
            text_bytes: 0,
            url_bytes: 0,
        }
    }

    // ---- the rules of the form ----

    #[test]
    fn my_devices_is_the_default_and_sends_everything() {
        assert_eq!(Recipient::of(None), Recipient::MyDevices);
        let r = rules(&Recipient::MyDevices, form(true, false, false));
        assert!(r.can_send);
        assert_eq!(r.hint, RecipientHint::None);
        assert!(r.secret_switch_enabled);
        assert!(!r.expiry_is_suggestion);
    }

    #[test]
    fn a_contact_gets_a_message_files_or_both() {
        for (has_text, has_files) in [(false, true), (true, true), (true, false)] {
            let r = rules(&lea(), form(has_text, has_files, false));
            assert!(r.can_send, "text {has_text}, files {has_files}");
            assert_eq!(r.hint, RecipientHint::Approval);
        }
    }

    #[test]
    fn an_empty_draft_does_not_go_to_a_contact() {
        let r = rules(&lea(), form(false, false, false));
        assert!(!r.can_send);
        // The line still says how it works.
        assert_eq!(r.hint, RecipientHint::Approval);
    }

    #[test]
    fn a_message_over_the_limits_of_a_contact_blocks_the_send_and_says_so() {
        let at = |title_bytes, text_bytes, url_bytes| FormShape {
            title_bytes,
            text_bytes,
            url_bytes,
            ..form(true, true, false)
        };
        // At the limits: it goes.
        let r = rules(&lea(), at(512, 10_240, 2_048));
        assert!(r.can_send);
        assert_eq!(r.hint, RecipientHint::Approval);
        // One byte over any of them: it does not, and the screen says why.
        for shape in [at(513, 0, 0), at(0, 10_241, 0), at(0, 0, 2_049)] {
            let r = rules(&lea(), shape);
            assert!(!r.can_send, "{shape:?}");
            assert_eq!(r.hint, RecipientHint::TooLong);
        }
        // The person's own devices have no such limit here.
        let mine = rules(&Recipient::MyDevices, at(0, 10_241, 0));
        assert!(mine.can_send);
        assert_eq!(mine.hint, RecipientHint::None);
        // Hidden content is said first: no contact can be chosen anyway.
        let hidden = rules(
            &lea(),
            FormShape {
                secret: true,
                ..at(0, 10_241, 0)
            },
        );
        assert_eq!(hidden.hint, RecipientHint::HiddenContent);
    }

    #[test]
    fn hidden_content_never_goes_to_a_contact_whatever_else_is_true() {
        let r = rules(&lea(), form(false, true, true));
        assert!(!r.can_send);
        assert_eq!(r.hint, RecipientHint::HiddenContent);
        // No contact can be chosen while the content is hidden.
        assert!(!r.contacts_enabled);
        // And on the way to a contact the switch is off, so the content cannot become hidden under one.
        assert!(!rules(&lea(), form(false, true, false)).secret_switch_enabled);
    }

    #[test]
    fn while_the_content_is_hidden_the_contacts_are_disabled_and_say_why() {
        let r = rules(&Recipient::MyDevices, form(true, false, true));
        assert!(!r.contacts_enabled);
        assert_eq!(r.hint, RecipientHint::HiddenContent);
        // My devices still sends it.
        assert!(r.can_send);
    }

    #[test]
    fn the_expiry_choices_of_a_contact_drop_after_reading_and_mean_a_suggestion() {
        use ExpiryChoice::*;
        let r = rules(&lea(), form(false, true, false));
        assert_eq!(r.expiry_options, vec![Never, Hour1, Day1, Day7, Day30]);
        assert!(!r.expiry_options.contains(&AfterFirstRead));
        assert!(r.expiry_is_suggestion);
        // For the person's own devices the options are the ones of always.
        assert_eq!(
            rules(&Recipient::MyDevices, form(true, false, true)).expiry_options,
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
        let model = picker_model(&[plain(1, "Léa")], "", true);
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
        let model = picker_model(&all, "", true);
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
        let model = picker_model(&all, "", false);
        let recents: Vec<String> = shape(&model)
            .into_iter()
            .skip(1)
            .take_while(|s| s.starts_with("row:"))
            .collect();
        assert_eq!(recents, ["row:Bruno", "row:Camille", "row:Dina"]);
    }

    #[test]
    fn the_picker_of_an_item_has_no_my_devices_row() {
        let model = picker_model(&[plain(1, "Alice")], "", false);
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
        let model = picker_model(&all, "elo", true);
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
        assert!(picker_model(&all, "zzz", true).entries.is_empty());
        // A blank search is no search.
        assert_eq!(picker_model(&all, "  ", true), picker_model(&all, "", true));
    }

    #[test]
    fn the_index_rail_appears_on_a_long_list_and_finds_a_letter() {
        let all: Vec<Contact> = ('A'..='G')
            .zip(1u32..)
            .map(|(l, n)| plain(n, &format!("{l}-name")))
            .collect();
        let model = picker_model(&all, "", false);
        assert!(model.shows_index);
        let at = model.index_of_letter("D").unwrap();
        assert_eq!(
            model.entries[at].kind,
            PickerKind::Letter { letter: "D".into() }
        );
        assert_eq!(model.index_of_letter("Z"), None);
        assert!(!picker_model(&all[..2], "", false).shows_index);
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
        let model = picker_model(&all, "", false);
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
        let model = picker_model(&[plain(1, "Alice")], "", true);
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
