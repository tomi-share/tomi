//! The provenance of an item a contact sent (`spec/contacts-v1.md` §7.4): where the files of an
//! accepted offer came from, read back from the payload of the item.
//!
//! [`project`](super::project) writes `provenance` as an additive field of the format-1 payload, kept
//! byte for byte in [`Item::raw_payload`](crate::item::Item::raw_payload). This module reads it again,
//! strictly: anything that is not exactly what [`project`](super::project) writes is "no provenance",
//! never an error and never a half-filled record. It carries no secret: a name the person chose, a
//! space id, a level and a time.

use crate::crypto::{format_uuid, parse_uuid};
#[cfg(any(feature = "runtime", test))]
use crate::item::{Item, ReadPolicy};

use super::statements::VerificationLevel;
use super::{JSON_INT_MAX, PETNAME_MAX_BYTES};

/// Where an accepted item came from.
#[derive(Clone, PartialEq, Eq)]
pub struct ItemProvenance {
    /// The contact's space (the identifier the contact calls take). The contact may be gone since.
    pub peer_space_id: String,
    /// What this person called the contact **when the item was accepted**: it does not follow a
    /// later rename.
    pub petname: String,
    /// How the link was verified at that time.
    pub level: VerificationLevel,
    /// When the offer was accepted (milliseconds since the Unix epoch).
    pub at_ms: u64,
}

// A name is content (golden rule 3): never in a log.
impl std::fmt::Debug for ItemProvenance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ItemProvenance")
            .field("peer_space_id", &self.peer_space_id)
            .field("level", &self.level)
            .field("at_ms", &self.at_ms)
            .finish_non_exhaustive()
    }
}

/// The provenance of an item already opened, for the feed, hidden or not (a hidden offer makes a hidden
/// item, §7.6, and who it came from is the only thing that tells it from another): `None` for an "after
/// reading" item (an accepted offer is never one) and for one whose payload does not carry the field.
///
/// The payload bytes are searched for the word before they are parsed, so that the feed pays a JSON
/// parse only for the few items that may have one, not for every row.
#[cfg(any(feature = "runtime", test))]
pub(crate) fn provenance_of_item(item: &Item) -> Option<ItemProvenance> {
    if item.read_policy == ReadPolicy::AfterFirstRead {
        return None;
    }
    let raw = item.raw_payload.as_ref()?.as_bytes();
    if !raw
        .windows(PROVENANCE_KEY.len())
        .any(|w| w == PROVENANCE_KEY)
    {
        return None;
    }
    provenance_of(raw)
}

#[cfg(any(feature = "runtime", test))]
const PROVENANCE_KEY: &[u8] = b"provenance";

/// Reads the `provenance` of an item payload (the JSON bytes of [`Item::raw_payload`](crate::item::Item)).
/// `None` for an item without one, with another `kind`, or with a field that is missing or out of
/// range.
pub fn provenance_of(payload: &[u8]) -> Option<ItemProvenance> {
    #[derive(serde::Deserialize)]
    struct Root<'a> {
        #[serde(borrow)]
        provenance: Option<WireProvenance<'a>>,
    }
    #[derive(serde::Deserialize)]
    struct WireProvenance<'a> {
        #[serde(borrow)]
        kind: std::borrow::Cow<'a, str>,
        #[serde(borrow)]
        space_id: std::borrow::Cow<'a, str>,
        #[serde(borrow)]
        name: std::borrow::Cow<'a, str>,
        #[serde(borrow)]
        level: std::borrow::Cow<'a, str>,
        at: u64,
    }
    let root: Root<'_> = serde_json::from_slice(payload).ok()?;
    let p = root.provenance?;
    if p.kind != "contact" {
        return None;
    }
    let space = parse_uuid(&p.space_id, "provenance space").ok()?;
    if p.name.is_empty() || p.name.len() > PETNAME_MAX_BYTES || p.name.chars().any(char::is_control)
    {
        return None;
    }
    let level = VerificationLevel::from_provenance(&p.level)?;
    if p.at > JSON_INT_MAX {
        return None;
    }
    Some(ItemProvenance {
        peer_space_id: format_uuid(&space),
        petname: p.name.into_owned(),
        level,
        at_ms: p.at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SPACE: &str = "11111111-2222-4333-8444-555555555555";

    fn payload(p: serde_json::Value) -> Vec<u8> {
        serde_json::to_vec(&json!({ "id": "x", "provenance": p })).unwrap()
    }

    fn good() -> serde_json::Value {
        json!({"kind": "contact", "space_id": SPACE, "offer_id": "o", "name": "Léa",
               "level": "in_person", "at": 1_793_836_800_000u64})
    }

    #[test]
    fn reads_what_the_projection_writes() {
        let p = provenance_of(&payload(good())).unwrap();
        assert_eq!(p.peer_space_id, SPACE);
        assert_eq!(p.petname, "Léa");
        assert_eq!(p.level, VerificationLevel::InPerson);
        assert_eq!(p.at_ms, 1_793_836_800_000);
        let mut remote = good();
        remote["level"] = json!("remote");
        assert_eq!(
            provenance_of(&payload(remote)).unwrap().level,
            VerificationLevel::Remote
        );
    }

    #[test]
    fn anything_else_is_no_provenance() {
        assert!(provenance_of(b"{\"id\":\"x\"}").is_none());
        assert!(provenance_of(b"not json").is_none());
        for (field, bad) in [
            ("kind", json!("relay")),
            ("space_id", json!("not-a-uuid")),
            ("name", json!("")),
            ("name", json!("a\u{7}b")),
            ("name", json!("é".repeat(200))),
            ("level", json!("trusted")),
            ("at", json!(-1)),
            ("at", json!(1u64 << 53)),
            ("at", json!("soon")),
        ] {
            let mut p = good();
            p[field] = bad.clone();
            assert!(provenance_of(&payload(p)).is_none(), "{field}: {bad}");
        }
        for field in ["kind", "space_id", "name", "level", "at"] {
            let mut p = good();
            p.as_object_mut().unwrap().remove(field);
            assert!(provenance_of(&payload(p)).is_none(), "missing {field}");
        }
    }

    const ITEM_ID: &str = "00000000-0000-4000-8000-000000000001";

    /// An opened item (as the feed holds it) whose payload carries `extra` next to a valid provenance.
    fn item_with(extra: &str) -> Item {
        let json = format!(
            r#"{{"id":"{ITEM_ID}","source_device":"0123456789abcdef0123456789abcdef","created_at":1,
                "text":{{"plain":"hello"}},{extra}
                "provenance":{{"kind":"contact","space_id":"{SPACE}","offer_id":"o","name":"Léa",
                              "level":"in_person","at":1793836800000}}}}"#
        );
        Item::from_json(json.as_bytes(), ITEM_ID).unwrap()
    }

    #[test]
    fn an_opened_item_has_its_provenance_unless_it_is_read_once() {
        // (c) An ordinary item that carries one.
        let p = provenance_of_item(&item_with("")).unwrap();
        assert_eq!(p.petname, "Léa");
        assert_eq!(p.peer_space_id, SPACE);
        // (a) A hidden item too: it came from a hidden offer (§7.6).
        let secret = item_with(r#""secret":true,"#);
        assert!(secret.secret);
        assert_eq!(provenance_of_item(&secret), Some(p));
        // (b) Not an item read once ("after reading"), whatever its payload says.
        let once = item_with(r#""read_policy":"after_first_read","#);
        assert_eq!(once.read_policy, ReadPolicy::AfterFirstRead);
        assert!(provenance_of_item(&once).is_none());
    }

    #[test]
    fn an_opened_item_without_the_field_has_none_even_if_the_word_is_in_its_text() {
        let json = format!(
            r#"{{"id":"{ITEM_ID}","source_device":"0123456789abcdef0123456789abcdef","created_at":1,
                "text":{{"plain":"the word provenance is here"}}}}"#
        );
        let item = Item::from_json(json.as_bytes(), ITEM_ID).unwrap();
        assert!(provenance_of_item(&item).is_none());
        // An item that was not parsed from a payload (no raw bytes) has none either.
        let mut built = item;
        built.raw_payload = None;
        assert!(provenance_of_item(&built).is_none());
    }

    #[test]
    fn debug_never_prints_the_name() {
        let p = provenance_of(&payload(good())).unwrap();
        assert!(!format!("{p:?}").contains("Léa"));
    }
}
