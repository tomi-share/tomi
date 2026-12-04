//! The course of "Add a contact" and "Verify again", with no window in it: a state machine that the
//! window drives with its clicks and reads as a view (`contacts_add_*` in `commands.rs`).
//!
//! This is the Windows copy of the Android `ContactExchangeFlow` (`apps/android/.../ui/contacts/`),
//! with the same rules and the same cases in its tests (AGENTS.md, "Duplicated on purpose"). The steps:
//!
//! ```text
//! ChooseMode -> [PresentedName] -> [LiveCall, remote only] -> ChooseRole -> Starting -> ShowCode ----+
//!                                                                |                                   |
//!                                                                +-> EnterCode -> Connecting ---------+-> Verify -> Confirming -> Done
//! ```
//!
//! Unlike Android, the state lives here, in Rust, like the pairing (`pairing.rs`): the window reads
//! [`AddContactView`] and is told, without a payload, when it changed (`contacts-add-changed`, to the
//! big window only). So the codes never travel in an event, and a window that is closed leaves nothing
//! behind: [`ContactFlow::abort`] drops the state and closes the session at the relay.
//!
//! * a remote exchange never shows a QR code or a link, whatever the session says; there is no scan on
//!   Windows (no camera), a code is typed or pasted;
//! * a failure at the confirmation that is only the network does NOT undo it: the engine already kept
//!   this side's confirmation and sends it later, so the flow waits for the link; `full_code_required`
//!   and a name that cannot be kept leave the exchange open; any other failure ends it;
//! * an existing contact keeps its name, whatever the flow was opened for (confirming with the name they
//!   present would rename it); a flow opened to verify a contact again refuses the code of anybody else
//!   (nothing is confirmed, and the link being verified is not touched);
//! * leaving, going back and failing close the session at the relay (idempotent); a session that comes
//!   back after the person left is closed at once instead of being lost. No task is aborted half way:
//!   a call that creates something at the relay runs to its end, and its answer is dropped by the
//!   generation check.
//!
//! Every code, the safety code and every name is wrapped or redacted: no state prints one
//! ([`SecretText`], [`SafetyCode`], [`Qr`] and the manual `Debug` below), and nothing here logs.

use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use tokio::runtime::Handle;
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::contact_view::{petname_clamp, petname_submitted};
use crate::contacts::{ContactFailure, ContactsCore, ExchangeView, SafetyCode, VerificationLevel};
use crate::core_api::TomiCore;
use crate::qr::Qr;
use crate::secret::SecretText;

/// "Step 2 of 3".
pub const TOTAL_STEPS: u8 = 3;
/// What a person may present as their name: 1 to 64 characters and 256 bytes (UTF-8), no control
/// character (the core refuses anything else).
pub const PRESENTED_NAME_MAX_CHARACTERS: usize = 64;
pub const PRESENTED_NAME_MAX_BYTES: usize = 256;

/// `raw` as it can be kept while typing: control characters removed, then cut so that it fits, never
/// inside a character.
pub fn presented_name_clamp(raw: &str) -> String {
    let mut out = String::new();
    for (characters, c) in raw.chars().filter(|c| !c.is_control()).enumerate() {
        if characters + 1 > PRESENTED_NAME_MAX_CHARACTERS
            || out.len() + c.len_utf8() > PRESENTED_NAME_MAX_BYTES
        {
            break;
        }
        out.push(c);
    }
    out
}

/// The name to hand to the core, or `None` when there is nothing left once trimmed.
pub fn presented_name_submitted(raw: &str) -> Option<String> {
    let name = presented_name_clamp(raw).trim().to_owned();
    (!name.is_empty()).then_some(name)
}

/// What the "Add a contact" screen shows.
#[derive(Clone, Serialize)]
#[serde(
    tag = "step",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum AddState {
    /// Step 1: in person or on a live call. `checking`: the name this person presents is being looked up.
    ChooseMode {
        selected: VerificationLevel,
        checking: bool,
    },
    /// The name this person presents is not set yet: an exchange does not start without it. It is not
    /// the name of a device.
    PresentedName {
        mode: VerificationLevel,
        /// What was typed cannot be used (nothing left once trimmed).
        invalid: bool,
        saving: bool,
        /// The core refused the name or could not store it.
        failure: Option<ContactFailure>,
    },
    /// Remote only: nothing is shown or typed before the person says they are on a live call with the
    /// other one.
    LiveCall { mode: VerificationLevel },
    /// Step 2: show a code, or enter the code of the other person.
    ChooseRole { mode: VerificationLevel },
    /// Step 2, joiner: the code is typed or pasted (no scan on Windows).
    EnterCode {
        mode: VerificationLevel,
        invalid: bool,
        joining: bool,
    },
    /// Step 2, inviter: the channel is being opened at the relay.
    Starting { mode: VerificationLevel },
    /// Step 2, inviter: the code (and, in person, its QR code) is on screen until `expires_at` (ms since
    /// the Unix epoch on the clock of this PC). `qr` is `None` in a remote exchange, whatever the
    /// session says.
    ShowCode {
        mode: VerificationLevel,
        code: SecretText,
        qr: Option<Qr>,
        expires_at: Option<i64>,
    },
    /// Step 2, joiner: the code was accepted, the other person has not said hello yet.
    Connecting { mode: VerificationLevel },
    /// Step 3: the two people compare. `display_name` is what the other person CLAIMS to be called.
    /// `petname` is what the name of the contact starts as (the name of an existing contact, else the
    /// one they present, sanitised). `full_code_required`: all 20 digits of `safety_code` are read aloud
    /// and compared, and nothing can be confirmed before. `notice` is a refusal the exchange survived.
    Verify {
        mode: VerificationLevel,
        /// The level the link will have if confirmed: the weaker of the two declared modes.
        level: VerificationLevel,
        verification_code: SecretText,
        safety_code: SafetyCode,
        display_name: String,
        petname: String,
        reverify: bool,
        full_code_required: bool,
        notice: Option<ContactFailure>,
    },
    /// Step 3: this side confirmed; the link exists once the other side did too.
    Confirming { mode: VerificationLevel },
    /// The link is stored. `reverified`: an existing link was verified again.
    Done {
        peer_space_id: String,
        petname: String,
        level: Option<VerificationLevel>,
        reverified: bool,
    },
    /// The exchange is over without a link. `other_person`: the code was the one of somebody else than
    /// the contact being verified again.
    Failed {
        reason: ContactFailure,
        other_person: bool,
    },
}

impl AddState {
    fn initial(selected: VerificationLevel) -> Self {
        Self::ChooseMode {
            selected,
            checking: false,
        }
    }

    /// The number of the step among [`TOTAL_STEPS`], `None` for the screens that are not one of them.
    pub fn step(&self) -> Option<u8> {
        match self {
            Self::ChooseMode { .. } => Some(1),
            Self::LiveCall { .. }
            | Self::ChooseRole { .. }
            | Self::EnterCode { .. }
            | Self::Starting { .. }
            | Self::ShowCode { .. }
            | Self::Connecting { .. } => Some(2),
            Self::Verify { .. } | Self::Confirming { .. } => Some(3),
            Self::PresentedName { .. } | Self::Done { .. } | Self::Failed { .. } => None,
        }
    }

    fn name(&self) -> &'static str {
        match self {
            Self::ChooseMode { .. } => "ChooseMode",
            Self::PresentedName { .. } => "PresentedName",
            Self::LiveCall { .. } => "LiveCall",
            Self::ChooseRole { .. } => "ChooseRole",
            Self::EnterCode { .. } => "EnterCode",
            Self::Starting { .. } => "Starting",
            Self::ShowCode { .. } => "ShowCode",
            Self::Connecting { .. } => "Connecting",
            Self::Verify { .. } => "Verify",
            Self::Confirming { .. } => "Confirming",
            Self::Done { .. } => "Done",
            Self::Failed { .. } => "Failed",
        }
    }
}

// Only the shape: no code, no name.
impl std::fmt::Debug for AddState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut s = f.debug_struct(self.name());
        match self {
            Self::Verify {
                mode,
                level,
                reverify,
                full_code_required,
                ..
            } => {
                s.field("mode", mode)
                    .field("level", level)
                    .field("reverify", reverify)
                    .field("full_code_required", full_code_required);
            }
            Self::Failed {
                reason,
                other_person,
            } => {
                s.field("reason", reason)
                    .field("other_person", other_person);
            }
            Self::Done { reverified, .. } => {
                s.field("reverified", reverified);
            }
            _ => {}
        }
        s.finish_non_exhaustive()
    }
}

/// What the window reads: the state, and what frames it.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddContactView {
    pub state: AddState,
    pub step: Option<u8>,
    pub total_steps: u8,
    /// The flow was opened to verify a contact again.
    pub reverify: bool,
    /// What this person calls the contact being verified again, once the core told. Never printed.
    pub target_name: Option<String>,
}

impl std::fmt::Debug for AddContactView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AddContactView")
            .field("state", &self.state)
            .field("reverify", &self.reverify)
            .finish_non_exhaustive()
    }
}

/// Where the contacts of the core come from: the core of the app, or a scripted one in the tests.
pub trait ContactsProvider: Send + Sync {
    fn contacts(&self) -> &dyn ContactsCore;
}

/// The contacts of the core of the app.
pub struct CoreContacts(pub Arc<dyn TomiCore>);

impl ContactsProvider for CoreContacts {
    fn contacts(&self) -> &dyn ContactsCore {
        self.0.contacts()
    }
}

struct Inner {
    state: AddState,
    /// Bumped by every action that starts or abandons a piece of work: a late answer of an earlier
    /// one is dropped.
    generation: u64,
    aborted: bool,
    /// The id of the exchange in flight (`ExchangeView::id`), if any.
    session: Option<String>,
    /// The mode of the exchange being prepared.
    chosen: VerificationLevel,
    /// The contact being verified again, if the flow was opened for one.
    reverify_peer: Option<String>,
    target: Option<String>,
}

/// The flow of "Add a contact". One at a time: [`open`](Self::open) starts a fresh one and ends any
/// that was still going.
pub struct ContactFlow {
    provider: Arc<dyn ContactsProvider>,
    rt: Handle,
    inner: Mutex<Inner>,
    /// Counts the changes: the window is told that something moved, not what.
    version: watch::Sender<u64>,
}

impl ContactFlow {
    pub fn new(provider: Arc<dyn ContactsProvider>, rt: Handle) -> Arc<Self> {
        Arc::new(Self {
            provider,
            rt,
            inner: Mutex::new(Inner {
                state: AddState::initial(VerificationLevel::InPerson),
                generation: 0,
                aborted: true,
                session: None,
                chosen: VerificationLevel::InPerson,
                reverify_peer: None,
                target: None,
            }),
            version: watch::channel(0).0,
        })
    }

    /// Changes of the flow, for the host that tells the window.
    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.version.subscribe()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn notify(&self) {
        self.version.send_modify(|v| *v += 1);
    }

    fn core(&self) -> &dyn ContactsCore {
        self.provider.contacts()
    }

    pub fn view(&self) -> AddContactView {
        let i = self.lock();
        AddContactView {
            step: i.state.step(),
            total_steps: TOTAL_STEPS,
            reverify: i.reverify_peer.is_some(),
            target_name: i.target.clone(),
            state: i.state.clone(),
        }
    }

    // ------------------------------------------------------------ the course

    /// A fresh flow, from the first step, ended or not: `reverify_peer` is the contact to verify again
    /// (the screen says so, and a code of anybody else is refused). Looks the contact up, once.
    pub fn open(self: &Arc<Self>, reverify_peer: Option<String>) {
        let (gen, old) = {
            let mut i = self.lock();
            i.generation += 1;
            i.aborted = false;
            i.chosen = VerificationLevel::InPerson;
            i.state = AddState::initial(i.chosen);
            i.target = None;
            i.reverify_peer = reverify_peer.clone();
            (i.generation, i.session.take())
        };
        if let Some(id) = old {
            self.discard(id);
        }
        self.notify();
        if let Some(peer) = reverify_peer {
            let flow = self.clone();
            self.rt.spawn(async move {
                // The title stays generic if the contact cannot be read.
                if let Ok(c) = flow.core().contact(&peer).await {
                    let mut i = flow.lock();
                    if i.generation == gen {
                        i.target = Some(c.petname);
                        drop(i);
                        flow.notify();
                    }
                }
            });
        }
    }

    pub fn select_mode(&self, level: VerificationLevel) {
        let mut i = self.lock();
        if let AddState::ChooseMode { selected, checking } = &mut i.state {
            if !*checking {
                *selected = level;
                drop(i);
                self.notify();
            }
        }
    }

    /// "Continue" of step 1: the name this person presents is needed before anything else.
    pub fn continue_from_mode(self: &Arc<Self>) {
        let (gen, mode) = {
            let mut i = self.lock();
            let AddState::ChooseMode { selected, checking } = &mut i.state else {
                return;
            };
            if *checking {
                return;
            }
            let mode = *selected;
            *checking = true;
            i.chosen = mode;
            i.generation += 1;
            (i.generation, mode)
        };
        self.notify();
        let flow = self.clone();
        self.rt.spawn(async move {
            match flow.core().presented_name().await {
                Err(e) => flow.fail(gen, None, e, false),
                Ok(None) => flow.publish(
                    gen,
                    AddState::PresentedName {
                        mode,
                        invalid: false,
                        saving: false,
                        failure: None,
                    },
                ),
                Ok(Some(_)) => flow.publish(gen, Self::after_name(mode)),
            }
        });
    }

    /// Saves the name this person presents; the exchange goes on once the core stored it.
    pub fn save_presented_name(self: &Arc<Self>, raw: &str) {
        let (gen, mode, name) = {
            let mut i = self.lock();
            let AddState::PresentedName {
                mode,
                invalid,
                saving,
                failure,
            } = &mut i.state
            else {
                return;
            };
            if *saving {
                return;
            }
            let mode = *mode;
            let Some(name) = presented_name_submitted(raw) else {
                *invalid = true;
                drop(i);
                self.notify();
                return;
            };
            *invalid = false;
            *saving = true;
            *failure = None;
            i.generation += 1;
            (i.generation, mode, name)
        };
        self.notify();
        let flow = self.clone();
        self.rt.spawn(async move {
            match flow.core().set_presented_name(&name).await {
                Err(e) => flow.publish(
                    gen,
                    AddState::PresentedName {
                        mode,
                        invalid: false,
                        saving: false,
                        failure: Some(e),
                    },
                ),
                Ok(()) => flow.publish(gen, Self::after_name(mode)),
            }
        });
    }

    /// "I'm on a call": only now can a code be shown or typed in a remote exchange.
    pub fn confirm_live_call(&self) {
        let mut i = self.lock();
        if let AddState::LiveCall { mode } = i.state {
            i.generation += 1;
            i.state = AddState::ChooseRole { mode };
            drop(i);
            self.notify();
        }
    }

    /// "Show my code": this PC invites, the other person types or scans.
    pub fn show_my_code(self: &Arc<Self>) {
        let (gen, mode) = {
            let mut i = self.lock();
            let AddState::ChooseRole { mode } = i.state else {
                return;
            };
            i.generation += 1;
            i.state = AddState::Starting { mode };
            (i.generation, mode)
        };
        self.notify();
        let flow = self.clone();
        self.rt.spawn(async move {
            let made = match flow.core().start_invite(mode).await {
                Ok(view) => view,
                Err(e) => {
                    flow.fail_to_start(gen, mode, e);
                    return;
                }
            };
            let Some(id) = flow.adopt(gen, &made) else {
                return;
            };
            let Some(code) = made.code else {
                flow.fail(gen, Some(id), ContactFailure::Unexpected, false);
                return;
            };
            // A remote exchange has no QR code and no link: nothing of the kind reaches the screen,
            // whatever the session answers.
            let qr = if mode == VerificationLevel::InPerson {
                made.qr
            } else {
                None
            };
            flow.publish(
                gen,
                AddState::ShowCode {
                    mode,
                    code,
                    qr,
                    expires_at: made.expires_at,
                },
            );
            flow.drive(id, gen, mode).await;
        });
    }

    /// "Enter their code": the code is typed or pasted.
    pub fn enter_code(&self) {
        let mut i = self.lock();
        if let AddState::ChooseRole { mode } = i.state {
            i.generation += 1;
            i.state = AddState::EnterCode {
                mode,
                invalid: false,
                joining: false,
            };
            drop(i);
            self.notify();
        }
    }

    /// The code was typed. Nothing is joined unless the person pressed "Connect". The text is wiped
    /// from memory once the core has read it.
    pub fn submit_code(self: &Arc<Self>, text: Zeroizing<String>) {
        let (gen, mode) = {
            let mut i = self.lock();
            let AddState::EnterCode {
                mode,
                invalid,
                joining,
            } = &mut i.state
            else {
                return;
            };
            if *joining {
                return;
            }
            let mode = *mode;
            if text.trim().is_empty() {
                *invalid = true;
                drop(i);
                self.notify();
                return;
            }
            *invalid = false;
            *joining = true;
            i.generation += 1;
            (i.generation, mode)
        };
        self.notify();
        let flow = self.clone();
        self.rt.spawn(async move {
            let made = match flow.core().join(text.trim(), mode).await {
                Ok(view) => view,
                Err(ContactFailure::InvalidCode) => {
                    // A code or a link that cannot be read (a pairing code, a link of another relay...)
                    // consumed nothing: the person can fix it.
                    flow.publish(
                        gen,
                        AddState::EnterCode {
                            mode,
                            invalid: true,
                            joining: false,
                        },
                    );
                    return;
                }
                Err(e) => {
                    flow.fail_to_start(gen, mode, e);
                    return;
                }
            };
            drop(text);
            let Some(id) = flow.adopt(gen, &made) else {
                return;
            };
            flow.publish(gen, AddState::Connecting { mode });
            flow.drive(id, gen, mode).await;
        });
    }

    /// "Identical". `petname` is what the person calls the contact, `full_code_compared` their tick on
    /// "I compared all 20 digits". Nothing is sent to the core when the full code is required and not
    /// ticked.
    pub fn confirm(self: &Arc<Self>, petname: &str, full_code_compared: bool) {
        let Some(name) = petname_submitted(petname) else {
            return;
        };
        let (gen, id, current) = {
            let mut i = self.lock();
            let Some(id) = i.session.clone() else {
                return;
            };
            let AddState::Verify {
                full_code_required,
                notice,
                mode,
                ..
            } = &mut i.state
            else {
                return;
            };
            if *full_code_required && !full_code_compared {
                *notice = Some(ContactFailure::FullCodeRequired);
                drop(i);
                self.notify();
                return;
            }
            let (mode, current) = (*mode, i.state.clone());
            i.generation += 1;
            i.state = AddState::Confirming { mode };
            (i.generation, id, current)
        };
        self.notify();
        let flow = self.clone();
        self.rt.spawn(async move {
            match flow
                .core()
                .exchange_confirm(&id, Some(&name), full_code_compared)
                .await
            {
                Ok(()) => {}
                // The exchange survives this: the comparison stays, with the reason.
                Err(e @ ContactFailure::FullCodeRequired) => {
                    let mut back = current;
                    if let AddState::Verify { notice, .. } = &mut back {
                        *notice = Some(e);
                    }
                    flow.publish(gen, back);
                    return;
                }
                // The core kept this side's confirmation before the network failed and sends it
                // later: this side HAS confirmed, so it waits for the link.
                Err(ContactFailure::Network) => {}
                Err(e) => {
                    flow.fail(gen, Some(id), e, false);
                    return;
                }
            }
            let reverified = matches!(&current, AddState::Verify { reverify: true, .. })
                || flow.lock().reverify_peer.is_some();
            drop(current);
            match flow.core().exchange_await_done(&id).await {
                Err(e) => flow.fail(gen, Some(id), e, false),
                Ok(contact) => {
                    {
                        // The adapter released the session when the link was stored.
                        let mut i = flow.lock();
                        if i.generation == gen {
                            i.session = None;
                        }
                    }
                    flow.publish(
                        gen,
                        AddState::Done {
                            peer_space_id: contact.peer_space_id,
                            petname: contact.petname,
                            level: contact.level,
                            reverified,
                        },
                    );
                }
            }
        });
    }

    /// "Different": the codes do not match. Nothing was given to anybody; the exchange is closed.
    pub fn different(self: &Arc<Self>) {
        let (gen, id) = {
            let mut i = self.lock();
            if !matches!(i.state, AddState::Verify { .. }) {
                return;
            }
            i.generation += 1;
            (i.generation, i.session.clone())
        };
        self.fail(gen, id, ContactFailure::WrongCode, false);
    }

    /// The "Cancel" or the back: one step back, with any open session closed. `false` when there is
    /// nowhere to go back to (the window leaves). `true` and nothing done while this side's confirmation
    /// is out ([`AddState::Confirming`]).
    pub fn back(&self) -> bool {
        let old = {
            let mut i = self.lock();
            let target = match &i.state {
                AddState::ChooseMode { .. } | AddState::Done { .. } => return false,
                // This side's confirmation went out: back is ignored for the short wait, the "Cancel"
                // button and the close button still leave.
                AddState::Confirming { .. } => return true,
                AddState::PresentedName { .. }
                | AddState::LiveCall { .. }
                | AddState::ChooseRole { .. }
                | AddState::Failed { .. } => AddState::initial(i.chosen),
                AddState::EnterCode { .. }
                | AddState::Starting { .. }
                | AddState::ShowCode { .. }
                | AddState::Connecting { .. }
                | AddState::Verify { .. } => AddState::ChooseRole { mode: i.chosen },
            };
            i.generation += 1;
            i.state = target;
            i.session.take()
        };
        if let Some(id) = old {
            self.discard(id);
        }
        self.notify();
        true
    }

    /// "Try again" after a failure: from the start, so that the name and the live-call checks are made
    /// again.
    pub fn retry(&self) {
        let mut i = self.lock();
        if matches!(i.state, AddState::Failed { .. }) {
            i.generation += 1;
            i.state = AddState::initial(i.chosen);
            drop(i);
            self.notify();
        }
    }

    /// The screen is left (the tab changed, the window closed, the session locked): nothing is waited
    /// for any more, the open session is closed at the relay and what the state held (the codes, the QR
    /// code) is dropped.
    pub fn abort(&self) {
        let old = {
            let mut i = self.lock();
            i.aborted = true;
            i.generation += 1;
            i.state = AddState::initial(VerificationLevel::InPerson);
            i.target = None;
            i.reverify_peer = None;
            i.session.take()
        };
        if let Some(id) = old {
            self.discard(id);
        }
        self.notify();
    }

    // ------------------------------------------------------------ inside

    fn after_name(mode: VerificationLevel) -> AddState {
        if mode == VerificationLevel::Remote {
            AddState::LiveCall { mode }
        } else {
            AddState::ChooseRole { mode }
        }
    }

    fn stale(&self, gen: u64) -> bool {
        let i = self.lock();
        i.generation != gen || i.aborted
    }

    fn publish(&self, gen: u64, next: AddState) {
        let mut i = self.lock();
        if i.generation == gen && !i.aborted {
            i.state = next;
            drop(i);
            self.notify();
        }
    }

    /// Keeps the session that came back, or closes it at once if the person went back or left meanwhile.
    fn adopt(&self, gen: u64, made: &ExchangeView) -> Option<String> {
        let mut i = self.lock();
        if i.generation != gen || i.aborted {
            drop(i);
            self.discard(made.id.clone());
            return None;
        }
        i.session = Some(made.id.clone());
        Some(made.id.clone())
    }

    /// Closes a session at the relay without waiting (idempotent: closing one that is over does nothing).
    fn discard(&self, id: String) {
        let provider = self.provider.clone();
        self.rt.spawn(async move {
            provider.contacts().exchange_cancel(&id).await;
        });
    }

    /// Waits for the other person to say hello, then puts the comparison on screen.
    async fn drive(self: &Arc<Self>, id: String, gen: u64, mode: VerificationLevel) {
        let prompt = match self.core().exchange_await_peer(&id).await {
            Ok(p) => p,
            Err(e) => {
                self.fail(gen, Some(id), e, false);
                return;
            }
        };
        if self.stale(gen) {
            self.discard(id);
            return;
        }
        let reverify_peer = self.lock().reverify_peer.clone();
        if reverify_peer
            .as_deref()
            .is_some_and(|p| p != prompt.peer_space_id)
        {
            // Somebody else's code: the link being verified again is not touched, and nothing is confirmed.
            self.fail(gen, Some(id), ContactFailure::WrongCode, true);
            return;
        }
        // An existing contact keeps its name, whether or not this was opened for it (confirming with the
        // name they present would rename it). Not a contact (yet): the name they present is the start.
        let known = self
            .core()
            .contact(&prompt.peer_space_id)
            .await
            .ok()
            .map(|c| c.petname);
        let petname = petname_clamp(known.as_deref().unwrap_or(&prompt.display_name))
            .trim()
            .to_owned();
        self.publish(
            gen,
            AddState::Verify {
                mode,
                level: prompt.level,
                verification_code: prompt.verification_code,
                safety_code: prompt.safety_code,
                display_name: prompt.display_name,
                petname,
                reverify: prompt.reverify,
                full_code_required: prompt.full_code_required,
                notice: None,
            },
        );
    }

    /// A failure before any session exists. Without a name the person is asked for one; anything else
    /// ends the attempt.
    fn fail_to_start(&self, gen: u64, mode: VerificationLevel, reason: ContactFailure) {
        if reason == ContactFailure::PresentedNameRequired {
            self.publish(
                gen,
                AddState::PresentedName {
                    mode,
                    invalid: false,
                    saving: false,
                    failure: None,
                },
            );
        } else {
            self.fail(gen, None, reason, false);
        }
    }

    /// The attempt is over without a link: the session (when there is one) is closed again, and the
    /// reason is shown unless a newer action took over.
    fn fail(&self, gen: u64, open: Option<String>, reason: ContactFailure, other_person: bool) {
        if let Some(id) = open {
            {
                let mut i = self.lock();
                if i.session.as_deref() == Some(id.as_str()) {
                    i.session = None;
                }
            }
            self.discard(id);
        }
        self.publish(
            gen,
            AddState::Failed {
                reason,
                other_person,
            },
        );
    }
}

#[cfg(test)]
pub(crate) mod tests;
