//! The provenance of an item a contact sent (`spec/contacts-v1.md` §7.4): where the files of an
//! accepted offer came from, read back from the payload of the item.
//!
//! [`project`](super::project) writes `provenance` as an additive field of the format-1 payload, kept
//! byte for byte in [`Item::raw_payload`](crate::item::Item::raw_payload). This module reads it again,
//! strictly: anything that is not exactly what [`project`](super::project) writes is "no provenance",
//! never an error and never a half-filled record. It carries no secret: a name the person chose, a
//! space id, a level and a time.

use crate::crypto::{format_uuid, parse_uuid};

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

/// Reads the `provenance` of an item payload (the JSON bytes of [`Item::raw_payload`](crate::item::Item)).
/// `None` for an item without one, with another `kind`, or with a field that is missing or out of
/// range.
pub fn provenance_of(payload: &[u8]) -> Option<ItemProvenance> {
    let value: serde_json::Value = serde_json::from_slice(payload).ok()?;
    let p = value.get("provenance")?.as_object()?;
    if p.get("kind")?.as_str()? != "contact" {
        return None;
    }
    let space = parse_uuid(p.get("space_id")?.as_str()?, "provenance space").ok()?;
    let petname = p.get("name")?.as_str()?;
    if petname.is_empty()
        || petname.len() > PETNAME_MAX_BYTES
        || petname.chars().any(char::is_control)
    {
        return None;
    }
    let level = VerificationLevel::from_provenance(p.get("level")?.as_str()?)?;
    let at_ms = p.get("at")?.as_u64().filter(|t| *t <= JSON_INT_MAX)?;
    Some(ItemProvenance {
        peer_space_id: format_uuid(&space),
        petname: petname.to_owned(),
        level,
        at_ms,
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

    #[test]
    fn debug_never_prints_the_name() {
        let p = provenance_of(&payload(good())).unwrap();
        assert!(!format!("{p:?}").contains("Léa"));
    }
}
