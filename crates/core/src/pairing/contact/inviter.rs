//! The inviter (I) of a contact exchange: the person who shows the code (`spec/contacts-v1.md` §4).
//!
//! A pure state machine, with no network: the caller deposits the frames it returns and feeds the
//! frames it reads from the relay channel, in order. The synchronisation of the device set and the
//! channel happen before [`ContactInviter::start`]; registering the link at the relay happens after
//! [`ContactInviter::finish`].
//!
//! ```text
//! start()                -> commit frame, code                 AwaitShare
//! receive(share)         -> reveal frame                       AwaitJoinerHello
//! receive(joiner_hello)  -> prompt (SAS, safety code, level)   AwaitConfirmations
//! confirm()  +  receive(joiner_confirm)          (any order)
//! finish()               -> ContactOutcome                     Done
//! ```
//!
//! Frames arrive one at a time and in this order only: any other frame, a second copy of one, a bad
//! size, a bad version or a type above `0x06` is a failure, except frames after the last expected
//! one, which are ignored. Every failure wipes the secrets of the session.

use super::super::code::{check_channel_id, check_relay_authority, PairingCode};
use super::super::cpace::{self, Role, Share, POINT_LEN};
use super::super::entropy::Entropy;
use super::super::frame::{COMMIT_FRAME_LEN, SHARE_FRAME_LEN};
use super::super::session::{SessionKeys, SID_LEN};
use super::super::Sas;
use super::frame::{self, FrameKind};
use super::hello::{self, Own, ProofContext, ROLE_INVITER, ROLE_JOINER};
use super::session::{self, Confirmation};
use super::{
    normalize, ContactEvent, ContactOutcome, ContactPhase, ContactPresentation, ContactPrompt,
    ContactStep,
};
use crate::device::DeviceKeys;
use crate::error::{CoreError, Result};
use zeroize::Zeroizing;

/// Parameters of an invitation.
#[derive(Debug, Clone)]
pub struct ContactInviterParams {
    /// Authority of the relay the device already has, in lowercase ASCII (`relay.example.org`).
    pub relay_authority: String,
    /// The channel the relay just opened (`POST /v1/contacts/channels`).
    pub channel_id: String,
    /// What this person presents.
    pub presentation: ContactPresentation,
}

enum State {
    AwaitShare {
        share: Share,
    },
    AwaitJoinerHello {
        keys: SessionKeys,
        sas: Sas,
        yb: [u8; POINT_LEN],
    },
    AwaitConfirmations(Box<Confirmation>),
    /// The outcome was taken.
    Finished,
    Cancelled,
    Failed,
}

/// The inviter's side of a contact exchange.
pub struct ContactInviter {
    state: State,
    /// No frame received yet (another version there is `pairing_unsupported`).
    first: bool,
    sid: [u8; SID_LEN],
    ya: [u8; POINT_LEN],
    ada: Vec<u8>,
    adb: Vec<u8>,
    own: Own,
    code: Option<PairingCode>,
    commit_frame: Vec<u8>,
}

impl ContactInviter {
    /// Starts an invitation: draws the code, `sid` and the CPace share, and builds the `commit`
    /// frame. `keys` are those of the **presenting device** (the anchor): they sign the session
    /// proof, and must be the signer of `params.presentation.device_set`.
    ///
    /// The code must not be shown before the `commit` frame is deposited (`pairing-v1.md` §4.2).
    pub fn start(params: ContactInviterParams, keys: &DeviceKeys) -> Result<Self> {
        Self::start_with(params, keys, Entropy::os())
    }

    /// Entropy draw order: rank 1 (2 bytes), rank 2 (2 bytes), `sid` (16), `ya` (32).
    pub(super) fn start_with(
        params: ContactInviterParams,
        keys: &DeviceKeys,
        mut entropy: Entropy,
    ) -> Result<Self> {
        check_relay_authority(&params.relay_authority)?;
        check_channel_id(&params.channel_id)?;
        let own = Own::new(keys, params.presentation)?;
        let code = PairingCode::generate_with(&params.channel_id, &mut entropy)?;
        let sid = entropy.array::<SID_LEN>()?;
        let ci = session::channel_identifier(&params.relay_authority, &params.channel_id);
        let g = cpace::generator(code.prs().as_slice(), &ci, &sid);
        let share = Share::sample(&g, &mut entropy)?;
        let ya = *share.public();
        let commit = session::commitment(&sid, &ya);
        let mut payload = Vec::with_capacity(SID_LEN + commit.len());
        payload.extend_from_slice(&sid);
        payload.extend_from_slice(&commit);
        let commit_frame = frame::encode(FrameKind::Commit, &payload)?;
        debug_assert_eq!(commit_frame.len(), COMMIT_FRAME_LEN);
        Ok(Self {
            state: State::AwaitShare { share },
            first: true,
            sid,
            ya,
            ada: session::ad_inviter(),
            adb: session::ad_joiner(),
            own,
            code: Some(code),
            commit_frame,
        })
    }

    /// The phase of the sequence.
    pub fn phase(&self) -> ContactPhase {
        match &self.state {
            State::AwaitShare { .. } => ContactPhase::AwaitShare,
            State::AwaitJoinerHello { .. } => ContactPhase::AwaitJoinerHello,
            State::AwaitConfirmations(c) if c.is_done() => ContactPhase::Done,
            State::AwaitConfirmations(_) => ContactPhase::AwaitConfirmations,
            State::Finished => ContactPhase::Done,
            State::Cancelled => ContactPhase::Cancelled,
            State::Failed => ContactPhase::Failed,
        }
    }

    /// The code to show; `None` once the session ended. Secret. Its contact link is
    /// `code().link_for(LinkPurpose::Contact, authority)`.
    pub fn code(&self) -> Option<&PairingCode> {
        self.code.as_ref()
    }

    /// The first frame to deposit in the channel, before the code is shown.
    pub fn commit_frame(&self) -> &[u8] {
        &self.commit_frame
    }

    /// What to show the user, once the joiner's hello was verified.
    pub fn prompt(&self) -> Option<&ContactPrompt> {
        match &self.state {
            State::AwaitConfirmations(c) => Some(c.prompt()),
            _ => None,
        }
    }

    /// Handles the next frame read from the channel (the other side's messages, in index order).
    ///
    /// On error the session is over: wipe, close the channel, create a new one. The error is
    /// `pairing_failed` whatever the cause, except `pairing_unsupported` (another version in the
    /// first frame, or a critical field), `self_link`, `device_set_too_large` and operational errors.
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
            (State::AwaitShare { share }, FrameKind::Share) => {
                self.on_share(share, frame.len(), payload)
            }
            (State::AwaitJoinerHello { keys, sas, yb }, FrameKind::JoinerHello) => {
                self.on_joiner_hello(keys, sas, yb, payload)
            }
            (State::AwaitConfirmations(mut c), FrameKind::JoinerConfirm)
                if c.expects(FrameKind::JoinerConfirm) =>
            {
                c.on_peer_confirm(payload)?;
                self.state = State::AwaitConfirmations(c);
                Ok(ContactStep {
                    send: None,
                    event: ContactEvent::PeerConfirmed,
                })
            }
            // A frame of another type, or a second copy of one already received.
            _ => Err(CoreError::PairingFailed),
        }
    }

    /// `Yb` received; derive the keys and reveal `Ya` with the inviter's `ContactHello`.
    fn on_share(&mut self, share: Share, frame_len: usize, payload: &[u8]) -> Result<ContactStep> {
        if frame_len != SHARE_FRAME_LEN {
            return Err(CoreError::PairingFailed);
        }
        let yb: [u8; POINT_LEN] = payload.try_into().map_err(|_| CoreError::PairingFailed)?;
        // decode(Yb) failing or K = I aborts here, as a wrong code does later.
        let isk = share.finish(Role::Initiator, &yb, &self.sid, &self.ada, &self.adb)?;
        let (keys, sas) = session::derive(&isk)?;
        let ctx = ProofContext {
            sid: self.sid,
            ya: self.ya,
            yb,
            sender_role: ROLE_INVITER,
        };
        let body = Zeroizing::new(self.own.encode_hello(&ctx, self.own.reverify())?);
        let boxed = frame::seal_body(&keys, FrameKind::Reveal, &self.sid, &body)?;
        let mut reveal = Vec::with_capacity(POINT_LEN + boxed.len());
        reveal.extend_from_slice(&self.ya);
        reveal.extend_from_slice(&boxed);
        let reveal = frame::encode(FrameKind::Reveal, &reveal)?;
        self.state = State::AwaitJoinerHello { keys, sas, yb };
        Ok(ContactStep {
            send: Some(reveal),
            event: ContactEvent::Revealed,
        })
    }

    /// Open `joiner_hello`. A failure to open is a wrong code (`pairing-v1.md` §11.1).
    fn on_joiner_hello(
        &mut self,
        keys: SessionKeys,
        sas: Sas,
        yb: [u8; POINT_LEN],
        payload: &[u8],
    ) -> Result<ContactStep> {
        let body = frame::open_body(&keys, FrameKind::JoinerHello, &self.sid, payload)?;
        let ctx = ProofContext {
            sid: self.sid,
            ya: self.ya,
            yb,
            sender_role: ROLE_JOINER,
        };
        let peer = hello::decode_hello(&body, &self.own.space_id(), &ctx)?;
        self.state = State::AwaitConfirmations(Box::new(Confirmation::settle(
            keys, self.sid, true, &self.own, peer, sas,
        )));
        Ok(ContactStep {
            send: None,
            event: ContactEvent::PeerHello,
        })
    }

    /// The user on this device compared the codes and confirmed. Returns the confirm frame to
    /// deposit. Only valid once the joiner said hello.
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

    /// Takes the result once both confirm frames were sent and received. The code and the
    /// verification codes are erased: the session is over.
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

    /// The user refused (codes differ, "Cancel", back) or left the screen: wipes the session.
    /// Close the channel afterwards.
    pub fn cancel(&mut self) {
        self.state = State::Cancelled;
        self.wipe();
    }

    /// Erases what the session must not outlive.
    fn wipe(&mut self) {
        self.code = None;
        self.own.wipe();
    }
}

fn ignored() -> ContactStep {
    ContactStep {
        send: None,
        event: ContactEvent::Ignored,
    }
}

impl std::fmt::Debug for ContactInviter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContactInviter")
            .field("phase", &self.phase())
            .finish_non_exhaustive()
    }
}
