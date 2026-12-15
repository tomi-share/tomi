//! `GET /v1/ws`: the doorbell (`api-v1.md` §5). The socket carries no data, only `wake`
//! messages telling a device to read the log. The first message authenticates (no token in
//! the URL, ever).

use std::collections::VecDeque;
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, Utf8Bytes, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts, Request, State};
use axum::response::Response;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::error::{ApiError, ApiResult, Code};
use crate::gate::{gate, lookup_session, Auth, Ctx, Gate, Rl};
use crate::hub::{close, Down};
use crate::push::Urgency;
use crate::spaces::Route;
use crate::state::AppState;
use crate::store;
use crate::wire::ts_format;

/// Largest text message accepted from a client (§5.1).
const MAX_MESSAGE: usize = 4096;

/// `GET /v1/ws`: the upgrade. The per-IP limit and the existence of a space on the relay are
/// checked before the upgrade; the credential, which also designates the space, is checked
/// afterwards, in the first message.
pub async fn upgrade(State(st): State<AppState>, req: Request) -> ApiResult<Response> {
    let g = Gate {
        ip: &[Rl::IpWs],
        space: true,
        auth: Auth::None,
        dev: &[],
    };
    let (ctx, _body) = gate(&st, req, g).await?;
    let Ctx { mut parts, .. } = ctx;
    let ws = WebSocketUpgrade::from_request_parts(&mut parts, &())
        .await
        .map_err(|_| ApiError::bad_request("A WebSocket upgrade is expected."))?;
    Ok(ws
        .max_message_size(4 * MAX_MESSAGE)
        .max_frame_size(4 * MAX_MESSAGE)
        .on_upgrade(move |socket| connection(st, socket)))
}

fn close_message(code: u16, reason: &'static str) -> Message {
    Message::Close(Some(CloseFrame {
        code,
        reason: Utf8Bytes::from_static(reason),
    }))
}

/// Sends a close frame, then waits a moment for the peer's answer so the frame is not lost
/// to a reset.
async fn finish(socket: &mut WebSocket, code: u16, reason: &'static str) {
    let _ = socket.send(close_message(code, reason)).await;
    let _ = tokio::time::timeout(Duration::from_millis(500), async {
        while let Some(Ok(_)) = socket.recv().await {}
    })
    .await;
}

/// Closes a connection on the hub's order and tells the one who asked once the frame is written.
async fn close_connection(
    socket: &mut WebSocket,
    code: u16,
    reason: &'static str,
    ack: Option<tokio::sync::oneshot::Sender<()>>,
) {
    let _ = socket.send(close_message(code, reason)).await;
    if let Some(a) = ack {
        let _ = a.send(());
    }
    let _ = tokio::time::timeout(Duration::from_millis(500), async {
        while let Some(Ok(_)) = socket.recv().await {}
    })
    .await;
}

/// The close code and text for an authentication failure (§5.4). `unavailable` (the space of
/// the session is pending, or its database is closed) is `1013 try_again_later`: neither
/// "unknown" nor "gone".
fn auth_failure(e: &ApiError) -> (u16, &'static str) {
    match e.code {
        Code::SessionExpired => (close::SESSION_EXPIRED, "session_expired"),
        Code::Revoked => (close::REVOKED, "revoked"),
        Code::Unavailable => (close::TRY_AGAIN_LATER, "try_again_later"),
        _ => (close::UNAUTHORIZED, "unauthorized"),
    }
}

/// The messages of a connection that the device has not confirmed yet (§5.3). A socket that looks
/// open may lead to a phone that is gone: a `wake` written to it is lost without an error. So a
/// ping follows each message, with a number in its payload that the pong brings back (RFC 6455
/// §5.5.3). A client answers it only once it has read what came before.
#[derive(Default)]
struct Unconfirmed {
    /// Number of the last message, the payload of every ping (the heartbeat's too: a device may
    /// answer only the latest ping).
    last: u64,
    waiting: VecDeque<(u64, Instant, Urgency)>,
}

impl Unconfirmed {
    fn add(&mut self, deadline: Instant, push: Urgency) {
        self.last += 1;
        self.waiting.push_back((self.last, deadline, push));
    }

    fn ping(&self) -> Message {
        Message::Ping(self.last.to_be_bytes().to_vec().into())
    }

    /// A pong: everything up to its number was read. Any other payload confirms nothing.
    fn confirm(&mut self, payload: &[u8]) {
        if let Ok(n) = <[u8; 8]>::try_from(payload).map(u64::from_be_bytes) {
            // A number never sent is not an answer to a ping of this connection.
            if n <= self.last {
                self.waiting.retain(|(id, _, _)| *id > n);
            }
        }
    }

    fn deadline(&self) -> Option<Instant> {
        self.waiting.front().map(|(_, at, _)| *at)
    }

    /// The push that replaces all that is not confirmed; nothing waits any more.
    fn take(&mut self) -> Option<Urgency> {
        self.waiting.drain(..).map(|(_, _, push)| push).max()
    }
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(t) => tokio::time::sleep_until(t).await,
        None => std::future::pending().await,
    }
}

async fn connection(st: AppState, mut socket: WebSocket) {
    // 1. The first message, within the time allowed.
    let first = tokio::time::timeout(st.timing.ws_auth_timeout, socket.recv()).await;
    let token = match first {
        Err(_) => return finish(&mut socket, close::UNAUTHORIZED, "unauthorized").await,
        Ok(None | Some(Err(_))) => return,
        Ok(Some(Ok(Message::Text(t)))) if t.as_str().len() <= MAX_MESSAGE => {
            match serde_json::from_str::<Value>(t.as_str()) {
                Ok(v) if v["type"] == "auth" => v["token"].as_str().map(str::to_owned),
                _ => None,
            }
        }
        Ok(Some(Ok(Message::Close(_)))) => return,
        Ok(Some(Ok(_))) => {
            return finish(&mut socket, close::PROTOCOL_ERROR, "protocol_error").await
        }
    };
    let Some(token) = token else {
        return finish(&mut socket, close::PROTOCOL_ERROR, "protocol_error").await;
    };

    // 2. The token is validated like a REST request.
    let now = st.now();
    let (space, dev, expires_at) = match lookup_session(&st, &token, now).await {
        Ok((space, dev, expires_at, _)) => (space, dev, expires_at),
        Err(e) => {
            let (code, reason) = auth_failure(&e);
            return finish(&mut socket, code, reason).await;
        }
    };
    let head = space
        .db
        .read(|tx| Ok(store::require_space(tx)?.last_seq))
        .await
        .unwrap_or(0);
    let (conn_id, mut rx) = st.hub.register(&dev.device_id);
    // A deletion unregisters the space (pending), and closes the sockets of its devices with
    // `4004` only once the space is gone for good. A connection registered after the session
    // was looked up looks again: pending is `1013` (the deletion may still fail), gone for good
    // is `4004` (it may have missed the closing), registered goes on.
    match st.spaces.route_space(&space.id) {
        Route::Live(_) => {}
        Route::Pending => {
            st.hub.unregister(&dev.device_id, conn_id);
            return finish(&mut socket, close::TRY_AGAIN_LATER, "try_again_later").await;
        }
        Route::Unknown => {
            st.hub.unregister(&dev.device_id, conn_id);
            return finish(&mut socket, close::SPACE_RESET, "space_reset").await;
        }
    }
    let ready =
        json!({ "type": "ready", "head_seq": head, "session_expires_at": ts_format(expires_at) });
    if socket
        .send(Message::Text(ready.to_string().into()))
        .await
        .is_err()
    {
        st.hub.unregister(&dev.device_id, conn_id);
        push_what_is_left(&st, &dev.device_id, &mut Unconfirmed::default(), &mut rx);
        return;
    }

    // 3. The doorbell loop.
    let remaining = Duration::from_millis(u64::try_from(expires_at - st.now()).unwrap_or(0));
    let expiry = tokio::time::sleep(remaining);
    tokio::pin!(expiry);
    let mut ping = tokio::time::interval_at(
        Instant::now() + st.timing.ws_ping_interval,
        st.timing.ws_ping_interval,
    );
    let mut pong_deadline: Option<Instant> = None;
    let mut unconfirmed = Unconfirmed::default();
    loop {
        tokio::select! {
            msg = socket.recv() => match msg {
                None | Some(Err(_) | Ok(Message::Close(_))) => break,
                Some(Ok(Message::Pong(payload))) => {
                    pong_deadline = None;
                    unconfirmed.confirm(&payload);
                }
                Some(Ok(Message::Ping(_))) => {}
                Some(Ok(Message::Text(t))) => {
                    // After `ready`, client messages are ignored (reserved), but not unbounded.
                    if t.as_str().len() > MAX_MESSAGE {
                        finish(&mut socket, close::PROTOCOL_ERROR, "protocol_error").await;
                        break;
                    }
                }
                Some(Ok(Message::Binary(_))) => {
                    finish(&mut socket, close::PROTOCOL_ERROR, "protocol_error").await;
                    break;
                }
            },
            down = rx.recv() => match down {
                None => break,
                Some(first @ (Down::Wake { .. } | Down::Inbox { .. })) => {
                    // Several wake-ups already waiting are merged into one of each kind; a close that
                    // arrives meanwhile is kept and done right after.
                    let (mut wake, mut inbox, mut closing) = (None::<(i64, bool)>, None::<i64>, None);
                    let mut push = None::<Urgency>;
                    let mut next = Some(first);
                    while let Some(m) = next.take() {
                        match m {
                            Down::Wake { seq, ring, push: p } => {
                                wake = Some(wake.map_or((seq, ring), |(s, r)| (s.max(seq), r | ring)));
                                push = push.max(p);
                            }
                            Down::Inbox { seq, push: p } => {
                                inbox = Some(inbox.map_or(seq, |s| s.max(seq)));
                                push = push.max(Some(p));
                            }
                            close @ Down::Close { .. } => {
                                closing = Some(close);
                                break;
                            }
                        }
                        next = rx.try_recv().ok();
                    }
                    if let Some(p) = push {
                        unconfirmed.add(Instant::now() + st.timing.ws_confirm_timeout, p);
                    }
                    let mut dead = false;
                    if let Some((seq, ring)) = wake {
                        let m = json!({ "type": "wake", "seq": seq, "ring": ring });
                        dead = socket.send(Message::Text(m.to_string().into())).await.is_err();
                    }
                    if let (false, Some(seq)) = (dead, inbox) {
                        let m = json!({ "type": "inbox", "seq": seq });
                        dead = socket.send(Message::Text(m.to_string().into())).await.is_err();
                    }
                    if !dead && push.is_some() {
                        dead = socket.send(unconfirmed.ping()).await.is_err();
                    }
                    if dead {
                        break;
                    }
                    if let Some(Down::Close { code, reason, ack }) = closing {
                        close_connection(&mut socket, code, reason, ack).await;
                        break;
                    }
                }
                Some(Down::Close { code, reason, ack }) => {
                    close_connection(&mut socket, code, reason, ack).await;
                    break;
                }
            },
            _ = ping.tick() => {
                if socket.send(unconfirmed.ping()).await.is_err() {
                    break;
                }
                pong_deadline.get_or_insert(Instant::now() + st.timing.ws_pong_timeout);
            }
            () = sleep_until(pong_deadline) => {
                // No answer to the ping: the connection is dead; drop it without a handshake.
                break;
            }
            () = sleep_until(unconfirmed.deadline()) => {
                // Probably dead, or a client busy with a long sync: the push goes out, and the
                // heartbeat alone decides whether the connection is dropped.
                if let Some(urgency) = unconfirmed.take() {
                    st.push.notify_unconfirmed(&dev.device_id, urgency);
                }
            }
            () = &mut expiry => {
                finish(&mut socket, close::SESSION_EXPIRED, "session_expired").await;
                break;
            }
        }
    }
    st.hub.unregister(&dev.device_id, conn_id);
    push_what_is_left(&st, &dev.device_id, &mut unconfirmed, &mut rx);
}

/// After a connection ended and left the hub: what the device did not confirm, or what still waited
/// to be written, is pushed, unless the device is already back on another connection (it catches up
/// by itself after `ready`).
fn push_what_is_left(
    st: &AppState,
    device: &str,
    unconfirmed: &mut Unconfirmed,
    rx: &mut mpsc::UnboundedReceiver<Down>,
) {
    let mut push = unconfirmed.take();
    while let Ok(m) = rx.try_recv() {
        push = push.max(match m {
            Down::Wake { push, .. } => push,
            Down::Inbox { push, .. } => Some(push),
            Down::Close { .. } => None,
        });
    }
    if let Some(urgency) = push {
        st.push.notify(device, urgency);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pong_of(u: &Unconfirmed) -> Vec<u8> {
        match u.ping() {
            Message::Ping(p) => p.to_vec(),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn a_pong_confirms_what_was_sent_before_its_ping_and_nothing_after() {
        let mut u = Unconfirmed::default();
        let at = Instant::now();
        u.confirm(&pong_of(&u));
        u.add(at, Urgency::High);
        let first = pong_of(&u);
        u.add(at, Urgency::Normal);
        u.confirm(&first);
        assert_eq!(
            u.take(),
            Some(Urgency::Normal),
            "the second one still waits"
        );
        assert_eq!((u.take(), u.deadline()), (None, None), "pushed once");
        u.add(at, Urgency::High);
        let last = pong_of(&u);
        u.confirm(&last);
        assert_eq!(u.take(), None);
    }

    #[test]
    fn a_pong_that_answers_no_ping_confirms_nothing() {
        let mut u = Unconfirmed::default();
        u.add(Instant::now(), Urgency::High);
        u.confirm(b"");
        u.confirm(b"hello");
        u.confirm(&u64::MAX.to_be_bytes());
        assert_eq!(u.take(), Some(Urgency::High));
    }
}
