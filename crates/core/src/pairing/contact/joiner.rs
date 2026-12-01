//! The joiner (J) of a contact exchange: the person who types or scans the code
//! (`spec/contacts-v1.md` §4).
//!
//! Unlike a pairing joiner, J **already has a space** on the same relay (it presents a device set
//! signed by its own anchor), and it receives no key: the exchange ends with two pins, not with a
//! batch. A pure state machine, with no network (see `inviter`).
//!
//! ```text
//! receive(commit)   -> share frame                              AwaitReveal
//! receive(reveal)   -> joiner_hello frame, prompt               AwaitConfirmations
//! confirm()  +  receive(inviter_confirm)          (any order)
//! finish()          -> ContactOutcome                           Done
//! ```
//!
//! Frames arrive one at a time and in this order only; every failure wipes the session and is
//! `pairing_failed` whatever the cause (engagement, invalid point, key confirmation, hello), so a
//! wrong code is not an oracle.

use zeroize::{Zeroize, Zeroizing};

use super::super::code::{check_relay_authority, PairingCode};
use super::super::cpace::{self, Role, Share, POINT_LEN};
use super::super::entropy::Entropy;
use super::super::frame::{COMMIT_FRAME_LEN, TAG_LEN};
use super::super::session::SID_LEN;
use super::frame::{self, FrameKind};
use super::hello::{self, Own, ProofContext, ROLE_INVITER, ROLE_JOINER};
use super::session::{self, Confirmation};
use super::{
    normalize, ContactEvent, ContactOutcome, ContactPhase, ContactPresentation, ContactPrompt,
    ContactStep,
};
use crate::device::DeviceKeys;
use crate::error::{CoreError, Result};

/// Parameters of a joining session.
#[derive(Debug, Clone)]
pub struct ContactJoinerParams {
    /// Authority of the relay the device **already has**. A link or a QR code that names another
    /// relay is refused when it is read (`PairingCode::from_link_for`), before this machine exists.
    pub relay_authority: String,
    /// The code, read locally.
    pub code: PairingCode,
    /// What this person presents.
    pub presentation: ContactPresentation,
}

enum State {
    AwaitCommit,
    AwaitReveal {
        sid: [u8; SID_LEN],
        commit: [u8; 32],
        share: Share,
    },
    AwaitConfirmations(Box<Confirmation>),
    /// The outcome was taken.
    Finished,
    Cancelled,
    Failed,
}

/// The joiner's side of a contact exchange.
pub struct ContactJoiner {
    state: State,
    /// No frame received yet (another version there is `pairing_unsupported`).
    first: bool,
    prs: Zeroizing<[u8; 4]>,
    ci: Vec<u8>,
    ada: Vec<u8>,
    adb: Vec<u8>,
    own: Own,
    entropy: Entropy,
}

impl ContactJoiner {
    /// Starts joining with the code read by the user. `keys` are those of the **presenting
    /// device** (the anchor): they sign the session proof, and must be the signer of
    /// `params.presentation.device_set`.
    pub fn new(params: ContactJoinerParams, keys: &DeviceKeys) -> Result<Self> {
        Self::new_with(params, keys, Entropy::os())
    }

    /// Entropy draw order: `yb` (32 bytes), when `commit` is received.
    pub(super) fn new_with(
        params: ContactJoinerParams,
        keys: &DeviceKeys,
        entropy: Entropy,
    ) -> Result<Self> {
        check_relay_authority(&params.relay_authority)?;
        let own = Own::new(keys, params.presentation)?;
        Ok(Self {
            state: State::AwaitCommit,
            first: true,
            prs: params.code.prs(),
            ci: session::channel_identifier(&params.relay_authority, params.code.channel_id()),
            ada: session::ad_inviter(),
            adb: session::ad_joiner(),
            own,
            entropy,
        })
    }

    /// The phase of the sequence.
    pub fn phase(&self) -> ContactPhase {
        match &self.state {
            State::AwaitCommit => ContactPhase::AwaitCommit,
            State::AwaitReveal { .. } => ContactPhase::AwaitReveal,
            State::AwaitConfirmations(c) if c.is_done() => ContactPhase::Done,
            State::AwaitConfirmations(_) => ContactPhase::AwaitConfirmations,
            State::Finished => ContactPhase::Done,
            State::Cancelled => ContactPhase::Cancelled,
            State::Failed => ContactPhase::Failed,
        }
    }

    /// What to show the user, once the inviter's hello was verified.
    pub fn prompt(&self) -> Option<&ContactPrompt> {
        match &self.state {
            State::AwaitConfirmations(c) => Some(c.prompt()),
            _ => None,
        }
    }

    /// Handles the next frame read from the channel (the inviter's messages, in index order).
    ///
    /// On error the session is over: wipe and close the channel. The error is `pairing_failed`
    /// whatever the cause, except `pairing_unsupported` (another version in the first frame, or a
    /// critical field), `self_link`, `device_set_too_large` and operational errors.
    pub fn receive(&mut self, frame: &[u8]) -> Result<ContactStep> {
        let first = std::mem::replace(&mut self.first, false);
        let state = std::mem::replace(&mut self.state, State::Failed);
        match self.receive_in(state, frame, first) {
            Ok(step) => Ok(step),
            Err(e) => {
                if !matches!(self.state, State::Cancelled) {
                    self.state = State::Failed;
                }
                self.wipe();
                Err(normalize(e))
            }
        }
    }

    fn receive_in(&mut self, state: State, frame: &[u8], first: bool) -> Result<ContactStep> {
        match state {
            State::AwaitConfirmations(c) if c.is_done() => {
                self.state = State::AwaitConfirmations(c);
                return Ok(ignored());
            }
            State::Finished => {
                self.state = State::Finished;
                return Ok(ignored());
            }
            State::Cancelled => {
                self.state = State::Cancelled;
                return Err(CoreError::PairingCancelled);
            }
            State::Failed => return Err(CoreError::PairingFailed),
            _ => {}
        }
        let (kind, payload) = frame::split(frame, first)?;
        let kind = FrameKind::from_byte(kind).ok_or(CoreError::PairingFailed)?;
        match (state, kind) {
            (State::AwaitCommit, FrameKind::Commit) => self.on_commit(frame.len(), payload),
            (State::AwaitReveal { sid, commit, share }, FrameKind::Reveal) => {
                self.on_reveal(sid, commit, share, payload)
            }
            (State::AwaitConfirmations(mut c), FrameKind::InviterConfirm)
                if c.expects(FrameKind::InviterConfirm) =>
            {
                c.on_peer_confirm(payload)?;
                self.state = State::AwaitConfirmations(c);
                Ok(ContactStep {
                    send: None,
                    event: ContactEvent::PeerConfirmed,
                })
            }
            // Any other frame, a second copy of one already received, and every type above 0x06.
            _ => Err(CoreError::PairingFailed),
        }
    }

    /// `commit` received; derive the generator with its `sid` and answer with `Yb`.
    fn on_commit(&mut self, frame_len: usize, payload: &[u8]) -> Result<ContactStep> {
        if frame_len != COMMIT_FRAME_LEN {
            return Err(CoreError::PairingFailed);
        }
        let (sid, commit) = payload.split_at(SID_LEN);
        let sid: [u8; SID_LEN] = sid.try_into().map_err(|_| CoreError::PairingFailed)?;
        let commit: [u8; 32] = commit.try_into().map_err(|_| CoreError::PairingFailed)?;
        let g = cpace::generator(self.prs.as_slice(), &self.ci, &sid);
        // The password is not needed any more.
        self.prs.zeroize();
        let share = Share::sample(&g, &mut self.entropy)?;
        let reply = frame::encode(FrameKind::Share, share.public())?;
        self.state = State::AwaitReveal { sid, commit, share };
        Ok(ContactStep {
            send: Some(reply),
            event: ContactEvent::Shared,
        })
    }

    /// `reveal` received. Everything that can go wrong here is "wrong code".
    fn on_reveal(
        &mut self,
        sid: [u8; SID_LEN],
        commit: [u8; 32],
        share: Share,
        payload: &[u8],
    ) -> Result<ContactStep> {
        if payload.len() < POINT_LEN + TAG_LEN {
            return Err(CoreError::PairingFailed);
        }
        let (ya, boxed) = payload.split_at(POINT_LEN);
        let ya: [u8; POINT_LEN] = ya.try_into().map_err(|_| CoreError::PairingFailed)?;
        // The engagement: the inviter reveals the `Ya` it committed to, not another one.
        if session::commitment(&sid, &ya) != commit {
            return Err(CoreError::PairingFailed);
        }
        // decode(Ya) failing or K = I aborts inside `finish`.
        let isk = share.finish(Role::Responder, &ya, &sid, &self.ada, &self.adb)?;
        let (keys, sas) = session::derive(&isk)?;
        // The first box is the key confirmation: it opens only if the inviter holds the same ISK.
        let body = frame::open_body(&keys, FrameKind::Reveal, &sid, boxed)?;
        let yb = *share.public();
        let peer_ctx = ProofContext {
            sid,
            ya,
            yb,
            sender_role: ROLE_INVITER,
        };
        let peer = hello::decode_hello(&body, &self.own.space_id(), &peer_ctx)?;
        let own_ctx = ProofContext {
            sender_role: ROLE_JOINER,
            ..peer_ctx
        };
        // Re-verification is judged from the links this device has, now that the peer is known.
        let reverify = self.own.reverify_toward(&peer.space_id, &peer.anchor);
        let reply_body = Zeroizing::new(self.own.encode_hello(&own_ctx, reverify)?);
        let boxed = frame::seal_body(&keys, FrameKind::JoinerHello, &sid, &reply_body)?;
        let reply = frame::encode(FrameKind::JoinerHello, &boxed)?;
        self.state = State::AwaitConfirmations(Box::new(Confirmation::settle(
            keys, sid, false, &self.own, peer, sas,
        )));
        Ok(ContactStep {
            send: Some(reply),
            event: ContactEvent::PeerHello,
        })
    }

    /// The user on this device compared the codes and confirmed. Returns the confirm frame to
    /// deposit. Only valid once the inviter's hello was verified.
    ///
    /// `full_code_compared` says that the user compared the **full** safety code with the other
    /// person; it is required (`full_code_required`, and the session stays usable) when
    /// [`ContactPrompt::full_code_required`] is set, i.e. for a remote re-verification.
    pub fn confirm(&mut self, full_code_compared: bool) -> Result<ContactStep> {
        match &mut self.state {
            State::AwaitConfirmations(c) => {
                let frame = c.confirm(full_code_compared)?;
                Ok(ContactStep {
                    send: Some(frame),
                    event: ContactEvent::Confirmed,
                })
            }
            _ => Err(CoreError::input("no contact waiting for confirmation")),
        }
    }

    /// Takes the result once both confirm frames were sent and received.
    pub fn finish(&mut self) -> Result<ContactOutcome> {
        let outcome = match &mut self.state {
            State::AwaitConfirmations(c) => c.take_outcome().ok_or_else(|| {
                CoreError::input("the exchange is not confirmed on both sides yet")
            })?,
            _ => return Err(CoreError::input("the exchange is not confirmed yet")),
        };
        self.state = State::Finished;
        self.wipe();
        Ok(outcome)
    }

    /// The user refused ("they are different", "Cancel", back): wipes the session. Close the
    /// channel afterwards.
    pub fn cancel(&mut self) {
        self.state = State::Cancelled;
        self.wipe();
    }

    /// Erases what the session must not outlive.
    fn wipe(&mut self) {
        self.prs.zeroize();
        self.own.wipe();
    }
}

fn ignored() -> ContactStep {
    ContactStep {
        send: None,
        event: ContactEvent::Ignored,
    }
}

impl std::fmt::Debug for ContactJoiner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContactJoiner")
            .field("phase", &self.phase())
            .finish_non_exhaustive()
    }
}
