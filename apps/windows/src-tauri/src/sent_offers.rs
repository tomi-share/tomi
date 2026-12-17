//! The "Sent to contacts" section of the feed: which cards are shown and who each one went to, with no
//! window in them. The webview only draws what [`SentOffersView`] says.
//!
//! This is the Windows copy of the Android `SentOffersLogic` (`apps/android/.../ui/feed/`, reference
//! suite `SentOffersLogicTest.kt`) and of the Apple one. The state, the date, "Withdraw" and "Delete from this
//! device" of a card are the ones of the page of a contact ([`crate::contact_view::OfferCard`]): the same wording, and
//! "Not accepted" for every offer that ended without an answer. Deleting a card is **local to this device**: the
//! relay and the recipient's copy are never touched.
//!
//! The names (of a contact, of a file) are content: nothing here logs one, and the `Debug` of every type
//! that holds one is redacted.

use serde::Serialize;

use crate::contact_view::OfferCard;
use crate::contacts::{Contact, OutgoingOffer};
use crate::view::ItemFilter;

/// A card of the section: the offer, and what this person calls the recipient now (`None` when that
/// contact is not known any more).
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SentOfferRow {
    pub card: OfferCard,
    pub recipient_name: Option<String>,
}

impl std::fmt::Debug for SentOfferRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SentOfferRow")
            .field("card", &self.card)
            .finish_non_exhaustive()
    }
}

/// The cards, newest first as the core lists them: none while the relay does not offer contacts. Each
/// knows its recipient by the name this person gives them now.
pub fn rows(available: bool, offers: &[OutgoingOffer], contacts: &[Contact]) -> Vec<SentOfferRow> {
    if !available {
        return Vec::new();
    }
    let mut names: std::collections::HashMap<&str, &str> =
        std::collections::HashMap::with_capacity(contacts.len());
    for c in contacts {
        names
            .entry(c.peer_space_id.as_str())
            .or_insert(c.petname.as_str());
    }
    let mut sorted: Vec<&OutgoingOffer> = offers.iter().collect();
    sorted.sort_by_key(|o| std::cmp::Reverse(o.created_at));
    sorted
        .into_iter()
        .map(|o| SentOfferRow {
            card: OfferCard::of(o),
            recipient_name: names.get(o.peer_space_id.as_str()).map(|s| (*s).to_owned()),
        })
        .collect()
}

/// Whether this feed filter and search can ever show the "Sent to contacts" section.
pub fn accepts_feed(filter: ItemFilter, query: &str) -> bool {
    filter == ItemFilter::All && query.trim().is_empty()
}

/// Whether the section is on screen: there is a card, and the feed is the whole feed (not filtered, not
/// searched: the cards are not items, and a filter or a search is about items).
#[cfg(test)]
pub fn shows_section(filter: ItemFilter, query: &str, rows: &[SentOfferRow]) -> bool {
    !rows.is_empty() && accepts_feed(filter, query)
}

/// What the feed reads. Empty when the section is not on screen: a name is not sent to a window that
/// does not show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SentOffersView {
    pub rows: Vec<SentOfferRow>,
}

pub fn view(
    available: bool,
    offers: &[OutgoingOffer],
    contacts: &[Contact],
    filter: ItemFilter,
    query: &str,
) -> SentOffersView {
    if !available || !accepts_feed(filter, query) {
        return SentOffersView { rows: Vec::new() };
    }
    SentOffersView {
        rows: rows(available, offers, contacts),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contact_view::{OfferAction, OfferDetail, OfferLabel};
    use crate::contacts::{
        ContactDevice, ContactLinkState, OfferState, SafetyCode, VerificationLevel,
    };

    const PEER_A: &str = "00000000-0000-4000-8000-00000000000a";
    const PEER_B: &str = "99999999-2222-4333-8444-555555555555";
    const BASE: i64 = 1_800_000_000_000;
    const DAY: i64 = 86_400_000;

    fn contact(peer: &str, name: &str) -> Contact {
        Contact {
            peer_space_id: peer.into(),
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

    fn offer(
        id: &str,
        state: OfferState,
        peer: &str,
        created: i64,
        names: &[&str],
    ) -> OutgoingOffer {
        OutgoingOffer {
            offer_id: id.into(),
            peer_space_id: peer.into(),
            state,
            created_at: created,
            changed_at: created,
            expires_at: created + 7 * DAY,
            file_count: names.len() as u32,
            total_bytes: 10 * names.len() as u64,
            names: names.iter().map(|s| (*s).into()).collect(),
            sizes: names.iter().map(|_| 10).collect(),
            message: crate::contacts::OfferMessage::default(),
            has_message: false,
            withdrawable: state == OfferState::Pending,
            dismissable: state != OfferState::Pending && state != OfferState::Uploading,
            hidden: false,
        }
    }

    fn simple(id: &str, state: OfferState) -> OutgoingOffer {
        offer(id, state, PEER_A, BASE, &["devis.pdf"])
    }

    // ---- the rows ----

    #[test]
    fn the_section_is_empty_while_contacts_are_not_offered() {
        assert!(rows(
            false,
            &[simple("1", OfferState::Pending)],
            &[contact(PEER_A, "Léa")]
        )
        .is_empty());
    }

    #[test]
    fn the_cards_are_newest_first_and_know_their_recipient_by_the_name_given_now() {
        let r = rows(
            true,
            &[
                offer("old", OfferState::Accepted, PEER_A, BASE, &["a.pdf"]),
                offer(
                    "new",
                    OfferState::Pending,
                    PEER_B,
                    BASE + 60_000,
                    &["b.pdf"],
                ),
            ],
            &[contact(PEER_A, "Léa"), contact(PEER_B, "Marc")],
        );
        assert_eq!(
            r.iter()
                .map(|x| x.card.offer_id.as_str())
                .collect::<Vec<_>>(),
            ["new", "old"]
        );
        assert_eq!(
            r.iter()
                .map(|x| x.recipient_name.as_deref())
                .collect::<Vec<_>>(),
            [Some("Marc"), Some("Léa")]
        );
    }

    #[test]
    fn a_contact_that_is_not_known_any_more_leaves_the_name_empty() {
        let r = rows(true, &[simple("1", OfferState::NotAccepted)], &[]);
        assert_eq!(r[0].recipient_name, None);
    }

    #[test]
    fn a_row_never_prints_a_name() {
        let r = rows(
            true,
            &[offer(
                "1",
                OfferState::Pending,
                PEER_A,
                BASE,
                &["devis-confidentiel.pdf"],
            )],
            &[contact(PEER_A, "Léa")],
        );
        let printed = format!("{:?}", r[0]);
        assert!(!printed.contains("Léa"));
        assert!(!printed.contains("devis"));
    }

    #[test]
    fn the_section_is_hidden_when_there_is_no_card_and_while_the_feed_is_filtered_or_searched() {
        let r = rows(
            true,
            &[simple("1", OfferState::Pending)],
            &[contact(PEER_A, "Léa")],
        );
        assert!(shows_section(ItemFilter::All, "", &r));
        assert!(!shows_section(ItemFilter::All, "", &[]));
        assert!(!shows_section(ItemFilter::Files, "", &r));
        assert!(!shows_section(ItemFilter::Archives, "", &r));
        assert!(!shows_section(ItemFilter::All, "devis", &r));
        // A blank search is no search.
        assert!(shows_section(ItemFilter::All, "  ", &r));
    }

    #[test]
    fn the_view_holds_no_name_when_the_section_is_not_shown() {
        let offers = [simple("1", OfferState::Pending)];
        let contacts = [contact(PEER_A, "Léa")];
        assert_eq!(
            view(true, &offers, &contacts, ItemFilter::All, "")
                .rows
                .len(),
            1
        );
        assert!(view(true, &offers, &contacts, ItemFilter::Links, "")
            .rows
            .is_empty());
        assert!(view(true, &offers, &contacts, ItemFilter::All, "x")
            .rows
            .is_empty());
        assert!(view(false, &offers, &contacts, ItemFilter::All, "")
            .rows
            .is_empty());
    }

    // ---- what a card says and offers (the cards of the page of a contact) ----

    #[test]
    fn a_waiting_offer_can_be_withdrawn_and_not_cleared() {
        let r = rows(true, &[simple("1", OfferState::Pending)], &[]);
        assert_eq!(r[0].card.label, OfferLabel::Pending);
        assert_eq!(r[0].card.action, OfferAction::Withdraw);
        assert_eq!(r[0].card.detail, OfferDetail::ExpiresIn);
    }

    #[test]
    fn an_offer_that_is_still_going_has_no_button() {
        let r = rows(true, &[simple("1", OfferState::Uploading)], &[]);
        assert_eq!(r[0].card.action, OfferAction::None);
    }

    #[test]
    fn a_finished_offer_can_be_cleared_and_only_when_the_core_says_so() {
        for state in [
            OfferState::Accepted,
            OfferState::NotAccepted,
            OfferState::Failed,
            OfferState::Withdrawn,
        ] {
            let mut o = simple("1", state);
            assert_eq!(
                rows(true, &[o.clone()], &[])[0].card.action,
                OfferAction::Dismiss
            );
            o.dismissable = false;
            assert_eq!(rows(true, &[o], &[])[0].card.action, OfferAction::None);
        }
    }

    #[test]
    fn the_first_name_is_shown_when_this_device_knows_one() {
        let known = rows(true, &[simple("1", OfferState::Pending)], &[]);
        assert_eq!(known[0].card.first_name.as_deref(), Some("devis.pdf"));
        // An offer another device made: only the first name is known, and with none the card says how
        // many files.
        let other = rows(
            true,
            &[offer(
                "1",
                OfferState::Pending,
                PEER_A,
                BASE,
                &["a.pdf", "", ""],
            )],
            &[],
        );
        assert_eq!(other[0].card.first_name.as_deref(), Some("a.pdf"));
        let none = rows(
            true,
            &[offer("1", OfferState::Pending, PEER_A, BASE, &["", ""])],
            &[],
        );
        assert_eq!(none[0].card.first_name, None);
    }
}
