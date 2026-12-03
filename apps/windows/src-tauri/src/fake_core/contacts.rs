//! The contacts of the demo mode (`TOMI_DEMO=1`, debug builds): an address book in memory to look at
//! and try the screens without a relay that offers contacts. Nothing is sent anywhere, no exchange can
//! be started (the add flow is not in the demo), and nothing is kept between two runs. Fictitious names
//! only: never put a real one in it.
//!
//! What a screen can do here is what it can do with the real core, for what is local: favourite,
//! rename, confirm a device, remove, block, withdraw and clear an offer.

use std::sync::Mutex;

use async_trait::async_trait;
use tokio::sync::broadcast;

use crate::contacts::{
    Contact, ContactDevice, ContactFailure, ContactLinkState, ContactRequest, ContactsCore,
    ExchangePrompt, ExchangeView, InboxReport, OfferFile, OfferState, OutgoingOffer, Provenance,
    RequestFile, RequestPreview, RequestSender, RequestStatus, SafetyCode, VerificationLevel,
};
use crate::core_api::CoreEvent;
use crate::model::now_ms;

const DAY_MS: i64 = 86_400_000;

fn uuid(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

fn device(fingerprint: &str, capable: bool, confirmed: bool) -> ContactDevice {
    ContactDevice {
        fingerprint: fingerprint.into(),
        capable,
        confirmed,
    }
}

fn contact(n: u32, name: &str, presented: &str) -> Contact {
    Contact {
        peer_space_id: uuid(n),
        petname: name.into(),
        presented_name: presented.into(),
        state: ContactLinkState::Active,
        level: Some(VerificationLevel::InPerson),
        favourite: false,
        blocked: false,
        last_used: None,
        safety_code: SafetyCode::new(format!(
            "{:04} {:04} {:04} {:04} {:04}",
            4821 + n * 7,
            7390 + n * 11,
            1156 + n * 13,
            942 + n * 17,
            6638 + n * 19
        )),
        devices: vec![device(
            &format!("A1B{n:01X} C3D4 E5F6 07{n:02X}"),
            true,
            true,
        )],
        needs_verification: false,
        can_send: true,
    }
}

fn demo_contacts() -> Vec<Contact> {
    let now = now_ms();
    let mut lea = contact(1, "Léa", "Léa Durand");
    lea.favourite = true;
    lea.last_used = Some(now - DAY_MS);
    lea.devices.push(device("F00D BEEF 0102 0304", true, false));
    let mut marc = contact(2, "Marc", "Marc");
    marc.state = ContactLinkState::Suspended;
    marc.last_used = Some(now - 2 * DAY_MS);
    marc.can_send = false;
    let mut camille = contact(3, "Camille Martin", "Camille M.");
    camille.favourite = true;
    camille.level = Some(VerificationLevel::Remote);
    camille.last_used = Some(now - 5 * DAY_MS);
    let mut bastien = contact(6, "Bastien Lopez", "Bastien Lopez");
    bastien.needs_verification = true;
    vec![
        contact(4, "Adrien Roux", "Adrien Roux"),
        contact(5, "Amélie Fournier", "Amélie Fournier"),
        bastien,
        contact(7, "Bérénice Colin", "Bérénice Colin"),
        camille,
        contact(8, "Claire Dubois", "Claire Dubois"),
        contact(9, "Élodie Petit", "Elodie P."),
        lea,
        marc,
        contact(10, "Yann", "Yann"),
        contact(11, "Zoé Bernard", "Zoé Bernard"),
    ]
}

fn offer(
    n: u32,
    peer: u32,
    state: OfferState,
    names: &[&str],
    withdrawable: bool,
    dismissable: bool,
) -> OutgoingOffer {
    let now = now_ms();
    OutgoingOffer {
        offer_id: uuid(100 + n),
        peer_space_id: uuid(peer),
        state,
        created_at: now - n as i64 * 3_600_000,
        changed_at: now - n as i64 * 3_000_000,
        expires_at: now + 6 * DAY_MS,
        file_count: u32::try_from(names.len()).unwrap_or(1),
        total_bytes: 2_300_000 * names.len() as u64,
        names: names.iter().map(|s| (*s).into()).collect(),
        withdrawable,
        dismissable,
    }
}

fn demo_offers() -> Vec<OutgoingOffer> {
    vec![
        offer(
            1,
            1,
            OfferState::Pending,
            &["devis-mars.pdf", "plan-salle.png"],
            true,
            false,
        ),
        offer(
            2,
            1,
            OfferState::Accepted,
            &["facture-2026-114.pdf"],
            false,
            true,
        ),
        offer(3, 1, OfferState::NotAccepted, &["photos.zip"], false, true),
        offer(4, 3, OfferState::Uploading, &["contrat.docx"], true, false),
    ]
}

fn demo_requests() -> Vec<ContactRequest> {
    let now = now_ms();
    (1..=5u32)
        .map(|n| ContactRequest {
            offer_id: uuid(200 + n),
            from: Some(RequestSender {
                peer_space_id: uuid(if n == 1 { 1 } else { 3 + n }),
                petname: if n == 1 {
                    "Léa".into()
                } else {
                    "Adrien Roux".into()
                },
                level: Some(VerificationLevel::InPerson),
                from_new_device: false,
            }),
            status: RequestStatus::Pending,
            received_at: now - n as i64 * 600_000,
            expires_at: now + 6 * DAY_MS,
            handled_elsewhere: false,
            reason: None,
            item_id: None,
            preview: Some(RequestPreview {
                files: vec![RequestFile {
                    name: format!("document-{n}.pdf"),
                    size: 184_000,
                }],
                total_bytes: 184_000,
                keep_suggestion_secs: None,
            }),
        })
        .collect()
}

/// The demo address book.
pub struct DemoContacts {
    contacts: Mutex<Vec<Contact>>,
    offers: Mutex<Vec<OutgoingOffer>>,
    requests: Mutex<Vec<ContactRequest>>,
    tx: broadcast::Sender<CoreEvent>,
}

impl DemoContacts {
    pub fn new(tx: broadcast::Sender<CoreEvent>) -> Self {
        Self {
            contacts: Mutex::new(demo_contacts()),
            offers: Mutex::new(demo_offers()),
            requests: Mutex::new(demo_requests()),
            tx,
        }
    }

    fn changed(&self) {
        let _ = self.tx.send(CoreEvent::Changed);
    }

    fn with_contact<T>(
        &self,
        peer: &str,
        f: impl FnOnce(&mut Contact) -> T,
    ) -> Result<T, ContactFailure> {
        let mut all = self.contacts.lock().unwrap_or_else(|p| p.into_inner());
        let c = all
            .iter_mut()
            .find(|c| c.peer_space_id == peer)
            .ok_or(ContactFailure::ContactNotFound)?;
        Ok(f(c))
    }
}

#[async_trait]
impl ContactsCore for DemoContacts {
    fn available(&self) -> bool {
        true
    }
    async fn list(&self) -> Result<Vec<Contact>, ContactFailure> {
        Ok(self
            .contacts
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone())
    }
    async fn requests(&self) -> Result<Vec<ContactRequest>, ContactFailure> {
        Ok(self
            .requests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone())
    }
    async fn outgoing_offers(&self) -> Result<Vec<OutgoingOffer>, ContactFailure> {
        Ok(self
            .offers
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone())
    }
    async fn presented_name(&self) -> Result<Option<String>, ContactFailure> {
        Ok(Some("Moi".into()))
    }
    async fn set_presented_name(&self, _name: &str) -> Result<(), ContactFailure> {
        Ok(())
    }
    async fn start_invite(&self, _mode: VerificationLevel) -> Result<ExchangeView, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn join(
        &self,
        _code_or_link: &str,
        _mode: VerificationLevel,
    ) -> Result<ExchangeView, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    fn exchange_view(&self, _id: &str) -> Result<ExchangeView, ContactFailure> {
        Err(ContactFailure::Cancelled)
    }
    async fn exchange_await_peer(&self, _id: &str) -> Result<ExchangePrompt, ContactFailure> {
        Err(ContactFailure::Cancelled)
    }
    async fn exchange_confirm(
        &self,
        _id: &str,
        _petname: Option<&str>,
        _full_code_compared: bool,
    ) -> Result<(), ContactFailure> {
        Err(ContactFailure::Cancelled)
    }
    async fn exchange_await_done(&self, _id: &str) -> Result<Contact, ContactFailure> {
        Err(ContactFailure::Cancelled)
    }
    async fn exchange_cancel(&self, _id: &str) {}
    async fn contact(&self, peer: &str) -> Result<Contact, ContactFailure> {
        self.with_contact(peer, |c| c.clone())
    }
    async fn recent(&self, limit: usize) -> Result<Vec<Contact>, ContactFailure> {
        let mut used: Vec<Contact> = self
            .contacts
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .filter(|c| c.last_used.is_some())
            .cloned()
            .collect();
        used.sort_by_key(|c| std::cmp::Reverse(c.last_used));
        used.truncate(limit);
        Ok(used)
    }
    async fn rename(&self, peer: &str, petname: &str) -> Result<Contact, ContactFailure> {
        let c = self.with_contact(peer, |c| {
            c.petname = petname.into();
            c.clone()
        })?;
        self.changed();
        Ok(c)
    }
    async fn set_favourite(&self, peer: &str, favourite: bool) -> Result<Contact, ContactFailure> {
        let c = self.with_contact(peer, |c| {
            c.favourite = favourite;
            c.clone()
        })?;
        self.changed();
        Ok(c)
    }
    async fn confirm_device(
        &self,
        peer: &str,
        fingerprint: &str,
    ) -> Result<Contact, ContactFailure> {
        let c = self.with_contact(peer, |c| {
            for d in c
                .devices
                .iter_mut()
                .filter(|d| d.fingerprint == fingerprint)
            {
                d.confirmed = true;
            }
            c.can_send = c.state == ContactLinkState::Active
                && c.devices.iter().any(|d| d.confirmed && d.capable);
            c.clone()
        })?;
        self.changed();
        Ok(c)
    }
    async fn refresh_all(&self) -> Result<(), ContactFailure> {
        Ok(())
    }
    async fn refresh_devices(&self, peer: &str) -> Result<Contact, ContactFailure> {
        self.with_contact(peer, |c| c.clone())
    }
    async fn remove(&self, peer: &str) -> Result<(), ContactFailure> {
        self.with_contact(peer, |_| ())?;
        self.contacts
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|c| c.peer_space_id != peer);
        self.changed();
        Ok(())
    }
    async fn block(&self, peer: &str) -> Result<(), ContactFailure> {
        self.remove(peer).await
    }
    async fn unblock(&self, _peer: &str) -> Result<(), ContactFailure> {
        Ok(())
    }
    async fn send_offer(
        &self,
        _peer: &str,
        _files: Vec<OfferFile>,
        _keep_secs: Option<u64>,
    ) -> Result<String, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn forward_item(&self, _peer: &str, _item_id: &str) -> Result<String, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn withdraw(&self, offer_id: &str) -> Result<(), ContactFailure> {
        {
            let mut offers = self.offers.lock().unwrap_or_else(|p| p.into_inner());
            let o = offers
                .iter_mut()
                .find(|o| o.offer_id == offer_id)
                .ok_or(ContactFailure::OfferNotFound)?;
            if !o.withdrawable {
                return Err(ContactFailure::Closed);
            }
            o.state = OfferState::Withdrawn;
            o.withdrawable = false;
            o.dismissable = true;
            o.changed_at = now_ms();
        }
        self.changed();
        Ok(())
    }
    async fn dismiss_offer(&self, offer_id: &str) -> Result<(), ContactFailure> {
        {
            let mut offers = self.offers.lock().unwrap_or_else(|p| p.into_inner());
            let at = offers
                .iter()
                .position(|o| o.offer_id == offer_id)
                .ok_or(ContactFailure::OfferNotFound)?;
            if !offers[at].dismissable {
                return Err(ContactFailure::NotFinished);
            }
            offers.remove(at);
        }
        self.changed();
        Ok(())
    }
    async fn sync_inbox(&self) -> Result<InboxReport, ContactFailure> {
        Ok(InboxReport {
            new_requests: 0,
            rejected: 0,
            replayed: 0,
            closed: 0,
            offline: false,
            failed: 0,
        })
    }
    async fn accept(&self, _offer_id: &str, _keep: bool) -> Result<String, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn refuse(&self, _offer_id: &str) -> Result<(), ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn dismiss_request(&self, _offer_id: &str) -> Result<(), ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn item_provenance(&self, _item_id: &str) -> Result<Option<Provenance>, ContactFailure> {
        Ok(None)
    }
}
