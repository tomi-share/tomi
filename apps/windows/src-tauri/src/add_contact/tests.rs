//! The cases of the Android `ContactExchangeFlowTest`, ported, plus what is Windows's own: no scan,
//! the state that is dropped when the window leaves, and what the window reads.

use super::*;
use crate::contacts::{
    Contact, ContactDevice, ContactLinkState, ContactRequest, ExchangePhase, ExchangePrompt,
    InboxReport, OfferFile, OutgoingOffer, Provenance,
};
use async_trait::async_trait;
use std::collections::{HashMap, VecDeque};
use tokio::sync::Notify;

const LEA: &str = "11111111-1111-4111-8111-111111111111";
const MARC: &str = "22222222-2222-4222-8222-222222222222";
const CODE: &str = "4821-crayon-renard";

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
        safety_code: SafetyCode::new(""),
        devices: vec![ContactDevice {
            fingerprint: "A1B2".into(),
            capable: true,
            confirmed: true,
        }],
        needs_verification: false,
        can_send: true,
    }
}

fn prompt(peer: &str, name: &str) -> ExchangePrompt {
    ExchangePrompt {
        verification_code: SecretText::new("482 913"),
        safety_code: SafetyCode::new("4821 7390 1156 0942 6638"),
        display_name: name.into(),
        level: VerificationLevel::InPerson,
        reverify: false,
        full_code_required: false,
        peer_space_id: peer.into(),
        peer_device_count: 1,
    }
}

/// What the scripted core answers, what it was asked, which sessions were closed.
#[derive(Default)]
pub(crate) struct Script {
    pub(crate) presented: Option<String>,
    pub(crate) presented_err: Option<ContactFailure>,
    pub(crate) set_name_err: Option<ContactFailure>,
    pub(crate) invite_err: Option<ContactFailure>,
    pub(crate) join_err: Option<ContactFailure>,
    /// The start waits here before it answers.
    pub(crate) invite_gate: Option<Arc<Notify>>,
    pub(crate) join_gate: Option<Arc<Notify>>,
    /// The session says it has a QR code even in a remote exchange.
    pub(crate) qr_always: bool,
    pub(crate) peer: Option<Result<ExchangePrompt, ContactFailure>>,
    pub(crate) confirms: VecDeque<Result<(), ContactFailure>>,
    pub(crate) done: Option<Result<Contact, ContactFailure>>,
    pub(crate) contacts: HashMap<String, Contact>,
    pub(crate) log: Vec<String>,
    pub(crate) cancelled: Vec<String>,
    pub(crate) next: u32,
    /// What the requests screen reads and how its calls end.
    pub(crate) requests: Vec<ContactRequest>,
    pub(crate) listed: Vec<Contact>,
    pub(crate) accept_result: Option<Result<String, ContactFailure>>,
    pub(crate) refuse_result: Option<Result<(), ContactFailure>>,
    pub(crate) block_result: Option<Result<(), ContactFailure>>,
}

pub(crate) struct Fake {
    s: Mutex<Script>,
    /// Rung when a session is closed: the wait for the peer ends then.
    closed: Notify,
}

impl Fake {
    pub(crate) fn new() -> Arc<Self> {
        let fake = Arc::new(Self {
            s: Mutex::new(Script::default()),
            closed: Notify::new(),
        });
        fake.with(|s| {
            s.presented = Some("Moi".into());
            s.peer = Some(Ok(prompt(LEA, "Léa Durand")));
            s.done = Some(Ok(contact(LEA, "Léa Durand")));
        });
        fake
    }

    pub(crate) fn with<T>(&self, f: impl FnOnce(&mut Script) -> T) -> T {
        f(&mut self.s.lock().unwrap())
    }

    pub(crate) fn log(&self) -> Vec<String> {
        self.with(|s| s.log.clone())
    }

    /// The sessions that were closed, each once: closing is idempotent, and a wait that ends because its
    /// session was closed closes it again (as on Android).
    fn cancelled(&self) -> Vec<String> {
        let mut seen = Vec::new();
        for id in self.with(|s| s.cancelled.clone()) {
            if !seen.contains(&id) {
                seen.push(id);
            }
        }
        seen
    }

    fn view(&self, mode: VerificationLevel) -> ExchangeView {
        let id = self.with(|s| {
            s.next += 1;
            format!("session-{}", s.next)
        });
        let qr_always = self.with(|s| s.qr_always);
        ExchangeView {
            id,
            mode,
            phase: ExchangePhase::AwaitPeer,
            code: Some(SecretText::new(CODE)),
            qr: (mode == VerificationLevel::InPerson || qr_always)
                .then(|| {
                    crate::qr::encode("https://relay.example.org/l/contact#4821-crayon-renard")
                })
                .flatten(),
            expires_at: Some(1_000),
        }
    }
}

struct Provider(Arc<Fake>);

impl ContactsProvider for Provider {
    fn contacts(&self) -> &dyn ContactsCore {
        &*self.0
    }
}

#[async_trait]
impl ContactsCore for Fake {
    fn available(&self) -> bool {
        true
    }
    async fn list(&self) -> Result<Vec<Contact>, ContactFailure> {
        Ok(self.with(|s| s.listed.clone()))
    }
    async fn requests(&self) -> Result<Vec<ContactRequest>, ContactFailure> {
        Ok(self.with(|s| s.requests.clone()))
    }
    async fn outgoing_offers(&self) -> Result<Vec<OutgoingOffer>, ContactFailure> {
        Ok(Vec::new())
    }
    async fn presented_name(&self) -> Result<Option<String>, ContactFailure> {
        self.with(|s| s.log.push("presented_name".into()));
        match self.with(|s| s.presented_err) {
            Some(e) => Err(e),
            None => Ok(self.with(|s| s.presented.clone())),
        }
    }
    async fn set_presented_name(&self, name: &str) -> Result<(), ContactFailure> {
        if let Some(e) = self.with(|s| s.set_name_err) {
            return Err(e);
        }
        self.with(|s| {
            s.log.push(format!("set_presented_name:{name}"));
            s.presented = Some(name.into());
        });
        Ok(())
    }
    async fn start_invite(&self, mode: VerificationLevel) -> Result<ExchangeView, ContactFailure> {
        self.with(|s| s.log.push(format!("start_invite:{mode:?}")));
        if let Some(gate) = self.with(|s| s.invite_gate.clone()) {
            gate.notified().await;
        }
        if let Some(e) = self.with(|s| s.invite_err) {
            return Err(e);
        }
        Ok(self.view(mode))
    }
    async fn join(
        &self,
        code: &str,
        mode: VerificationLevel,
    ) -> Result<ExchangeView, ContactFailure> {
        self.with(|s| s.log.push(format!("join:{mode:?}:{code}")));
        if let Some(gate) = self.with(|s| s.join_gate.clone()) {
            gate.notified().await;
        }
        if let Some(e) = self.with(|s| s.join_err) {
            return Err(e);
        }
        let mut v = self.view(mode);
        // The joiner has no code and no QR code.
        v.code = None;
        v.qr = None;
        Ok(v)
    }
    fn exchange_view(&self, _id: &str) -> Result<ExchangeView, ContactFailure> {
        Err(ContactFailure::Cancelled)
    }
    async fn exchange_await_peer(&self, id: &str) -> Result<ExchangePrompt, ContactFailure> {
        self.with(|s| s.log.push(format!("await_peer:{id}")));
        match self.with(|s| s.peer.clone()) {
            Some(r) => r,
            // No answer scripted: it waits until the session is closed.
            None => {
                self.closed.notified().await;
                Err(ContactFailure::Cancelled)
            }
        }
    }
    async fn exchange_confirm(
        &self,
        id: &str,
        petname: Option<&str>,
        full: bool,
    ) -> Result<(), ContactFailure> {
        self.with(|s| {
            s.log
                .push(format!("confirm:{id}:{}:{full}", petname.unwrap_or("-")))
        });
        self.with(|s| s.confirms.pop_front()).unwrap_or(Ok(()))
    }
    async fn exchange_await_done(&self, id: &str) -> Result<Contact, ContactFailure> {
        self.with(|s| s.log.push(format!("await_done:{id}")));
        self.with(|s| s.done.clone())
            .unwrap_or(Err(ContactFailure::Unexpected))
    }
    async fn exchange_cancel(&self, id: &str) {
        self.with(|s| s.cancelled.push(id.into()));
        self.closed.notify_waiters();
    }
    async fn contact(&self, peer: &str) -> Result<Contact, ContactFailure> {
        self.with(|s| s.contacts.get(peer).cloned())
            .ok_or(ContactFailure::ContactNotFound)
    }
    async fn recent(&self, _l: usize) -> Result<Vec<Contact>, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn rename(&self, _p: &str, _n: &str) -> Result<Contact, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn set_favourite(&self, _p: &str, _f: bool) -> Result<Contact, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn confirm_device(&self, _p: &str, _f: &str) -> Result<Contact, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn refresh_all(&self) -> Result<(), ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn refresh_devices(&self, _p: &str) -> Result<Contact, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn remove(&self, _p: &str) -> Result<(), ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn block(&self, p: &str) -> Result<(), ContactFailure> {
        self.with(|s| s.log.push(format!("block:{p}")));
        self.with(|s| s.block_result)
            .unwrap_or(Err(ContactFailure::Unavailable))
    }
    async fn unblock(&self, _p: &str) -> Result<(), ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn send_offer(
        &self,
        _p: &str,
        _f: Vec<OfferFile>,
        _k: Option<u64>,
    ) -> Result<String, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn forward_item(&self, _p: &str, _i: &str) -> Result<String, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn withdraw(&self, _o: &str) -> Result<(), ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn dismiss_offer(&self, _o: &str) -> Result<(), ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn sync_inbox(&self) -> Result<InboxReport, ContactFailure> {
        Err(ContactFailure::Unavailable)
    }
    async fn accept(&self, o: &str, k: bool) -> Result<String, ContactFailure> {
        self.with(|s| s.log.push(format!("accept:{o}:{k}")));
        self.with(|s| s.accept_result.clone())
            .unwrap_or(Err(ContactFailure::Unavailable))
    }
    async fn refuse(&self, o: &str) -> Result<(), ContactFailure> {
        self.with(|s| s.log.push(format!("refuse:{o}")));
        self.with(|s| s.refuse_result)
            .unwrap_or(Err(ContactFailure::Unavailable))
    }
    async fn dismiss_request(&self, o: &str) -> Result<(), ContactFailure> {
        self.with(|s| s.log.push(format!("dismiss:{o}")));
        Ok(())
    }
    async fn item_provenance(&self, _i: &str) -> Result<Option<Provenance>, ContactFailure> {
        Ok(None)
    }
}

// ---------------------------------------------------------------- helpers

fn rig() -> (Arc<ContactFlow>, Arc<Fake>) {
    let fake = Fake::new();
    let flow = ContactFlow::new(Arc::new(Provider(fake.clone())), Handle::current());
    flow.open(None);
    (flow, fake)
}

/// Lets the tasks of the flow run until they wait for something.
async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

fn state(flow: &ContactFlow) -> AddState {
    flow.view().state
}

async fn to_role(flow: &Arc<ContactFlow>, mode: VerificationLevel) {
    flow.select_mode(mode);
    flow.continue_from_mode();
    settle().await;
    if matches!(state(flow), AddState::LiveCall { .. }) {
        flow.confirm_live_call();
    }
    assert!(
        matches!(state(flow), AddState::ChooseRole { .. }),
        "{:?}",
        state(flow)
    );
}

async fn to_verify(flow: &Arc<ContactFlow>, mode: VerificationLevel) {
    to_role(flow, mode).await;
    flow.show_my_code();
    settle().await;
}

fn typed(s: &str) -> Zeroizing<String> {
    Zeroizing::new(s.to_owned())
}

// ---------------------------------------------------------------- the steps

#[tokio::test]
async fn starts_on_the_choice_of_the_mode_with_in_person_selected() {
    let (flow, _) = rig();
    let v = flow.view();
    assert!(matches!(
        v.state,
        AddState::ChooseMode {
            selected: VerificationLevel::InPerson,
            checking: false
        }
    ));
    assert_eq!((v.step, v.total_steps, v.reverify), (Some(1), 3, false));
    flow.select_mode(VerificationLevel::Remote);
    assert!(matches!(
        state(&flow),
        AddState::ChooseMode {
            selected: VerificationLevel::Remote,
            ..
        }
    ));
}

#[tokio::test]
async fn the_name_this_person_presents_is_asked_before_anything_else() {
    let (flow, fake) = rig();
    fake.with(|s| s.presented = None);
    flow.continue_from_mode();
    settle().await;
    assert!(matches!(
        state(&flow),
        AddState::PresentedName {
            mode: VerificationLevel::InPerson,
            ..
        }
    ));
    // Blank: refused here, nothing sent.
    flow.save_presented_name("   ");
    assert!(matches!(
        state(&flow),
        AddState::PresentedName { invalid: true, .. }
    ));
    assert!(!fake
        .log()
        .iter()
        .any(|l| l.starts_with("set_presented_name")));
    // Typed: kept, trimmed, and the exchange goes on.
    flow.save_presented_name("  Moi\u{0}  ");
    settle().await;
    assert!(fake.log().contains(&"set_presented_name:Moi".to_string()));
    assert!(matches!(
        state(&flow),
        AddState::ChooseRole {
            mode: VerificationLevel::InPerson
        }
    ));
    // A refusal of the core stays on the step, with its reason.
    let (flow, fake) = rig();
    fake.with(|s| {
        s.presented = None;
        s.set_name_err = Some(ContactFailure::Unexpected);
    });
    flow.continue_from_mode();
    settle().await;
    flow.save_presented_name("Moi");
    settle().await;
    assert!(matches!(
        state(&flow),
        AddState::PresentedName {
            failure: Some(ContactFailure::Unexpected),
            saving: false,
            ..
        }
    ));
}

#[tokio::test]
async fn a_remote_exchange_asks_for_the_name_then_for_the_live_call() {
    let (flow, fake) = rig();
    fake.with(|s| s.presented = None);
    flow.select_mode(VerificationLevel::Remote);
    flow.continue_from_mode();
    settle().await;
    flow.save_presented_name("Moi");
    settle().await;
    assert!(matches!(
        state(&flow),
        AddState::LiveCall {
            mode: VerificationLevel::Remote
        }
    ));
    assert_eq!(state(&flow).step(), Some(2));
    flow.confirm_live_call();
    assert!(matches!(
        state(&flow),
        AddState::ChooseRole {
            mode: VerificationLevel::Remote
        }
    ));
}

#[tokio::test]
async fn the_core_asking_for_the_name_later_sends_the_flow_back_to_the_name_step() {
    let (flow, fake) = rig();
    to_role(&flow, VerificationLevel::InPerson).await;
    fake.with(|s| s.invite_err = Some(ContactFailure::PresentedNameRequired));
    flow.show_my_code();
    settle().await;
    assert!(matches!(
        state(&flow),
        AddState::PresentedName {
            mode: VerificationLevel::InPerson,
            failure: None,
            ..
        }
    ));
}

#[tokio::test]
async fn a_failure_of_the_core_at_the_start_is_shown() {
    let (flow, fake) = rig();
    fake.with(|s| s.presented_err = Some(ContactFailure::Network));
    flow.continue_from_mode();
    settle().await;
    assert!(matches!(
        state(&flow),
        AddState::Failed {
            reason: ContactFailure::Network,
            other_person: false
        }
    ));
    // "Try again" starts from the first step, with the choice of the mode kept.
    flow.retry();
    assert!(matches!(state(&flow), AddState::ChooseMode { .. }));
}

#[test]
fn the_name_this_person_presents_is_sanitised() {
    assert_eq!(presented_name_clamp("Léa\n"), "Léa");
    assert_eq!(presented_name_clamp(&"a".repeat(100)).chars().count(), 64);
    // 4-byte characters: 64 of them fill the 256 bytes, never cut inside one.
    let emoji = presented_name_clamp(&"😀".repeat(100));
    assert_eq!(emoji.chars().count(), 64);
    assert!(emoji.len() <= PRESENTED_NAME_MAX_BYTES);
    assert_eq!(presented_name_clamp(&"€".repeat(100)).chars().count(), 64);
    assert_eq!(presented_name_submitted("  Léa  ").as_deref(), Some("Léa"));
    assert_eq!(presented_name_submitted(" \n\t "), None);
}

// ---------------------------------------------------------------- showing a code

#[tokio::test]
async fn in_person_the_code_comes_with_its_qr_code() {
    let (flow, fake) = rig();
    fake.with(|s| s.peer = None);
    to_verify(&flow, VerificationLevel::InPerson).await;
    let AddState::ShowCode {
        mode,
        code,
        qr,
        expires_at,
    } = state(&flow)
    else {
        panic!("{:?}", state(&flow));
    };
    assert_eq!(mode, VerificationLevel::InPerson);
    assert_eq!(code.expose(), CODE);
    assert!(qr.is_some());
    assert_eq!(expires_at, Some(1_000));
    assert_eq!(flow.view().step, Some(2));
    assert!(fake.log().contains(&"start_invite:InPerson".to_string()));
}

#[tokio::test]
async fn a_remote_exchange_shows_no_qr_code_and_no_link_even_if_the_session_has_one() {
    let (flow, fake) = rig();
    fake.with(|s| {
        s.peer = None;
        s.qr_always = true;
    });
    to_verify(&flow, VerificationLevel::Remote).await;
    let AddState::ShowCode { qr, code, .. } = state(&flow) else {
        panic!("{:?}", state(&flow));
    };
    assert!(qr.is_none());
    assert_eq!(code.expose(), CODE);
    // And what the window reads has none either.
    let json = serde_json::to_value(flow.view()).unwrap();
    assert!(json["state"]["qr"].is_null());
    assert!(!json.to_string().contains("https://"));
}

#[tokio::test]
async fn nothing_is_shown_or_started_before_the_live_call_is_confirmed() {
    let (flow, fake) = rig();
    flow.select_mode(VerificationLevel::Remote);
    flow.continue_from_mode();
    settle().await;
    assert!(matches!(state(&flow), AddState::LiveCall { .. }));
    // Neither a code to show nor one to type can be started from there.
    flow.show_my_code();
    flow.enter_code();
    flow.submit_code(typed(CODE));
    settle().await;
    assert!(matches!(state(&flow), AddState::LiveCall { .. }));
    assert!(!fake
        .log()
        .iter()
        .any(|l| l.starts_with("start_invite") || l.starts_with("join")));
}

// ---------------------------------------------------------------- entering a code

#[tokio::test]
async fn a_typed_code_joins_in_the_declared_mode_and_is_trimmed() {
    let (flow, fake) = rig();
    fake.with(|s| s.peer = None);
    to_role(&flow, VerificationLevel::Remote).await;
    flow.enter_code();
    assert!(matches!(
        state(&flow),
        AddState::EnterCode {
            mode: VerificationLevel::Remote,
            invalid: false,
            joining: false
        }
    ));
    flow.submit_code(typed("  4821-crayon-renard \n"));
    settle().await;
    assert!(matches!(
        state(&flow),
        AddState::Connecting {
            mode: VerificationLevel::Remote
        }
    ));
    assert!(fake
        .log()
        .contains(&"join:Remote:4821-crayon-renard".to_string()));
}

#[tokio::test]
async fn a_blank_code_is_not_sent() {
    let (flow, fake) = rig();
    to_role(&flow, VerificationLevel::InPerson).await;
    flow.enter_code();
    flow.submit_code(typed("  \t "));
    settle().await;
    assert!(matches!(
        state(&flow),
        AddState::EnterCode {
            invalid: true,
            joining: false,
            ..
        }
    ));
    assert!(!fake.log().iter().any(|l| l.starts_with("join")));
}

#[tokio::test]
async fn a_code_that_cannot_be_read_keeps_the_screen_and_consumes_nothing() {
    let (flow, fake) = rig();
    fake.with(|s| s.join_err = Some(ContactFailure::InvalidCode));
    to_role(&flow, VerificationLevel::InPerson).await;
    flow.enter_code();
    flow.submit_code(typed("nope"));
    settle().await;
    assert!(matches!(
        state(&flow),
        AddState::EnterCode {
            invalid: true,
            joining: false,
            ..
        }
    ));
    assert!(fake.cancelled().is_empty());
    // The person fixes the typo and tries again.
    fake.with(|s| s.join_err = None);
    flow.submit_code(typed(CODE));
    settle().await;
    assert!(matches!(state(&flow), AddState::Verify { .. }));
    // Any other refusal ends the attempt.
    let (flow, fake) = rig();
    fake.with(|s| s.join_err = Some(ContactFailure::Taken));
    to_role(&flow, VerificationLevel::InPerson).await;
    flow.enter_code();
    flow.submit_code(typed(CODE));
    settle().await;
    assert!(matches!(
        state(&flow),
        AddState::Failed {
            reason: ContactFailure::Taken,
            ..
        }
    ));
}

#[tokio::test]
async fn there_is_no_way_to_scan_a_code_here() {
    // No camera on Windows: the state of the code entry has no scan, and no command scans.
    let (flow, _) = rig();
    to_role(&flow, VerificationLevel::InPerson).await;
    flow.enter_code();
    let json = serde_json::to_value(flow.view()).unwrap();
    let keys: Vec<_> = json["state"].as_object().unwrap().keys().cloned().collect();
    assert!(
        keys.iter().all(|k| !k.to_lowercase().contains("scan")),
        "{keys:?}"
    );
}

// ---------------------------------------------------------------- the comparison

#[tokio::test]
async fn the_comparison_shows_what_the_core_said() {
    let (flow, _) = rig();
    to_verify(&flow, VerificationLevel::InPerson).await;
    let AddState::Verify {
        mode,
        level,
        verification_code,
        safety_code,
        display_name,
        reverify,
        full_code_required,
        notice,
        ..
    } = state(&flow)
    else {
        panic!("{:?}", state(&flow));
    };
    assert_eq!(
        (mode, level),
        (VerificationLevel::InPerson, VerificationLevel::InPerson)
    );
    assert_eq!(verification_code.expose(), "482 913");
    assert_eq!(safety_code.groups().len(), 5);
    assert_eq!(display_name, "Léa Durand");
    assert!(!reverify && !full_code_required && notice.is_none());
    assert_eq!(flow.view().step, Some(3));
}

#[tokio::test]
async fn the_name_of_the_contact_starts_as_the_sanitised_name_they_present() {
    let (flow, fake) = rig();
    fake.with(|s| s.peer = Some(Ok(prompt(LEA, &format!("Léa\u{0}{}", "x".repeat(300))))));
    to_verify(&flow, VerificationLevel::InPerson).await;
    let AddState::Verify { petname, .. } = state(&flow) else {
        panic!("{:?}", state(&flow))
    };
    assert!(petname.starts_with("Léax"));
    assert!(petname.len() <= 255 && !petname.contains('\u{0}'));
}

#[tokio::test]
async fn the_link_takes_the_weaker_level_and_the_screen_sees_it() {
    let (flow, fake) = rig();
    fake.with(|s| {
        let mut p = prompt(LEA, "Léa");
        p.level = VerificationLevel::Remote;
        s.peer = Some(Ok(p));
    });
    to_verify(&flow, VerificationLevel::InPerson).await;
    let AddState::Verify { mode, level, .. } = state(&flow) else {
        panic!()
    };
    assert_eq!(
        (mode, level),
        (VerificationLevel::InPerson, VerificationLevel::Remote)
    );
}

#[tokio::test]
async fn identical_passes_the_sanitised_name_and_ends_on_the_new_contact() {
    let (flow, fake) = rig();
    to_verify(&flow, VerificationLevel::InPerson).await;
    flow.confirm("  Léa à moi \n", false);
    assert!(matches!(state(&flow), AddState::Confirming { .. }));
    settle().await;
    let log = fake.log();
    assert!(
        log.iter()
            .any(|l| l.starts_with("confirm:") && l.ends_with(":Léa à moi:false")),
        "{log:?}"
    );
    let AddState::Done {
        peer_space_id,
        petname,
        level,
        reverified,
    } = state(&flow)
    else {
        panic!("{:?}", state(&flow));
    };
    assert_eq!(
        (peer_space_id.as_str(), petname.as_str()),
        (LEA, "Léa Durand")
    );
    assert_eq!(level, Some(VerificationLevel::InPerson));
    assert!(!reverified);
    // The session was released by the adapter: nothing more to close.
    assert!(fake.cancelled().is_empty());
}

#[tokio::test]
async fn a_blank_name_is_not_confirmed() {
    let (flow, fake) = rig();
    to_verify(&flow, VerificationLevel::InPerson).await;
    flow.confirm("   ", false);
    settle().await;
    assert!(matches!(state(&flow), AddState::Verify { .. }));
    assert!(!fake.log().iter().any(|l| l.starts_with("confirm:")));
}

#[tokio::test]
async fn full_code_required_keeps_identical_disabled_until_the_box_is_ticked() {
    let (flow, fake) = rig();
    fake.with(|s| {
        let mut p = prompt(LEA, "Léa");
        p.full_code_required = true;
        p.reverify = true;
        s.peer = Some(Ok(p));
    });
    to_verify(&flow, VerificationLevel::Remote).await;
    // Not ticked: nothing goes to the core, the comparison says why.
    flow.confirm("Léa", false);
    settle().await;
    assert!(matches!(
        state(&flow),
        AddState::Verify {
            notice: Some(ContactFailure::FullCodeRequired),
            full_code_required: true,
            ..
        }
    ));
    assert!(!fake.log().iter().any(|l| l.starts_with("confirm:")));
    // Ticked: it goes, with the tick.
    flow.confirm("Léa", true);
    settle().await;
    assert!(fake.log().iter().any(|l| l.ends_with(":Léa:true")));
    assert!(matches!(
        state(&flow),
        AddState::Done {
            reverified: true,
            ..
        }
    ));
}

#[tokio::test]
async fn the_core_refusing_the_full_code_keeps_the_session_alive() {
    let (flow, fake) = rig();
    fake.with(|s| s.confirms.push_back(Err(ContactFailure::FullCodeRequired)));
    to_verify(&flow, VerificationLevel::Remote).await;
    flow.confirm("Léa", false);
    settle().await;
    assert!(matches!(
        state(&flow),
        AddState::Verify {
            notice: Some(ContactFailure::FullCodeRequired),
            ..
        }
    ));
    assert!(fake.cancelled().is_empty());
    // And it still goes through afterwards.
    flow.confirm("Léa", true);
    settle().await;
    assert!(matches!(state(&flow), AddState::Done { .. }));
}

#[tokio::test]
async fn a_network_failure_at_the_confirmation_is_still_a_confirmation() {
    let (flow, fake) = rig();
    fake.with(|s| s.confirms.push_back(Err(ContactFailure::Network)));
    to_verify(&flow, VerificationLevel::InPerson).await;
    flow.confirm("Léa", false);
    settle().await;
    // It waited for the link, and got it.
    assert!(fake.log().iter().any(|l| l.starts_with("await_done:")));
    assert!(matches!(state(&flow), AddState::Done { .. }));
    assert!(fake.cancelled().is_empty());
}

#[tokio::test]
async fn back_is_ignored_while_the_confirmation_is_out() {
    let (flow, fake) = rig();
    to_verify(&flow, VerificationLevel::InPerson).await;
    flow.confirm("Léa", false);
    assert!(matches!(state(&flow), AddState::Confirming { .. }));
    assert!(flow.back(), "ignored, not a way out");
    assert!(matches!(state(&flow), AddState::Confirming { .. }));
    assert!(fake.cancelled().is_empty());
}

#[tokio::test]
async fn any_other_failure_at_the_confirmation_ends_and_closes_the_session() {
    let (flow, fake) = rig();
    fake.with(|s| s.confirms.push_back(Err(ContactFailure::Expired)));
    to_verify(&flow, VerificationLevel::InPerson).await;
    flow.confirm("Léa", false);
    settle().await;
    assert!(matches!(
        state(&flow),
        AddState::Failed {
            reason: ContactFailure::Expired,
            ..
        }
    ));
    assert_eq!(fake.cancelled().len(), 1);
    // And a failure while waiting for the link too.
    let (flow, fake) = rig();
    fake.with(|s| s.done = Some(Err(ContactFailure::Cancelled)));
    to_verify(&flow, VerificationLevel::InPerson).await;
    flow.confirm("Léa", false);
    settle().await;
    assert!(matches!(
        state(&flow),
        AddState::Failed {
            reason: ContactFailure::Cancelled,
            ..
        }
    ));
    assert_eq!(fake.cancelled().len(), 1);
}

#[tokio::test]
async fn different_ends_the_exchange_with_the_mismatch_message() {
    let (flow, fake) = rig();
    to_verify(&flow, VerificationLevel::InPerson).await;
    flow.different();
    settle().await;
    assert!(matches!(
        state(&flow),
        AddState::Failed {
            reason: ContactFailure::WrongCode,
            other_person: false
        }
    ));
    assert_eq!(fake.cancelled().len(), 1);
    assert!(!fake.log().iter().any(|l| l.starts_with("confirm:")));
}

#[tokio::test]
async fn a_wrong_code_shows_its_message_and_closes_the_session() {
    let (flow, fake) = rig();
    fake.with(|s| s.peer = Some(Err(ContactFailure::WrongCode)));
    to_verify(&flow, VerificationLevel::InPerson).await;
    assert!(matches!(
        state(&flow),
        AddState::Failed {
            reason: ContactFailure::WrongCode,
            ..
        }
    ));
    assert_eq!(fake.cancelled().len(), 1);
}

#[tokio::test]
async fn an_expired_code_ends_the_attempt_with_its_message() {
    let (flow, fake) = rig();
    fake.with(|s| s.peer = Some(Err(ContactFailure::Expired)));
    to_verify(&flow, VerificationLevel::InPerson).await;
    let AddState::Failed { reason, .. } = state(&flow) else {
        panic!("{:?}", state(&flow))
    };
    assert_eq!(reason.app_code(), "error.contact_expired");
    assert_eq!(fake.cancelled().len(), 1);
}

// ---------------------------------------------------------------- verifying again

#[tokio::test]
async fn a_reverification_knows_the_contact_and_keeps_its_name() {
    let (flow, fake) = rig();
    fake.with(|s| {
        s.contacts.insert(LEA.into(), contact(LEA, "Léa du bureau"));
        let mut p = prompt(LEA, "Léa Durand");
        p.reverify = true;
        s.peer = Some(Ok(p));
    });
    flow.open(Some(LEA.into()));
    settle().await;
    let v = flow.view();
    assert!(v.reverify);
    assert_eq!(v.target_name.as_deref(), Some("Léa du bureau"));
    to_verify(&flow, VerificationLevel::InPerson).await;
    let AddState::Verify {
        petname,
        display_name,
        reverify,
        ..
    } = state(&flow)
    else {
        panic!("{:?}", state(&flow))
    };
    // The name they present would rename the contact: the one this person gave is the start.
    assert_eq!(
        (petname.as_str(), display_name.as_str()),
        ("Léa du bureau", "Léa Durand")
    );
    assert!(reverify);
}

#[tokio::test]
async fn an_existing_contact_keeps_its_name_whatever_the_flow_was_opened_for() {
    let (flow, fake) = rig();
    fake.with(|s| {
        s.contacts.insert(LEA.into(), contact(LEA, "Léa du bureau"));
    });
    to_verify(&flow, VerificationLevel::InPerson).await;
    let AddState::Verify { petname, .. } = state(&flow) else {
        panic!()
    };
    assert_eq!(petname, "Léa du bureau");
    assert!(!flow.view().reverify);
}

#[tokio::test]
async fn a_flow_opened_for_a_contact_ends_as_a_reverification() {
    let (flow, fake) = rig();
    fake.with(|s| {
        s.contacts.insert(LEA.into(), contact(LEA, "Léa"));
    });
    flow.open(Some(LEA.into()));
    to_verify(&flow, VerificationLevel::InPerson).await;
    flow.confirm("Léa", false);
    settle().await;
    assert!(matches!(
        state(&flow),
        AddState::Done {
            reverified: true,
            ..
        }
    ));
}

#[tokio::test]
async fn a_code_of_somebody_else_is_refused_when_a_contact_is_being_verified_again() {
    let (flow, fake) = rig();
    fake.with(|s| {
        s.contacts.insert(LEA.into(), contact(LEA, "Léa"));
        s.peer = Some(Ok(prompt(MARC, "Marc")));
    });
    flow.open(Some(LEA.into()));
    to_verify(&flow, VerificationLevel::InPerson).await;
    assert!(matches!(
        state(&flow),
        AddState::Failed {
            reason: ContactFailure::WrongCode,
            other_person: true
        }
    ));
    // The session is closed and nothing was confirmed.
    assert_eq!(fake.cancelled().len(), 1);
    assert!(!fake.log().iter().any(|l| l.starts_with("confirm:")));
}

#[tokio::test]
async fn a_new_contact_accepts_anyone() {
    let (flow, fake) = rig();
    fake.with(|s| s.peer = Some(Ok(prompt(MARC, "Marc"))));
    to_verify(&flow, VerificationLevel::InPerson).await;
    assert!(matches!(state(&flow), AddState::Verify { .. }));
}

// ---------------------------------------------------------------- leaving

#[tokio::test]
async fn leaving_closes_the_session_and_nothing_comes_back_afterwards() {
    let (flow, fake) = rig();
    fake.with(|s| s.peer = None);
    to_verify(&flow, VerificationLevel::InPerson).await;
    assert!(matches!(state(&flow), AddState::ShowCode { .. }));
    flow.abort();
    settle().await;
    assert_eq!(fake.cancelled(), ["session-1"]);
    // The wait for the other person ended with the session, and published nothing.
    assert!(matches!(state(&flow), AddState::ChooseMode { .. }));
    // What the state held (the code, the QR code) is gone from memory with it.
    let json = serde_json::to_string(&flow.view()).unwrap();
    assert!(!json.contains(CODE) && !json.contains("\"qr\":{"));
}

#[tokio::test]
async fn leaving_from_the_comparison_drops_the_codes_of_the_comparison() {
    let (flow, fake) = rig();
    to_verify(&flow, VerificationLevel::InPerson).await;
    assert!(matches!(state(&flow), AddState::Verify { .. }));
    flow.abort();
    settle().await;
    assert_eq!(fake.cancelled().len(), 1);
    let json = serde_json::to_string(&flow.view()).unwrap();
    assert!(
        !json.contains("482 913") && !json.contains("4821 7390"),
        "{json}"
    );
    // Nothing can be confirmed after the window left, even by a late click.
    flow.confirm("Léa", false);
    settle().await;
    assert!(!fake.log().iter().any(|l| l.starts_with("confirm:")));
}

#[tokio::test]
async fn back_from_the_code_closes_the_session_and_goes_back_to_the_roles() {
    let (flow, fake) = rig();
    fake.with(|s| s.peer = None);
    to_verify(&flow, VerificationLevel::Remote).await;
    assert!(flow.back());
    settle().await;
    assert!(matches!(
        state(&flow),
        AddState::ChooseRole {
            mode: VerificationLevel::Remote
        }
    ));
    assert_eq!(fake.cancelled().len(), 1);
}

#[tokio::test]
async fn back_from_the_comparison_closes_the_session() {
    let (flow, fake) = rig();
    to_verify(&flow, VerificationLevel::InPerson).await;
    assert!(matches!(state(&flow), AddState::Verify { .. }));
    assert!(flow.back());
    settle().await;
    assert!(matches!(state(&flow), AddState::ChooseRole { .. }));
    assert_eq!(fake.cancelled().len(), 1);
    // The comparison is not on screen any more: nothing to confirm.
    flow.confirm("Léa", false);
    settle().await;
    assert!(!fake.log().iter().any(|l| l.starts_with("confirm:")));
}

#[tokio::test]
async fn back_walks_the_steps_and_leaves_from_the_first() {
    let (flow, fake) = rig();
    fake.with(|s| s.presented = None);
    flow.select_mode(VerificationLevel::Remote);
    flow.continue_from_mode();
    settle().await;
    assert!(matches!(state(&flow), AddState::PresentedName { .. }));
    assert!(flow.back());
    // Back to the first step with the choice kept.
    assert!(matches!(
        state(&flow),
        AddState::ChooseMode {
            selected: VerificationLevel::Remote,
            ..
        }
    ));
    assert!(!flow.back(), "nowhere to go: the window leaves");
    fake.with(|s| s.presented = Some("Moi".into()));
    flow.continue_from_mode();
    settle().await;
    assert!(matches!(state(&flow), AddState::LiveCall { .. }));
    assert!(flow.back());
    assert!(matches!(state(&flow), AddState::ChooseMode { .. }));
    flow.continue_from_mode();
    settle().await;
    flow.confirm_live_call();
    flow.enter_code();
    assert!(flow.back());
    assert!(matches!(state(&flow), AddState::ChooseRole { .. }));
    assert!(flow.back());
    assert!(matches!(state(&flow), AddState::ChooseMode { .. }));
    // A failure, then back, then the end of the road.
    fake.with(|s| s.presented_err = Some(ContactFailure::Network));
    flow.continue_from_mode();
    settle().await;
    assert!(matches!(state(&flow), AddState::Failed { .. }));
    assert!(flow.back());
    assert!(!flow.back());
    // A finished flow is left with the window, never walked back.
    fake.with(|s| s.presented_err = None);
    to_verify(&flow, VerificationLevel::InPerson).await;
    flow.confirm("Léa", false);
    settle().await;
    assert!(matches!(state(&flow), AddState::Done { .. }));
    assert!(!flow.back());
}

#[tokio::test]
async fn a_session_that_comes_back_after_the_screen_went_is_closed_at_once() {
    let (flow, fake) = rig();
    let gate = Arc::new(Notify::new());
    fake.with(|s| s.invite_gate = Some(gate.clone()));
    to_role(&flow, VerificationLevel::InPerson).await;
    flow.show_my_code();
    settle().await;
    assert!(matches!(state(&flow), AddState::Starting { .. }));
    flow.abort();
    // The core runs the start to its end; its session comes back after the person left.
    gate.notify_one();
    settle().await;
    assert_eq!(fake.cancelled(), ["session-1"]);
    assert!(matches!(state(&flow), AddState::ChooseMode { .. }));
}

#[tokio::test]
async fn a_session_that_comes_back_after_going_back_is_closed_too() {
    let (flow, fake) = rig();
    let gate = Arc::new(Notify::new());
    fake.with(|s| s.join_gate = Some(gate.clone()));
    to_role(&flow, VerificationLevel::InPerson).await;
    flow.enter_code();
    flow.submit_code(typed(CODE));
    settle().await;
    assert!(matches!(
        state(&flow),
        AddState::EnterCode { joining: true, .. }
    ));
    assert!(flow.back());
    gate.notify_one();
    settle().await;
    assert_eq!(fake.cancelled(), ["session-1"]);
    assert!(matches!(state(&flow), AddState::ChooseRole { .. }));
}

#[tokio::test]
async fn opening_a_new_flow_ends_the_one_that_was_going() {
    let (flow, fake) = rig();
    fake.with(|s| s.peer = None);
    to_verify(&flow, VerificationLevel::InPerson).await;
    flow.open(None);
    settle().await;
    assert_eq!(fake.cancelled(), ["session-1"]);
    assert!(matches!(state(&flow), AddState::ChooseMode { .. }));
}

// ---------------------------------------------------------------- nothing leaks

#[tokio::test]
async fn no_state_prints_a_code_or_a_name() {
    let (flow, fake) = rig();
    fake.with(|s| s.peer = None);
    to_verify(&flow, VerificationLevel::InPerson).await;
    let show = format!("{:?} {:?}", flow.view(), state(&flow));
    assert!(!show.contains("4821") && !show.contains("crayon"), "{show}");

    let fake = Fake::new();
    fake.with(|s| s.contacts.insert(LEA.into(), contact(LEA, "Léa du bureau")));
    let flow = ContactFlow::new(Arc::new(Provider(fake.clone())), Handle::current());
    flow.open(Some(LEA.into()));
    to_verify(&flow, VerificationLevel::InPerson).await;
    let show = format!("{:?} {:?}", flow.view(), state(&flow));
    for secret in ["482", "913", "4821", "7390", "Léa", "Durand", "bureau"] {
        assert!(!show.contains(secret), "{secret} in {show}");
    }
    flow.confirm("Léa du bureau", false);
    settle().await;
    let show = format!("{:?}", flow.view());
    assert!(!show.contains("Léa") && !show.contains(LEA), "{show}");
}

#[tokio::test]
async fn the_codes_go_to_the_window_only_as_the_view_it_asks_for() {
    let (flow, fake) = rig();
    fake.with(|s| s.peer = None);
    to_verify(&flow, VerificationLevel::InPerson).await;
    let json = serde_json::to_value(flow.view()).unwrap();
    assert_eq!(json["state"]["step"], "showCode");
    assert_eq!(json["state"]["code"], CODE);
    assert_eq!(json["state"]["expiresAt"], 1_000);
    assert!(json["state"]["qr"]["path"].as_str().is_some());
    assert_eq!(json["totalSteps"], 3);
    // The link the QR code carries is only its drawing.
    assert!(!json.to_string().contains("https://"));
    // A change is announced without any payload.
    let mut rx = flow.subscribe();
    let _ = rx.borrow_and_update();
    flow.abort();
    assert!(rx.has_changed().unwrap());
}
