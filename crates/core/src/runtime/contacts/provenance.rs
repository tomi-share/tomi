//! Where an item came from: the provenance an accepted offer leaves in the item (`contacts-v1.md`
//! §7.4), read back for the feed ("from Léa").

use crate::contacts::{provenance_of, ItemProvenance};
use crate::error::{CoreError, Result};
use crate::runtime::engine::Engine;
use crate::runtime::store::ItemStatus;

impl Engine {
    /// The contact an item of the feed came from, if it was made by accepting an offer: `None` for
    /// every other item (and for one this build cannot read). The name is the one the person gave the
    /// contact **when they accepted**, and the contact may have been removed since.
    ///
    /// Opens the sealed item (one decryption): ask for the rows on screen, not for the whole feed.
    /// Needs neither the relay nor the feature: an item accepted earlier keeps its provenance on a
    /// relay that no longer offers contacts. `invalid_input` for an unknown item.
    pub fn item_provenance(&self, item_id: &str) -> Result<Option<ItemProvenance>> {
        let a = self.active()?;
        let row = self
            .store
            .read(|db| db.item(item_id))?
            .ok_or_else(|| CoreError::input("no such item"))?;
        if row.status != ItemStatus::Readable {
            return Ok(None);
        }
        let Some(sealed) = row.sealed.as_ref() else {
            return Ok(None);
        };
        let item = a.lsk.open_item(sealed, item_id)?;
        Ok(item
            .raw_payload
            .as_ref()
            .and_then(|raw| provenance_of(raw.as_bytes())))
    }
}
