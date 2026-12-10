//! Contacts: links, device sets, deposits and the inbox (`api-v1.md` §4.15, `spec/contacts-v1.md`).
//!
//! The relay stays blind: it moves sealed offers and opaque blobs between two spaces and enforces
//! the state machine and the budgets. Everything that touches **two** spaces runs in one blocking
//! closure under the relay-wide contact lock (`Spaces::contact_lock`), opens one database at a time
//! and never nests transactions (§4.15.8). The routes answer `404` like an unknown path while the
//! feature is off.

use std::collections::BTreeSet;
use std::io::SeekFrom;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, Request, State};
use axum::http::header::{
    ACCEPT_RANGES, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, RANGE,
    TRANSFER_ENCODING,
};
use axum::http::{HeaderValue, Method, StatusCode};
use axum::response::Response;
use futures_util::StreamExt;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_util::io::ReaderStream;
use tomi_core::contacts::{MAX_OFFER_BLOBS, MAX_OFFER_FILES};
use tomi_core::{encrypted_attachment_len, DeviceSet, MAX_PAYLOAD_LEN};

use super::blobs::{parse_range, Window};
use super::{empty, json};
use crate::blobstore;
use crate::db::{lock, Tx};
use crate::error::{ApiError, ApiResult, Code};
use crate::gate::{gate, Dev, Gate, Rl};
use crate::input::{has_media_type, json_body};
use crate::spaces::{Space, SpaceId};
use crate::state::AppState;
use crate::store;
use crate::wire::{self, sha256, ts_format, uuid_format};

const LEASE_MAX_MS: i64 = 2 * 3_600_000;
const CLOSED_WINDOW_MS: i64 = 48 * 3_600_000;
const OFFER_MAGIC: &[u8; 4] = b"TOFR";
const RECIPIENT_ENTRY: usize = 136;
const MAX_RECIPIENTS: usize = 20;

/// Bytes reserved or attached in the inbox of one space (a missing table counts as nothing).
pub fn inbox_bytes(conn: &Connection) -> u64 {
    conn.query_row("SELECT COALESCE(SUM(size), 0) FROM inbox_blobs", [], |r| {
        r.get::<_, i64>(0)
    })
    .map(|n| u64::try_from(n).unwrap_or(0))
    .unwrap_or(0)
}

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

/// Feature off: the route does not exist.
fn enabled(st: &AppState) -> ApiResult<()> {
    if st.contacts_on() {
        Ok(())
    } else {
        Err(ApiError::not_found())
    }
}

fn parse_peer(s: &str) -> ApiResult<SpaceId> {
    wire::uuid_parse(s)
        .ok_or_else(|| ApiError::field("/peer_space_id", "expected a lowercase hyphenated UUID"))
}

fn parse_id(s: &str, field: &str) -> ApiResult<[u8; 16]> {
    wire::uuid_parse(s)
        .ok_or_else(|| ApiError::field(field, "expected a lowercase hyphenated UUID"))
}

/// Runs `f` on the blocking pool under the contact lock.
async fn locked<R, F>(st: &AppState, f: F) -> ApiResult<R>
where
    R: Send + 'static,
    F: FnOnce(&AppState) -> ApiResult<R> + Send + 'static,
{
    let st = Arc::clone(st);
    tokio::task::spawn_blocking(move || {
        let _guard = st.spaces.contact_lock();
        f(&st)
    })
    .await
    .map_err(|e| ApiError::internal(format!("blocking task: {e}")))?
}

fn inbox_dir(space: &Space) -> std::path::PathBuf {
    space.dir.join("inbox")
}

fn inbox_path(space: &Space, id: &[u8; 16]) -> std::path::PathBuf {
    blobstore::path(&inbox_dir(space), id)
}

/// Creates `inbox/` and the shard of a blob below a space directory that must already exist.
fn ensure_inbox_parent(space: &Space, id: &[u8; 16]) -> std::io::Result<std::path::PathBuf> {
    match std::fs::create_dir(inbox_dir(space)) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let path = inbox_path(space, id);
    blobstore::ensure_parent(&path)?;
    Ok(path)
}

fn unlink(space: &Space, ids: &[[u8; 16]]) {
    for id in ids {
        let _ = std::fs::remove_file(inbox_path(space, id));
    }
}

struct LinkRow {
    own_anchor: Vec<u8>,
    peer_anchor: Vec<u8>,
    generation: i64,
    registered: bool,
}

fn link_row(conn: &Connection, peer: &SpaceId) -> ApiResult<Option<LinkRow>> {
    Ok(conn
        .query_row(
            "SELECT own_anchor, peer_anchor, generation, state FROM contact_links WHERE peer_space = ?1",
            params![peer.to_vec()],
            |r| {
                Ok(LinkRow {
                    own_anchor: r.get(0)?,
                    peer_anchor: r.get(1)?,
                    generation: r.get(2)?,
                    registered: r.get::<_, String>(3)? == "registered",
                })
            },
        )
        .optional()?)
}

/// The peer's space if the link is **active**: both halves registered and agreeing on both anchors.
/// Anything else (never registered, removed by either side, an anchor that differs, an unknown space)
/// is the same `404` (`api-v1.md` §4.15.3).
fn active_peer(st: &AppState, me: &Space, peer: &SpaceId) -> ApiResult<Arc<Space>> {
    let mine = me
        .db
        .read_sync(|tx| link_row(tx, peer))?
        .filter(|l| l.registered)
        .ok_or_else(ApiError::not_found)?;
    let other = st.spaces.get(peer).ok_or_else(ApiError::not_found)?;
    let theirs = other
        .db
        .read_sync(|tx| link_row(tx, &me.id))?
        .filter(|l| l.registered)
        .ok_or_else(ApiError::not_found)?;
    if theirs.own_anchor == mine.peer_anchor && theirs.peer_anchor == mine.own_anchor {
        Ok(other)
    } else {
        Err(ApiError::not_found())
    }
}

/// The caller is still a member holding this session (`store::require_caller`) in its own space.
fn caller_ok(me: &Space, dev: &Dev) -> ApiResult<()> {
    me.db.read_sync(|tx| store::require_caller(tx, dev))
}

/// The statements of the highest `n` of a space and the contact-capable devices that are still
/// members: `(n, statements, capable ed25519 keys)`.
fn device_set_state(peer: &Space) -> ApiResult<(u64, usize, BTreeSet<[u8; 32]>)> {
    peer.db.read_sync(|tx| device_set_state_in(tx))
}

/// [`device_set_state`] on an open connection.
fn device_set_state_in(tx: &Connection) -> ApiResult<(u64, usize, BTreeSet<[u8; 32]>)> {
    let mut stmt = tx.prepare(
        "SELECT statement FROM contact_device_sets WHERE n = (SELECT MAX(n) FROM contact_device_sets) ORDER BY at, statement",
    )?;
    let rows: Vec<Vec<u8>> = stmt
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let members = store::members(tx)?;
    let mut n = 0;
    let mut capable = BTreeSet::new();
    for (i, raw) in rows.iter().enumerate() {
        let Ok(set) = DeviceSet::from_bytes(raw) else {
            continue;
        };
        n = set.n;
        for e in set.capable() {
            let live = members.iter().any(|m| {
                m.sign_pk.as_deref() == Some(e.ed25519.as_slice())
                    && m.kx_pk.as_deref() == Some(e.x25519.as_slice())
            });
            if live && i == 0 {
                capable.insert(e.ed25519);
            }
        }
    }
    Ok((n, rows.len(), capable))
}

/// Reservation status of an inbox blob (`BlobStatus`, §4.9, `expires_at` = end of the reservation).
fn blob_status(
    id: &[u8; 16],
    size: i64,
    offset: i64,
    complete: bool,
    attached: bool,
    activity: i64,
    ttl_secs: u64,
) -> Value {
    let mut v = json!({
        "blob_id": uuid_format(id), "size": size, "upload_offset": offset,
        "complete": complete, "attached": attached,
    });
    if !attached {
        let ttl = i64::try_from(ttl_secs.saturating_mul(1000)).unwrap_or(i64::MAX);
        v["expires_at"] = json!(ts_format(activity.saturating_add(ttl)));
    }
    v
}

fn inbox_full(scope: &str) -> ApiError {
    ApiError::new(Code::InboxFull)
        .detail("The inbox budget does not allow this reservation.")
        .with("scope", scope)
}

/// Sum over every space of what `sender` holds in inboxes: `(all, unattached)`.
fn sender_totals(st: &AppState, sender: &SpaceId) -> ApiResult<(u64, u64)> {
    let (mut all, mut loose) = (0u64, 0u64);
    for s in st.spaces.list() {
        let (a, l) = s.db.read_sync(|tx| {
            let q = |sql: &str| -> ApiResult<u64> {
                let n: i64 = tx.query_row(sql, params![sender.to_vec()], |r| r.get(0))?;
                Ok(u64::try_from(n).unwrap_or(0))
            };
            Ok((
                q("SELECT COALESCE(SUM(size), 0) FROM inbox_blobs WHERE sender_space = ?1")?,
                q("SELECT COALESCE(SUM(size), 0) FROM inbox_blobs WHERE sender_space = ?1 AND offer_id IS NULL")?,
            ))
        })?;
        all = all.saturating_add(a);
        loose = loose.saturating_add(l);
    }
    Ok((all, loose))
}

/// The five limits of `api-v1.md` §8.4 for `size` more reserved bytes, in order.
fn check_inbox_budget(
    st: &AppState,
    recipient: &Space,
    sender: &SpaceId,
    size: u64,
) -> ApiResult<()> {
    let cfg = &st.cfg;
    let (sender_all, sender_loose) = sender_totals(st, sender)?;
    if sender_loose.saturating_add(size) > cfg.contact_sender_unattached_bytes {
        return Err(inbox_full("unattached"));
    }
    let link: u64 = recipient.db.read_sync(|tx| {
        let n: i64 = tx.query_row(
            "SELECT COALESCE(SUM(size), 0) FROM inbox_blobs WHERE sender_space = ?1",
            params![sender.to_vec()],
            |r| r.get(0),
        )?;
        Ok(u64::try_from(n).unwrap_or(0))
    })?;
    if link.saturating_add(size) > cfg.contact_max_pending_bytes {
        return Err(inbox_full("link"));
    }
    if sender_all.saturating_add(size) > cfg.contact_sender_bytes {
        return Err(inbox_full("sender"));
    }
    let recipient_total = recipient.db.read_sync(|tx| Ok(inbox_bytes(tx)))?;
    if recipient_total.saturating_add(size) > cfg.contact_inbox_bytes {
        return Err(inbox_full("recipient"));
    }
    let inbox_total = st.spaces.inbox_total();
    if inbox_total.saturating_add(size) > cfg.contact_inbox_bytes_total {
        return Err(inbox_full("relay"));
    }
    // The relay total and the disk (the same two limits as every reservation, §8.4).
    let spaces_used = st.spaces.others_used(None)?;
    if spaces_used.saturating_add(size) > cfg.max_relay_bytes
        || st.disk_free().saturating_sub(size) < cfg.min_free_disk_bytes
    {
        return Err(inbox_full("relay"));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Links and device sets (§4.15.2)
// ---------------------------------------------------------------------------------------------

/// `PUT /v1/contacts/links/{peer_space_id}`.
pub async fn put_link(
    State(st): State<AppState>,
    Path(peer): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    enabled(&st)?;
    let (ctx, body) = gate(
        &st,
        req,
        Gate::bearer(&[Rl::Device, Rl::DeviceContactLinks]),
    )
    .await?;
    let mut o = json_body(&ctx.parts, body, st.cfg.max_json_body_bytes, true).await?;
    let own = o.b64_exact("own_anchor", true, 32);
    let other = o.b64_exact("peer_anchor", true, 32);
    let generation = o.uint("generation", true, 1, u64::from(u32::MAX));
    let state = o.string("state", false);
    if let Some(s) = &state {
        if s != "registered" && s != "removed" {
            o.error("state", "expected registered or removed");
        }
    }
    let peer = parse_peer(&peer)?;
    o.finish()?;
    let (Some(own), Some(other), Some(generation)) = (own, other, generation) else {
        return Err(ApiError::internal("validated fields missing"));
    };
    let removing = state.as_deref() == Some("removed");
    let (dev, me) = (ctx.dev()?.clone(), ctx.space()?.clone());
    if peer == me.id {
        return Err(ApiError::field(
            "/peer_space_id",
            "a space cannot be linked to itself",
        ));
    }
    let (now, max_links) = (ctx.now, st.cfg.contact_max_links);
    let (state_out, rings) = locked(&st, move |st| {
        caller_ok(&me, &dev)?;
        let generation = i64::try_from(generation).unwrap_or(i64::MAX);
        let mut purge_mine: Vec<[u8; 16]> = Vec::new();
        let mut rings: Vec<Ring> = Vec::new();
        me.db.write_sync(|tx| {
            let existing = link_row(tx, &peer)?;
            if removing {
                match existing {
                    None => {}
                    Some(_) => {
                        tx.execute(
                            "UPDATE contact_links SET state = 'removed', generation = MAX(generation, ?2) WHERE peer_space = ?1",
                            params![peer.to_vec(), generation],
                        )?;
                    }
                }
                // The peer's pending offers in my inbox are refused, their loose blobs dropped.
                let mut s = tx.prepare("SELECT offer_id FROM inbox_offers WHERE sender_space = ?1 AND (state = 'pending' OR (state = 'claimed' AND (lease_until IS NULL OR lease_until <= ?2)))")?;
                let ids: Vec<Vec<u8>> = s.query_map(params![peer.to_vec(), now], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
                for id in &ids {
                    close_offer(tx, id, "refused", now, &mut purge_mine)?;
                    // My other devices dismiss the request; this one made the call.
                    rings.extend(Ring::new(&me, id, crate::push::Urgency::Normal, Some(&dev.device_id)));
                }
                let mut s = tx.prepare("SELECT blob_id FROM inbox_blobs WHERE sender_space = ?1 AND offer_id IS NULL")?;
                let loose: Vec<Vec<u8>> = s.query_map(params![peer.to_vec()], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
                for b in loose {
                    tx.execute("DELETE FROM inbox_blobs WHERE blob_id = ?1", params![b])?;
                    if let Ok(a) = <[u8; 16]>::try_from(b.as_slice()) {
                        purge_mine.push(a);
                    }
                }
                return Ok(Tx::Commit(()));
            }
            // Registering.
            match existing {
                None => {
                    let n: i64 = tx.query_row("SELECT COUNT(*) FROM contact_links", [], |r| r.get(0))?;
                    if u64::try_from(n).unwrap_or(u64::MAX) >= max_links {
                        return Err(ApiError::new(Code::LinkConflict).detail("Too many links."));
                    }
                    insert_link(tx, &peer, &own, &other, generation, now)?;
                }
                Some(l) => {
                    let same = l.registered && l.own_anchor == own && l.peer_anchor == other;
                    if same && generation <= l.generation {
                        // Idempotent.
                    } else if generation > l.generation {
                        tx.execute("DELETE FROM contact_links WHERE peer_space = ?1", params![peer.to_vec()])?;
                        insert_link(tx, &peer, &own, &other, generation, now)?;
                    } else {
                        return Err(ApiError::new(Code::LinkConflict)
                            .detail("A removed or different link needs a higher generation."));
                    }
                }
            }
            Ok(Tx::Commit(()))
        })?;
        unlink(&me, &purge_mine);
        // Removal also withdraws my pending offers to the peer, in the peer's inbox.
        if removing {
            if let Some(other_space) = st.spaces.get(&peer) {
                let mut purge_theirs: Vec<[u8; 16]> = Vec::new();
                other_space.db.write_sync(|tx| {
                    let mut s = tx.prepare("SELECT offer_id FROM inbox_offers WHERE sender_space = ?1 AND (state = 'pending' OR (state = 'claimed' AND (lease_until IS NULL OR lease_until <= ?2)))")?;
                    let ids: Vec<Vec<u8>> = s.query_map(params![me.id.to_vec(), now], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
                    for id in &ids {
                        close_offer(tx, id, "withdrawn", now, &mut purge_theirs)?;
                        rings.extend(Ring::new(&other_space, id, crate::push::Urgency::Normal, None));
                    }
                    let mut s = tx.prepare("SELECT blob_id FROM inbox_blobs WHERE sender_space = ?1 AND offer_id IS NULL")?;
                    let loose: Vec<Vec<u8>> = s.query_map(params![me.id.to_vec()], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
                    for b in loose {
                        tx.execute("DELETE FROM inbox_blobs WHERE blob_id = ?1", params![b])?;
                        if let Ok(a) = <[u8; 16]>::try_from(b.as_slice()) {
                            purge_theirs.push(a);
                        }
                    }
                    Ok(Tx::Commit(()))
                })?;
                unlink(&other_space, &purge_theirs);
            }
        }
        let _ = st;
        Ok((if removing { "removed" } else { "registered" }, rings))
    })
    .await?;
    // After the lock: only offers that this removal really closed ring (a repeat closes none).
    send_rings(&st, rings).await;
    Ok(json(StatusCode::OK, json!({ "state": state_out })))
}

fn insert_link(
    tx: &Connection,
    peer: &SpaceId,
    own: &[u8],
    other: &[u8],
    generation: i64,
    now: i64,
) -> ApiResult<()> {
    tx.execute(
        "INSERT INTO contact_links (peer_space, own_anchor, peer_anchor, generation, state, registered_at)
         VALUES (?1, ?2, ?3, ?4, 'registered', ?5)",
        params![peer.to_vec(), own, other, generation, now],
    )
    .map_err(|e| match e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ConstraintViolation => {
            ApiError::new(Code::LinkConflict).detail("This anchor is already used by another link.")
        }
        other => other.into(),
    })?;
    Ok(())
}

/// Detaches and deletes the blobs of an offer; the ids are returned for the unlinking after the commit.
fn purge_offer_blobs(tx: &Connection, offer_id: &[u8], out: &mut Vec<[u8; 16]>) -> ApiResult<()> {
    let mut s = tx.prepare("SELECT blob_id FROM inbox_blobs WHERE offer_id = ?1")?;
    let ids: Vec<Vec<u8>> = s
        .query_map(params![offer_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for b in ids {
        if let Ok(a) = <[u8; 16]>::try_from(b.as_slice()) {
            out.push(a);
        }
    }
    tx.execute(
        "DELETE FROM inbox_blobs WHERE offer_id = ?1",
        params![offer_id],
    )?;
    tx.execute(
        "DELETE FROM inbox_message_blobs WHERE offer_id = ?1",
        params![offer_id],
    )?;
    Ok(())
}

/// The blob of an offer's message, if it has one.
fn message_blob_of(tx: &Connection, offer_id: &[u8; 16]) -> ApiResult<Option<Vec<u8>>> {
    Ok(tx
        .query_row(
            "SELECT blob_id FROM inbox_message_blobs WHERE offer_id = ?1",
            params![offer_id.to_vec()],
            |r| r.get(0),
        )
        .optional()?)
}

/// `GET /v1/contacts/links`: the caller's own halves, nothing that depends on the peer.
pub async fn list_links(State(st): State<AppState>, req: Request) -> ApiResult<Response> {
    enabled(&st)?;
    let (ctx, _b) = gate(&st, req, Gate::bearer(&[Rl::Device])).await?;
    let v = ctx
        .space()?
        .db
        .read(|tx| {
            let mut s = tx.prepare(
                "SELECT peer_space, own_anchor, peer_anchor, generation, state, registered_at FROM contact_links ORDER BY registered_at, peer_space",
            )?;
            let rows = s
                .query_map([], |r| {
                    Ok(json!({
                        "peer_space_id": uuid_format(&r.get::<_, Vec<u8>>(0)?),
                        "own_anchor": wire::b64_encode(&r.get::<_, Vec<u8>>(1)?),
                        "peer_anchor": wire::b64_encode(&r.get::<_, Vec<u8>>(2)?),
                        "generation": r.get::<_, i64>(3)?,
                        "state": r.get::<_, String>(4)?,
                        "registered_at": ts_format(r.get::<_, i64>(5)?),
                    }))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await?;
    Ok(json(StatusCode::OK, json!({ "links": v })))
}

/// `PUT /v1/contacts/device-set`.
pub async fn put_device_set(State(st): State<AppState>, req: Request) -> ApiResult<Response> {
    enabled(&st)?;
    let (ctx, body) = gate(
        &st,
        req,
        Gate::bearer(&[Rl::Device, Rl::DeviceContactLinks]),
    )
    .await?;
    let mut o = json_body(&ctx.parts, body, st.cfg.max_json_body_bytes, true).await?;
    let raw = o.b64("statement", true);
    o.finish()?;
    let raw = raw.ok_or_else(|| ApiError::internal("validated field missing"))?;
    let bad = |why: &str| ApiError::field("/statement", why);
    let set = DeviceSet::from_bytes(&raw).map_err(|_| bad("not a device set"))?;
    set.verify_signature()
        .map_err(|_| bad("invalid signature"))?;
    let (dev, me, now) = (ctx.dev()?.clone(), ctx.space()?.clone(), ctx.now);
    if set.space_id != me.id {
        return Err(bad("another space"));
    }
    if dev.sign_pk != set.signer {
        return Err(bad("the signer is not the caller"));
    }
    let status = me
        .db
        .write(move |tx| {
            store::require_caller(tx, &dev)?;
            // Every listed entry is a current non-revoked member with the same keys.
            let members = store::members(tx)?;
            for e in &set.entries {
                let live = members.iter().any(|m| {
                    m.sign_pk.as_deref() == Some(e.ed25519.as_slice())
                        && m.kx_pk.as_deref() == Some(e.x25519.as_slice())
                });
                if !live {
                    return Err(bad("an entry is not a current member"));
                }
            }
            let n = i64::try_from(set.n).unwrap_or(i64::MAX);
            let top: Option<i64> =
                tx.query_row("SELECT MAX(n) FROM contact_device_sets", [], |r| r.get(0))?;
            match top {
                Some(t) if n < t => Err(ApiError::new(Code::DeviceSetStale)
                    .detail("A newer statement is stored.")
                    .with("n", t)),
                Some(t) if n == t => {
                    let known: i64 = tx.query_row(
                        "SELECT COUNT(*) FROM contact_device_sets WHERE statement = ?1",
                        params![raw],
                        |r| r.get(0),
                    )?;
                    if known > 0 {
                        return Ok(StatusCode::OK);
                    }
                    let same_n: i64 = tx.query_row(
                        "SELECT COUNT(*) FROM contact_device_sets WHERE n = ?1",
                        params![n],
                        |r| r.get(0),
                    )?;
                    if same_n >= 2 {
                        return Err(ApiError::new(Code::DeviceSetConflict)
                            .detail("Two statements are already stored for this n.")
                            .with("n", n));
                    }
                    tx.execute(
                        "INSERT INTO contact_device_sets (statement, n, at) VALUES (?1, ?2, ?3)",
                        params![raw, n, now],
                    )?;
                    Ok(StatusCode::CREATED)
                }
                _ => {
                    tx.execute(
                        "INSERT INTO contact_device_sets (statement, n, at) VALUES (?1, ?2, ?3)",
                        params![raw, n, now],
                    )?;
                    // The chain is kept, not only its end: a contact that missed a statement still
                    // follows the continuity from the one it holds (`contacts-v1.md` §3.3).
                    tx.execute(
                        "DELETE FROM contact_device_sets WHERE n NOT IN
                           (SELECT DISTINCT n FROM contact_device_sets ORDER BY n DESC LIMIT ?1)",
                        params![DEVICE_SET_CHAIN],
                    )?;
                    Ok(StatusCode::CREATED)
                }
            }
        })
        .await?;
    Ok(empty_json(status))
}

fn empty_json(status: StatusCode) -> Response {
    json(status, json!({}))
}

/// `GET /v1/contacts/device-set`: the statement(s) of the highest `n` that **the caller's own space**
/// published, so that a publisher keeps the capability bits of its sibling devices. Same answer as
/// the peer's read; `404` when nothing is stored. The caller's space only: nothing here depends on a
/// peer.
pub async fn own_device_set(State(st): State<AppState>, req: Request) -> ApiResult<Response> {
    enabled(&st)?;
    let (ctx, _b) = gate(&st, req, Gate::bearer(&[Rl::Device])).await?;
    let dev = ctx.dev()?.clone();
    let v = ctx
        .space()?
        .db
        .read(move |tx| {
            store::require_caller(tx, &dev)?;
            device_set_answer(tx, false)
        })
        .await?;
    Ok(json(StatusCode::OK, v))
}

/// `{ "n", "statements" }` for the highest `n` stored in a space, or `404` when none is.
/// How many values of `n` the relay keeps for a space (with the two statements of a fork each).
const DEVICE_SET_CHAIN: i64 = 16;

/// The stored statements: those of the highest `n` only (`chain` false: what a publisher reads of
/// its own space), or the whole kept chain in ascending `n` (what a contact reads, so that it can
/// follow the continuity from an older statement). `n` is the highest either way.
fn device_set_answer(tx: &Connection, chain: bool) -> ApiResult<Value> {
    let sql = if chain {
        "SELECT statement, n FROM contact_device_sets ORDER BY n, at, statement"
    } else {
        "SELECT statement, n FROM contact_device_sets WHERE n = (SELECT MAX(n) FROM contact_device_sets) ORDER BY at, statement"
    };
    let mut s = tx.prepare(sql)?;
    let rows: Vec<(Vec<u8>, i64)> = s
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let Some(n) = rows.iter().map(|r| r.1).max() else {
        return Err(ApiError::not_found());
    };
    Ok(
        json!({ "n": n, "statements": rows.iter().map(|r| wire::b64_encode(&r.0)).collect::<Vec<_>>() }),
    )
}

/// `GET /v1/contacts/links/{peer_space_id}/device-set`.
pub async fn get_device_set(
    State(st): State<AppState>,
    Path(peer): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    enabled(&st)?;
    let (ctx, _b) = gate(&st, req, Gate::bearer(&[Rl::Device])).await?;
    let peer = parse_peer(&peer)?;
    let (dev, me) = (ctx.dev()?.clone(), ctx.space()?.clone());
    let v = locked(&st, move |st| {
        caller_ok(&me, &dev)?;
        let other = active_peer(st, &me, &peer)?;
        other.db.read_sync(|tx| device_set_answer(tx, true))
    })
    .await?;
    Ok(json(StatusCode::OK, v))
}

// ---------------------------------------------------------------------------------------------
// Deposit (§4.15.3)
// ---------------------------------------------------------------------------------------------

/// The peer, checked for deposits: an active link, and at least one contact-capable device.
fn depositable(
    st: &AppState,
    me: &Space,
    dev: &Dev,
    peer: &SpaceId,
) -> ApiResult<(Arc<Space>, u64, BTreeSet<[u8; 32]>)> {
    caller_ok(me, dev)?;
    let other = active_peer(st, me, peer)?;
    let (n, statements, capable) = device_set_state(&other)?;
    if statements > 1 {
        return Err(ApiError::new(Code::DeviceSetConflict)
            .detail("The recipient's device set is forked.")
            .with("n", n));
    }
    if capable.is_empty() {
        return Err(ApiError::new(Code::RecipientNotCapable)
            .detail("The recipient has no device that can receive offers."));
    }
    Ok((other, n, capable))
}

/// `POST /v1/contacts/links/{peer}/blobs`: reserves the declared size in the inbox budget.
pub async fn create_blob(
    State(st): State<AppState>,
    Path(peer): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    enabled(&st)?;
    let (ctx, body) = gate(
        &st,
        req,
        Gate::bearer(&[Rl::Device, Rl::DeviceContactBlobs]),
    )
    .await?;
    let mut o = json_body(&ctx.parts, body, st.cfg.max_json_body_bytes, true).await?;
    let blob_id = o.uuid("blob_id", true);
    let size = o.uint("size", true, 0, u64::MAX);
    if let Some(s) = size {
        if s > st.cfg.max_blob_bytes {
            return Err(ApiError::payload_too_large(st.cfg.max_blob_bytes));
        }
        if s == 0 {
            o.error("size", "must be at least 1");
        }
    }
    let peer = parse_peer(&peer)?;
    o.finish()?;
    let (Some(blob_id), Some(size)) = (blob_id, size) else {
        return Err(ApiError::internal("validated fields missing"));
    };
    let (dev, me, now, ttl) = (
        ctx.dev()?.clone(),
        ctx.space()?.clone(),
        ctx.now,
        st.cfg.contact_reservation_ttl_secs,
    );
    let (status, v) = locked(&st, move |st| {
        let (other, _n, _cap) = depositable(st, &me, &dev, &peer)?;
        let existing = other.db.read_sync(|tx| {
            Ok(tx
                .query_row(
                    "SELECT sender_space, size, upload_offset, complete, offer_id IS NOT NULL, last_activity FROM inbox_blobs WHERE blob_id = ?1",
                    params![blob_id.to_vec()],
                    |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?, r.get::<_, i64>(5)?)),
                )
                .optional()?)
        })?;
        let size_i = i64::try_from(size).unwrap_or(i64::MAX);
        if let Some((sender, old, off, complete, attached, activity)) = existing {
            if sender == me.id && old == size_i {
                return Ok((StatusCode::OK, blob_status(&blob_id, old, off, complete != 0, attached != 0, activity, ttl)));
            }
            return Err(ApiError::new(Code::BlobIdConflict).detail("This blob_id is used by another blob."));
        }
        let _reserve = st.spaces.serialize_reservations();
        check_inbox_budget(st, &other, &me.id, size)?;
        other.db.write_sync(|tx| {
            tx.execute(
                "INSERT INTO inbox_blobs (blob_id, sender_space, size, last_activity) VALUES (?1, ?2, ?3, ?4)",
                params![blob_id.to_vec(), me.id.to_vec(), size_i, now],
            )?;
            Ok(Tx::Commit(()))
        })?;
        Ok((StatusCode::CREATED, blob_status(&blob_id, size_i, 0, false, false, now, ttl)))
    })
    .await?;
    Ok(json(status, v))
}

/// The inbox blob of the caller's space at the peer: `(size, offset, complete, attached, activity)`.
type BlobRow = (i64, i64, bool, bool, i64);

fn sender_blob(other: &Space, me: &SpaceId, id: &[u8; 16]) -> ApiResult<Option<BlobRow>> {
    other.db.read_sync(|tx| {
        Ok(tx
            .query_row(
                "SELECT size, upload_offset, complete, offer_id IS NOT NULL, last_activity FROM inbox_blobs WHERE blob_id = ?1 AND sender_space = ?2",
                params![id.to_vec(), me.to_vec()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0, r.get::<_, i64>(3)? != 0, r.get(4)?)),
            )
            .optional()?)
    })
}

/// `GET /v1/contacts/links/{peer}/blobs/{blob_id}/status`.
pub async fn blob_status_route(
    State(st): State<AppState>,
    Path((peer, blob)): Path<(String, String)>,
    req: Request,
) -> ApiResult<Response> {
    enabled(&st)?;
    let (ctx, _b) = gate(&st, req, Gate::bearer(&[Rl::Device])).await?;
    let (peer, id) = (parse_peer(&peer)?, parse_id(&blob, "/blob_id")?);
    let (dev, me, ttl) = (
        ctx.dev()?.clone(),
        ctx.space()?.clone(),
        st.cfg.contact_reservation_ttl_secs,
    );
    let v = locked(&st, move |st| {
        caller_ok(&me, &dev)?;
        let other = active_peer(st, &me, &peer)?;
        let (size, off, complete, attached, activity) =
            sender_blob(&other, &me.id, &id)?.ok_or_else(ApiError::not_found)?;
        Ok(blob_status(
            &id, size, off, complete, attached, activity, ttl,
        ))
    })
    .await?;
    Ok(json(StatusCode::OK, v))
}

/// `DELETE /v1/contacts/links/{peer}/blobs/{blob_id}`: abandons a reservation.
pub async fn delete_blob(
    State(st): State<AppState>,
    Path((peer, blob)): Path<(String, String)>,
    req: Request,
) -> ApiResult<Response> {
    enabled(&st)?;
    let (ctx, _b) = gate(&st, req, Gate::bearer(&[Rl::Device])).await?;
    let (peer, id) = (parse_peer(&peer)?, parse_id(&blob, "/blob_id")?);
    let (dev, me) = (ctx.dev()?.clone(), ctx.space()?.clone());
    locked(&st, move |st| {
        caller_ok(&me, &dev)?;
        let other = active_peer(st, &me, &peer)?;
        let (.., attached, _) =
            sender_blob(&other, &me.id, &id)?.ok_or_else(ApiError::not_found)?;
        if attached {
            return Err(
                ApiError::new(Code::BlobAttached).detail("An attached blob goes with its offer.")
            );
        }
        other.db.write_sync(|tx| {
            tx.execute(
                "DELETE FROM inbox_blobs WHERE blob_id = ?1 AND sender_space = ?2",
                params![id.to_vec(), me.id.to_vec()],
            )?;
            Ok(Tx::Commit(()))
        })?;
        unlink(&other, &[id]);
        Ok(())
    })
    .await?;
    Ok(empty(StatusCode::NO_CONTENT))
}

/// Marks a blob as being written (one part at a time).
struct Busy<'a> {
    set: &'a std::sync::Mutex<std::collections::HashSet<[u8; 16]>>,
    id: [u8; 16],
}

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        lock(self.set).remove(&self.id);
    }
}

/// `PATCH /v1/contacts/links/{peer}/blobs/{blob_id}`: one part, copied to the file chunk by chunk.
pub async fn patch_blob(
    State(st): State<AppState>,
    Path((peer, blob)): Path<(String, String)>,
    req: Request,
) -> ApiResult<Response> {
    enabled(&st)?;
    let (ctx, body) = gate(&st, req, Gate::bearer(&[Rl::DeviceContactParts])).await?;
    if !has_media_type(&ctx.parts, "application/octet-stream") {
        return Err(ApiError::new(Code::UnsupportedMediaType)
            .detail("Content-Type must be application/octet-stream."));
    }
    let chunked = ctx
        .parts
        .headers
        .get(TRANSFER_ENCODING)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
    let length = ctx
        .parts
        .headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok());
    let (false, Some(length)) = (chunked, length) else {
        return Err(
            ApiError::new(Code::LengthRequired).detail("A Content-Length header is required.")
        );
    };
    if length > st.cfg.max_upload_part_bytes {
        return Err(ApiError::payload_too_large(st.cfg.max_upload_part_bytes));
    }
    let (peer, id) = (parse_peer(&peer)?, parse_id(&blob, "/blob_id")?);
    let offset = ctx
        .parts
        .headers
        .get("upload-offset")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|n| *n <= wire::JSON_INT_MAX)
        .ok_or_else(|| {
            ApiError::field(
                "/upload_offset",
                "a non-negative Upload-Offset header is required",
            )
        })?;
    if length == 0 {
        return Err(ApiError::field(
            "/content_length",
            "a part must not be empty",
        ));
    }
    let (dev, me) = (ctx.dev()?.clone(), ctx.space()?.clone());
    let (other, row) = {
        let (st2, me2, dev2) = (st.clone(), me.clone(), dev.clone());
        tokio::task::spawn_blocking(move || {
            caller_ok(&me2, &dev2)?;
            let other = active_peer(&st2, &me2, &peer)?;
            let row = sender_blob(&other, &me2.id, &id)?;
            Ok::<_, ApiError>((other, row))
        })
        .await
        .map_err(|e| ApiError::internal(format!("blocking task: {e}")))??
    };
    let Some((size, current, complete, attached, _)) = row else {
        return Err(ApiError::not_found());
    };
    if complete || attached {
        return Err(ApiError::new(Code::BlobAttached).detail("The blob is complete or attached."));
    }
    let mismatch = |at: i64| {
        ApiError::new(Code::UploadOffsetMismatch)
            .detail("Upload-Offset differs from the bytes already received.")
            .with("upload_offset", at)
    };
    if i64::try_from(offset).ok() != Some(current) {
        return Err(mismatch(current));
    }
    if offset.saturating_add(length) > u64::try_from(size).unwrap_or(0) {
        return Err(ApiError::payload_too_large(
            u64::try_from(size).unwrap_or(0),
        ));
    }
    if !lock(&st.blob_busy).insert(id) {
        return Err(mismatch(current));
    }
    let _guard = Busy {
        set: &st.blob_busy,
        id,
    };
    // Another part may have finished between the read above and the lock: judge the offset again
    // before anything is truncated.
    match sender_blob(&other, &me.id, &id)? {
        Some((_, now_at, false, false, _)) if now_at == current => {}
        Some((_, now_at, ..)) => return Err(mismatch(now_at)),
        None => return Err(ApiError::not_found()),
    }
    let path = ensure_inbox_parent(&other, &id).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            ApiError::not_found()
        } else {
            e.into()
        }
    })?;
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .await?;
    file.set_len(offset).await?;
    file.seek(SeekFrom::Start(offset)).await?;
    let (mut written, mut failure) = (0u64, None::<ApiError>);
    let mut stream = body.into_data_stream();
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(bytes) => {
                written += bytes.len() as u64;
                if written > length {
                    failure = Some(ApiError::bad_request(
                        "The body is longer than Content-Length.",
                    ));
                    break;
                }
                if let Err(e) = file.write_all(&bytes).await {
                    failure = Some(e.into());
                    break;
                }
            }
            Err(_) => {
                failure = Some(ApiError::bad_request(
                    "The body ended before Content-Length.",
                ));
                break;
            }
        }
    }
    if failure.is_none() && written != length {
        failure = Some(ApiError::bad_request(
            "The body ended before Content-Length.",
        ));
    }
    if failure.is_none() {
        if let Err(e) = file.sync_data().await {
            failure = Some(e.into());
        }
    }
    if let Some(e) = failure {
        let _ = file.set_len(offset).await;
        return Err(e);
    }
    drop(file);
    let new_offset = offset + length;
    let finished = new_offset == u64::try_from(size).unwrap_or(0);
    let (now, new_i) = (ctx.now, i64::try_from(new_offset).unwrap_or(i64::MAX));
    let (other2, me_id) = (Arc::clone(&other), me.id);
    let (me3, dev3) = (me.clone(), dev.clone());
    let updated = tokio::task::spawn_blocking(move || {
        // The body may have taken minutes: the caller is judged again once the bytes are written.
        caller_ok(&me3, &dev3)?;
        other2.db.write_sync(|tx| {
            let n = tx.execute(
                "UPDATE inbox_blobs SET upload_offset = ?2, complete = ?3, last_activity = ?4
                 WHERE blob_id = ?1 AND sender_space = ?6 AND upload_offset = ?5 AND complete = 0",
                params![
                    id.to_vec(),
                    new_i,
                    i64::from(finished),
                    now,
                    current,
                    me_id.to_vec()
                ],
            )?;
            Ok(Tx::Commit(n))
        })
    })
    .await
    .map_err(|e| ApiError::internal(format!("blocking task: {e}")))??;
    match updated {
        1 => {}
        0 if sender_blob(&other, &me.id, &id)?.is_none() => {
            // The row vanished while the part was written (link removed, sweep): nothing counts that file.
            unlink(&other, &[id]);
            return Err(ApiError::not_found());
        }
        _ => return Err(mismatch(current)),
    }
    if finished {
        if let Ok(f) = tokio::fs::File::open(&path).await {
            let _ = f.sync_all().await;
        }
    }
    let mut resp = empty(StatusCode::NO_CONTENT);
    if let Ok(v) = HeaderValue::from_str(&new_offset.to_string()) {
        resp.headers_mut().insert("upload-offset", v);
    }
    Ok(resp)
}

/// Header of a format-1 offer (`contacts-v1.md` §6.2): `(offer_id, sender_space, recipient_space, recipients)`.
struct OfferHeader {
    offer_id: [u8; 16],
    sender_space: [u8; 16],
    recipient_space: [u8; 16],
    recipients: Vec<[u8; 32]>,
}

/// `None` for another `offer_format` (a newer sender: accepted unchecked); an error for a format-1
/// envelope that is not well formed.
fn read_offer_header(env: &[u8]) -> ApiResult<Option<OfferHeader>> {
    let bad = |why: &str| ApiError::field("/envelope", why);
    if env.len() < 8 || &env[..4] != OFFER_MAGIC {
        return Err(bad("not an offer envelope"));
    }
    if env[4..8] != 1u32.to_be_bytes() {
        return Ok(None);
    }
    if env.len() < 57 {
        return Err(bad("too short"));
    }
    let n = usize::from(env[56]);
    if !(1..=MAX_RECIPIENTS).contains(&n) || env.len() < 57 + RECIPIENT_ENTRY * n + 24 + 16 {
        return Err(bad("recipient list out of range"));
    }
    let recipients: Vec<[u8; 32]> = (0..n)
        .map(|k| {
            <[u8; 32]>::try_from(&env[57 + RECIPIENT_ENTRY * k..57 + RECIPIENT_ENTRY * k + 32])
                .unwrap_or([0; 32])
        })
        .collect();
    if !recipients.windows(2).all(|w| w[0] < w[1]) {
        return Err(bad("recipients not sorted or duplicated"));
    }
    Ok(Some(OfferHeader {
        offer_id: <[u8; 16]>::try_from(&env[8..24]).unwrap_or([0; 16]),
        sender_space: <[u8; 16]>::try_from(&env[24..40]).unwrap_or([0; 16]),
        recipient_space: <[u8; 16]>::try_from(&env[40..56]).unwrap_or([0; 16]),
        recipients,
    }))
}

/// A doorbell to ring once the contact lock is released: the blocking closures that run under the
/// lock only collect them, the async caller sends them (`api-v1.md` §4.15.7).
pub struct Ring {
    space: Arc<Space>,
    offer_id: [u8; 16],
    urgency: crate::push::Urgency,
    /// The device that made the call: it knows already, it is never rung.
    except: Option<String>,
}

impl Ring {
    /// A ring of the inbox of `space` for `offer_id`; `except` is the device that caused it, if it
    /// belongs to that space.
    pub fn new(
        space: &Arc<Space>,
        offer_id: &[u8],
        urgency: crate::push::Urgency,
        except: Option<&str>,
    ) -> Option<Self> {
        Some(Self {
            space: Arc::clone(space),
            offer_id: <[u8; 16]>::try_from(offer_id).ok()?,
            urgency,
            except: except.map(str::to_owned),
        })
    }
}

/// Sends the rings collected under the contact lock, now that it is released.
pub async fn send_rings(st: &AppState, rings: Vec<Ring>) {
    for r in rings {
        ring_inbox(st, &r.space, r.offer_id, r.urgency, r.except.as_deref()).await;
    }
}

/// Rings the devices an offer is sealed to except `except`: a WebSocket `inbox` message, or a push when
/// none is connected (`api-v1.md` §4.15.7). The doorbell carries no data: the device reads the inbox.
/// Best effort, after the commit. Callers ring only when the offer really changed state in their
/// call, never for an idempotent repeat.
///
/// Only the devices that are **contact-capable** in the latest device set of the space are rung (an
/// empty recipient list means every one of them, never every member: an older app would show a
/// phantom item). `Urgency::Request` is a **new offer** and follows the ring decision of §6.1: a present
/// device rings at high priority, the others quietly, and everybody rings at high priority when
/// nobody is present. A change of state (`Normal`) is quiet for all.
///
/// The rate of the doorbell needs no map of its own: every push goes through the dispatcher of
/// `push.rs`, which keeps one anti-burst window per device (`push_min_interval`, 2 s) and merges what
/// arrives meanwhile into one wake-up of the highest urgency. A burst of state changes is therefore
/// one push then one more, and the new offers that start it are bounded by
/// `contact_max_pending_offers` and `rl_device_contact_offers`.
pub async fn ring_inbox(
    st: &AppState,
    space: &Arc<Space>,
    offer_id: [u8; 16],
    urgency: crate::push::Urgency,
    except: Option<&str>,
) {
    let sp = Arc::clone(space);
    let except = except.map(str::to_owned);
    let now = st.now();
    let found = sp
        .db
        .read(move |tx| {
            let row: Option<(Vec<u8>, i64)> = tx
                .query_row(
                    "SELECT recipients, seq FROM inbox_offers WHERE offer_id = ?1",
                    params![offer_id.to_vec()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((recipients, seq)) = row else {
                return Ok(None);
            };
            let (_, _, capable) = device_set_state_in(tx)?;
            let rung: Vec<_> = store::members(tx)?
                .into_iter()
                .filter(|m| except.as_deref() != Some(m.device_id.as_str()))
                .filter(|m| {
                    m.sign_pk
                        .as_deref()
                        .and_then(|k| <[u8; 32]>::try_from(k).ok())
                        .is_some_and(|k| capable.contains(&k))
                })
                .filter(|m| {
                    recipients.is_empty()
                        || m.sign_pk
                            .as_deref()
                            .is_some_and(|k| recipients.chunks(32).any(|c| c == k))
                })
                .collect();
            let anyone_present = rung.iter().any(|m| m.is_present(now));
            let devices: Vec<(String, crate::push::Urgency)> = rung
                .into_iter()
                .map(|m| {
                    let quiet = urgency == crate::push::Urgency::Normal
                        || (anyone_present && !m.is_present(now));
                    // What rings keeps the kind it was asked with: a new offer says "request" (Apple shows its own
                    // fixed text), nothing else is ever in the push.
                    let u = if quiet {
                        crate::push::Urgency::Normal
                    } else {
                        urgency
                    };
                    (m.device_id, u)
                })
                .collect();
            Ok(Some((devices, seq)))
        })
        .await;
    if let Ok(Some((devices, seq))) = found {
        for (d, u) in devices {
            if !st.hub.inbox(&d, seq) {
                st.push.notify(&d, u);
            }
        }
    }
}

/// The next value of the inbox counter: persistent, so it never goes back when closed rows are deleted.
fn next_seq(tx: &Connection) -> ApiResult<i64> {
    let n: i64 = tx.query_row(
        "INSERT INTO inbox_counter (id, seq) VALUES (1, 1) ON CONFLICT (id) DO UPDATE SET seq = seq + 1 RETURNING seq",
        [],
        |r| r.get(0),
    )?;
    Ok(n)
}

/// Closes an offer: new state and `seq` (the doorbell and the cursor see it), its envelope is dropped
/// (a closed row keeps only what idempotence needs), its lease is cleared, its blobs are purged.
fn close_offer(
    tx: &Connection,
    id: &[u8],
    state: &str,
    now: i64,
    purge: &mut Vec<[u8; 16]>,
) -> ApiResult<()> {
    let seq = next_seq(tx)?;
    tx.execute(
        "UPDATE inbox_offers SET state = ?2, closed_at = ?3, envelope = x'', claim_device = NULL, lease_until = NULL, claim_started = NULL, seq = ?4 WHERE offer_id = ?1",
        params![id, state, now, seq],
    )?;
    purge_offer_blobs(tx, id, purge)
}

/// `POST /v1/contacts/links/{peer}/offers`.
pub async fn post_offer(
    State(st): State<AppState>,
    Path(peer): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    enabled(&st)?;
    let (ctx, body) = gate(
        &st,
        req,
        Gate::bearer(&[Rl::Device, Rl::DeviceContactOffers]),
    )
    .await?;
    let mut o = json_body(&ctx.parts, body, st.cfg.max_json_body_bytes, true).await?;
    let offer_id = o.uuid("offer_id", true);
    let envelope = o.b64("envelope", true);
    // The files, then the blob of the message (`contact_messages`), which `message_blob_id` names:
    // the protocol's own bound, whatever `max_blobs_per_item` is (it bounds the files below).
    let blob_ids = o.uuid_list("blob_ids", true, MAX_OFFER_BLOBS);
    let message_blob = o.uuid("message_blob_id", false);
    let peer = parse_peer(&peer)?;
    o.finish()?;
    let (Some(offer_id), Some(envelope), Some(blob_ids)) = (offer_id, envelope, blob_ids) else {
        return Err(ApiError::internal("validated fields missing"));
    };
    if blob_ids.is_empty() {
        return Err(ApiError::field(
            "/blob_ids",
            "an offer lists at least one blob",
        ));
    }
    if message_blob.is_some_and(|m| !blob_ids.contains(&m)) {
        return Err(ApiError::field("/message_blob_id", "not one of blob_ids"));
    }
    let n_files = blob_ids.len() - usize::from(message_blob.is_some());
    if n_files > MAX_OFFER_FILES || n_files as u64 > st.cfg.max_blobs_per_item {
        return Err(ApiError::field("/blob_ids", "too many blobs"));
    }
    if envelope.len() as u64 > st.cfg.contact_max_envelope_bytes {
        return Err(ApiError::payload_too_large(
            st.cfg.contact_max_envelope_bytes,
        ));
    }
    let (dev, me, now) = (ctx.dev()?.clone(), ctx.space()?.clone(), ctx.now);
    let (ttl_ms, max_pending, max_item) = (
        i64::try_from(st.cfg.contact_offer_ttl_secs.saturating_mul(1000)).unwrap_or(i64::MAX),
        st.cfg.contact_max_pending_offers,
        st.cfg.max_item_blob_bytes,
    );
    let (status, v, other_space) = locked(&st, move |st| {
        // The link first (the one `404`), then the idempotence lookup, **then** the recipient's device
        // set: a post whose answer was lost is answered with the original, whatever the recipient's set
        // has become since (`api-v1.md` section 4.15.3).
        caller_ok(&me, &dev)?;
        let other = active_peer(st, &me, &peer)?;
        let hash = {
            let mut sorted: Vec<[u8; 16]> = blob_ids.clone();
            sorted.sort();
            let mut m = envelope.clone();
            for b in &sorted {
                m.extend_from_slice(b);
            }
            sha256(&m)
        };
        let ids: BTreeSet<[u8; 16]> = blob_ids.iter().copied().collect();
        if ids.len() != blob_ids.len() {
            return Err(ApiError::field("/blob_ids", "duplicate blob ids"));
        }
        // Idempotence first.
        let known = other.db.read_sync(|tx| {
            Ok(tx
                .query_row(
                    "SELECT sender_space, envelope_hash, created_at, expires_at FROM inbox_offers WHERE offer_id = ?1",
                    params![offer_id.to_vec()],
                    |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?)),
                )
                .optional()?)
        })?;
        if let Some((sender, h, created, expires)) = known {
            if sender == me.id && h == hash {
                return Ok((StatusCode::OK, offer_json(&offer_id, created, expires), None));
            }
            return Err(ApiError::new(Code::OfferIdConflict).detail("This offer_id is used by another offer."));
        }
        let (n, statements, capable) = device_set_state(&other)?;
        if statements > 1 {
            return Err(ApiError::new(Code::DeviceSetConflict)
                .detail("The recipient's device set is forked.")
                .with("n", n));
        }
        if capable.is_empty() {
            return Err(ApiError::new(Code::RecipientNotCapable)
                .detail("The recipient has no device that can receive offers."));
        }
        let recipients = match read_offer_header(&envelope)? {
            None => Vec::new(),
            Some(h) => {
                let good = h.offer_id == offer_id && h.sender_space == me.id && h.recipient_space == other.id;
                if !good {
                    return Err(ApiError::field("/envelope", "the header does not match the request"));
                }
                if h.recipients.iter().any(|r| !capable.contains(r)) {
                    return Err(ApiError::new(Code::DeviceSetStale)
                        .detail("The envelope is sealed to a device the recipient does not list.")
                        .with("n", n));
                }
                h.recipients
            }
        };
        // Blobs: reserved for this link by this sender, complete, attached to nothing. The message's
        // is bounded like an item's payload, and is not counted with the files.
        let mut total: u64 = 0;
        for id in &blob_ids {
            let row = other.db.read_sync(|tx| {
                Ok(tx
                    .query_row(
                        "SELECT size, complete, offer_id IS NOT NULL FROM inbox_blobs WHERE blob_id = ?1 AND sender_space = ?2",
                        params![id.to_vec(), me.id.to_vec()],
                        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)),
                    )
                    .optional()?)
            })?;
            let Some((size, complete, attached)) = row else {
                return Err(ApiError::not_found());
            };
            if complete == 0 {
                return Err(ApiError::new(Code::BlobIncomplete).detail("A blob is not completely uploaded."));
            }
            if attached != 0 {
                return Err(ApiError::new(Code::BlobAttached).detail("A blob is already attached."));
            }
            let size = u64::try_from(size).unwrap_or(0);
            if message_blob == Some(*id) {
                let max = encrypted_attachment_len(MAX_PAYLOAD_LEN as u64);
                if size > max {
                    return Err(ApiError::payload_too_large(max));
                }
            } else {
                total = total.saturating_add(size);
            }
        }
        if total > max_item {
            return Err(ApiError::payload_too_large(max_item));
        }
        let (created, expires) = (now, now.saturating_add(ttl_ms));
        other.db.write_sync(|tx| {
            let pending: i64 = tx.query_row(
                "SELECT COUNT(*) FROM inbox_offers WHERE sender_space = ?1 AND state IN ('pending', 'claimed')",
                params![me.id.to_vec()],
                |r| r.get(0),
            )?;
            if u64::try_from(pending).unwrap_or(u64::MAX) >= max_pending {
                return Err(ApiError::new(Code::OfferLimit)
                    .detail("Too many pending offers on this link.")
                    .with("contact_max_pending_offers", max_pending));
            }
            let seq = next_seq(tx)?;
            tx.execute(
                "INSERT INTO inbox_offers (offer_id, sender_space, sender_device, envelope, envelope_hash, recipients, state, created_at, expires_at, seq)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7, ?8, ?9)",
                params![
                    offer_id.to_vec(), me.id.to_vec(), dev.device_id, envelope, hash.to_vec(),
                    recipients.concat(), created, expires, seq
                ],
            )?;
            for id in &blob_ids {
                tx.execute(
                    "UPDATE inbox_blobs SET offer_id = ?2 WHERE blob_id = ?1",
                    params![id.to_vec(), offer_id.to_vec()],
                )?;
            }
            if let Some(m) = message_blob {
                tx.execute(
                    "INSERT OR REPLACE INTO inbox_message_blobs (offer_id, blob_id) VALUES (?1, ?2)",
                    params![offer_id.to_vec(), m.to_vec()],
                )?;
            }
            Ok(Tx::Commit(()))
        })?;
        Ok((StatusCode::CREATED, offer_json(&offer_id, created, expires), Some(other)))
    })
    .await?;
    if let Some(space) = other_space {
        ring_inbox(&st, &space, offer_id, crate::push::Urgency::Request, None).await;
    }
    Ok(json(status, v))
}

fn offer_json(id: &[u8; 16], created: i64, expires: i64) -> Value {
    json!({ "offer_id": uuid_format(id), "created_at": ts_format(created), "expires_at": ts_format(expires) })
}

/// The sender's view of an offer's state.
fn sender_state(state: &str) -> &'static str {
    match state {
        "pending" | "claimed" => "pending",
        "accepted" => "accepted",
        "withdrawn" => "withdrawn",
        _ => "not_accepted",
    }
}

/// `GET /v1/contacts/links/{peer}/offers/{offer_id}`.
pub async fn offer_status(
    State(st): State<AppState>,
    Path((peer, offer)): Path<(String, String)>,
    req: Request,
) -> ApiResult<Response> {
    enabled(&st)?;
    let (ctx, _b) = gate(&st, req, Gate::bearer(&[Rl::Device])).await?;
    let (peer, id) = (parse_peer(&peer)?, parse_id(&offer, "/offer_id")?);
    let (dev, me) = (ctx.dev()?.clone(), ctx.space()?.clone());
    let v = locked(&st, move |st| {
        caller_ok(&me, &dev)?;
        let other = active_peer(st, &me, &peer)?;
        other.db.read_sync(|tx| {
            let r = tx
                .query_row(
                    "SELECT state, created_at, expires_at FROM inbox_offers WHERE offer_id = ?1 AND sender_space = ?2",
                    params![id.to_vec(), me.id.to_vec()],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)),
                )
                .optional()?;
            let (state, created, expires) = r.ok_or_else(ApiError::not_found)?;
            Ok(json!({ "state": sender_state(&state), "created_at": ts_format(created), "expires_at": ts_format(expires) }))
        })
    })
    .await?;
    Ok(json(StatusCode::OK, v))
}

/// `DELETE /v1/contacts/links/{peer}/offers/{offer_id}`: withdrawal.
pub async fn withdraw_offer(
    State(st): State<AppState>,
    Path((peer, offer)): Path<(String, String)>,
    req: Request,
) -> ApiResult<Response> {
    enabled(&st)?;
    let (ctx, _b) = gate(&st, req, Gate::bearer(&[Rl::Device])).await?;
    let (peer, id) = (parse_peer(&peer)?, parse_id(&offer, "/offer_id")?);
    let (dev, me, now) = (ctx.dev()?.clone(), ctx.space()?.clone(), ctx.now);
    let (other_space, changed) = locked(&st, move |st| {
        caller_ok(&me, &dev)?;
        let other = active_peer(st, &me, &peer)?;
        let mut purge = Vec::new();
        let changed = other.db.write_sync(|tx| {
            let r = tx
                .query_row(
                    "SELECT state, lease_until FROM inbox_offers WHERE offer_id = ?1 AND sender_space = ?2",
                    params![id.to_vec(), me.id.to_vec()],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?)),
                )
                .optional()?;
            let (state, lease) = r.ok_or_else(ApiError::not_found)?;
            let live = state == "claimed" && lease.is_some_and(|l| l > now);
            let changed = match state.as_str() {
                "withdrawn" => false,
                "accepted" => return Err(ApiError::new(Code::OfferClosed).detail("Already received.")),
                _ if live => return Err(ApiError::new(Code::OfferClaimed).detail("The recipient is importing it.")),
                "pending" | "claimed" => {
                    close_offer(tx, &id, "withdrawn", now, &mut purge)?;
                    true
                }
                // Refused, expired or dropped: the sender only ever reads "not accepted".
                _ => false,
            };
            Ok(Tx::Commit(changed))
        })?;
        unlink(&other, &purge);
        Ok((other, changed))
    })
    .await?;
    // Only a withdrawal that happened rings: a repeat, or an offer already closed, is silent. The
    // caller is in the sender's space; the recipient's devices are the ones that dismiss the request.
    if changed {
        ring_inbox(&st, &other_space, id, crate::push::Urgency::Normal, None).await;
    }
    Ok(empty(StatusCode::NO_CONTENT))
}

// ---------------------------------------------------------------------------------------------
// Inbox (§4.15.4)
// ---------------------------------------------------------------------------------------------

struct OfferRow {
    recipients: Vec<u8>,
    state: String,
    expires_at: i64,
    claim_device: Option<String>,
    lease_until: Option<i64>,
    claim_started: Option<i64>,
    item_id: Option<Vec<u8>>,
}

fn offer_row(tx: &Connection, id: &[u8; 16]) -> ApiResult<Option<OfferRow>> {
    Ok(tx
        .query_row(
            "SELECT recipients, state, expires_at, claim_device, lease_until, claim_started, item_id
             FROM inbox_offers WHERE offer_id = ?1",
            params![id.to_vec()],
            |r| {
                Ok(OfferRow {
                    recipients: r.get(0)?,
                    state: r.get(1)?,
                    expires_at: r.get(2)?,
                    claim_device: r.get(3)?,
                    lease_until: r.get(4)?,
                    claim_started: r.get(5)?,
                    item_id: r.get(6)?,
                })
            },
        )
        .optional()?)
}

impl OfferRow {
    /// Whether this device is one the offer is sealed to (an empty list: every device).
    fn visible_to(&self, dev: &Dev) -> bool {
        self.recipients.is_empty()
            || self
                .recipients
                .chunks(32)
                .any(|c| c == dev.sign_pk.as_slice())
    }

    /// The state as it stands at `now`: a lease that ran out is a `pending` offer again.
    fn effective(&self, now: i64) -> &str {
        let live = self.live_lease(now);
        match self.state.as_str() {
            "pending" | "claimed" if !live && self.expires_at <= now => "expired",
            "claimed" if !live => "pending",
            s => s,
        }
    }

    fn live_lease(&self, now: i64) -> bool {
        self.state == "claimed" && self.lease_until.is_some_and(|l| l > now)
    }
}

/// `GET /v1/contacts/inbox`.
pub async fn inbox(State(st): State<AppState>, req: Request) -> ApiResult<Response> {
    enabled(&st)?;
    let (ctx, _b) = gate(&st, req, Gate::bearer(&[Rl::Device])).await?;
    let (dev, now) = (ctx.dev()?.clone(), ctx.now);
    let v = ctx
        .space()?
        .db
        .read(move |tx| {
            store::require_caller(tx, &dev)?;
            let mut s = tx.prepare(
                "SELECT offer_id, sender_space, envelope, state, created_at, expires_at, claim_device, lease_until, recipients, closed_at, seq
                 FROM inbox_offers WHERE state IN ('pending', 'claimed') OR closed_at > ?1 ORDER BY seq",
            )?;
            let rows = s
                .query_map(params![now - CLOSED_WINDOW_MS], |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, Vec<u8>>(2)?, r.get::<_, String>(3)?,
                        r.get::<_, i64>(4)?, r.get::<_, i64>(5)?, r.get::<_, Option<String>>(6)?, r.get::<_, Option<i64>>(7)?,
                        r.get::<_, Vec<u8>>(8)?, r.get::<_, Option<i64>>(9)?, r.get::<_, i64>(10)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let (mut offers, mut closed, mut top) = (Vec::new(), Vec::new(), 0i64);
            for (id, sender, env, state, created, expires, claimer, lease, recips, closed_at, seq) in rows {
                let row = OfferRow {
                    recipients: recips, state, expires_at: expires,
                    claim_device: claimer.clone(), lease_until: lease, claim_started: None, item_id: None,
                };
                if !row.visible_to(&dev) {
                    continue;
                }
                top = top.max(seq);
                match row.effective(now) {
                    "pending" => offers.push(json!({
                        "offer_id": uuid_format(&id), "sender_space_id": uuid_format(&sender), "envelope": wire::b64_encode(&env),
                        "envelope_size": env.len(), "state": "pending", "claimed_by_me": false,
                        "created_at": ts_format(created), "expires_at": ts_format(expires),
                        "blobs": inbox_blob_list(tx, &id)?,
                    })),
                    "claimed" => offers.push(json!({
                        "offer_id": uuid_format(&id), "sender_space_id": uuid_format(&sender), "envelope": wire::b64_encode(&env),
                        "envelope_size": env.len(), "state": "claimed", "claimed_by_me": claimer.as_deref() == Some(dev.device_id.as_str()),
                        "created_at": ts_format(created), "expires_at": ts_format(expires),
                        "blobs": inbox_blob_list(tx, &id)?,
                    })),
                    other => {
                        let outcome = match other {
                            "accepted" => "accepted",
                            "refused" => "refused",
                            "expired" => "expired",
                            _ => "withdrawn",
                        };
                        if closed_at.unwrap_or(expires) > now - CLOSED_WINDOW_MS {
                            closed.push(json!({ "offer_id": uuid_format(&id), "outcome": outcome }));
                        }
                    }
                }
            }
            Ok(json!({ "inbox_seq": top, "offers": offers, "closed": closed }))
        })
        .await?;
    Ok(json(StatusCode::OK, v))
}

fn inbox_blob_list(tx: &Connection, offer_id: &[u8]) -> ApiResult<Vec<Value>> {
    let mut s =
        tx.prepare("SELECT blob_id, size FROM inbox_blobs WHERE offer_id = ?1 ORDER BY blob_id")?;
    let rows = s
        .query_map(params![offer_id], |r| Ok(json!({ "blob_id": uuid_format(&r.get::<_, Vec<u8>>(0)?), "size": r.get::<_, i64>(1)? })))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// `GET|HEAD /v1/contacts/inbox/{offer_id}/blobs/{blob_id}`: only while the caller holds the live lease,
/// except the blob of the offer's message, which any device the offer is sealed to reads while the
/// offer is open (pending or claimed), so that the message is shown before anyone answers.
pub async fn download(
    State(st): State<AppState>,
    Path((offer, blob)): Path<(String, String)>,
    req: Request,
) -> ApiResult<Response> {
    enabled(&st)?;
    let (ctx, _b) = gate(&st, req, Gate::bearer(&[Rl::DeviceContactParts])).await?;
    let (oid, bid) = (parse_id(&offer, "/offer_id")?, parse_id(&blob, "/blob_id")?);
    let (dev, now, space) = (ctx.dev()?.clone(), ctx.now, ctx.space()?.clone());
    let (size, complete) = space
        .db
        .read(move |tx| {
            store::require_caller(tx, &dev)?;
            let row = offer_row(tx, &oid)?
                .filter(|r| r.visible_to(&dev))
                .ok_or_else(ApiError::not_found)?;
            let holder =
                row.live_lease(now) && row.claim_device.as_deref() == Some(dev.device_id.as_str());
            let message = matches!(row.effective(now), "pending" | "claimed")
                && message_blob_of(tx, &oid)?.as_deref() == Some(bid.as_slice());
            if !holder && !message {
                return Err(ApiError::new(Code::OfferNotClaimed)
                    .detail("Claim the offer before downloading."));
            }
            let b = tx
                .query_row(
                    "SELECT size, complete FROM inbox_blobs WHERE blob_id = ?1 AND offer_id = ?2",
                    params![bid.to_vec(), oid.to_vec()],
                    |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? != 0)),
                )
                .optional()?;
            b.ok_or_else(ApiError::not_found)
        })
        .await?;
    if !complete {
        return Err(
            ApiError::new(Code::BlobIncomplete).detail("The blob is not completely uploaded.")
        );
    }
    let size = u64::try_from(size).unwrap_or(0);
    let etag = format!("\"{}\"", uuid_format(&bid));
    let header = |name: &str| {
        ctx.parts
            .headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    };
    let honour = header("if-range").is_none_or(|v| v.trim() == etag);
    let window = match header(RANGE.as_str()) {
        Some(r) if honour => parse_range(&r, size),
        _ => Window::Full,
    };
    let (status, start, end) = match window {
        Window::Full => (StatusCode::OK, 0, size.saturating_sub(1)),
        Window::Partial(a, b) => (StatusCode::PARTIAL_CONTENT, a, b),
        Window::Unsatisfiable => {
            return Err(ApiError::new(Code::RangeNotSatisfiable)
                .detail("The Range header cannot be satisfied.")
                .header(CONTENT_RANGE, &format!("bytes */{size}")));
        }
    };
    let len = if size == 0 { 0 } else { end - start + 1 };
    let body = if ctx.parts.method == Method::HEAD {
        Body::empty()
    } else {
        let mut file = tokio::fs::File::open(inbox_path(&space, &bid)).await?;
        file.seek(SeekFrom::Start(start)).await?;
        Body::from_stream(ReaderStream::with_capacity(file.take(len), 64 * 1024))
    };
    let mut resp = Response::new(body);
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    h.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    h.insert(CONTENT_LENGTH, HeaderValue::from(len));
    h.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    h.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(ETAG, v);
    }
    if status == StatusCode::PARTIAL_CONTENT {
        if let Ok(v) = HeaderValue::from_str(&format!("bytes {start}-{end}/{size}")) {
            h.insert(CONTENT_RANGE, v);
        }
    }
    Ok(resp)
}

/// `POST /v1/contacts/inbox/{offer_id}/claim`.
pub async fn claim(
    State(st): State<AppState>,
    Path(offer): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    enabled(&st)?;
    let (ctx, _b) = gate(&st, req, Gate::bearer(&[Rl::Device])).await?;
    let id = parse_id(&offer, "/offer_id")?;
    let (dev, now) = (ctx.dev()?.clone(), ctx.now);
    let lease_ms =
        i64::try_from(st.cfg.contact_claim_lease_secs.saturating_mul(1000)).unwrap_or(i64::MAX);
    let until = ctx
        .space()?
        .db
        .write(move |tx| {
            store::require_caller(tx, &dev)?;
            let row = offer_row(tx, &id)?.filter(|r| r.visible_to(&dev)).ok_or_else(ApiError::not_found)?;
            let closed = || ApiError::new(Code::OfferClosed).detail("The offer is closed.");
            match row.effective(now) {
                "pending" => {}
                "claimed" => {
                    if row.claim_device.as_deref() != Some(dev.device_id.as_str()) {
                        return Err(ApiError::new(Code::OfferClaimed).detail("Another device is importing it."));
                    }
                    if row.claim_started.is_some_and(|s| now - s >= LEASE_MAX_MS) {
                        return Err(ApiError::new(Code::OfferClaimed).detail("The claim is too old to be renewed."));
                    }
                }
                _ => return Err(closed()),
            }
            let until = now.saturating_add(lease_ms);
            let started = if row.live_lease(now) && row.claim_device.as_deref() == Some(dev.device_id.as_str()) {
                row.claim_started.unwrap_or(now)
            } else {
                now
            };
            let seq = next_seq(tx)?;
            tx.execute(
                "UPDATE inbox_offers SET state = 'claimed', claim_device = ?2, lease_until = ?3, claim_started = ?4, seq = ?5 WHERE offer_id = ?1",
                params![id.to_vec(), dev.device_id, until, started, seq],
            )?;
            Ok(until)
        })
        .await?;
    Ok(json(
        StatusCode::OK,
        json!({ "lease_expires_at": ts_format(until) }),
    ))
}

/// `POST /v1/contacts/inbox/{offer_id}/release`.
pub async fn release(
    State(st): State<AppState>,
    Path(offer): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    enabled(&st)?;
    let (ctx, _b) = gate(&st, req, Gate::bearer(&[Rl::Device])).await?;
    let id = parse_id(&offer, "/offer_id")?;
    let dev = ctx.dev()?.clone();
    ctx.space()?
        .db
        .write(move |tx| {
            store::require_caller(tx, &dev)?;
            let row = offer_row(tx, &id)?.filter(|r| r.visible_to(&dev)).ok_or_else(ApiError::not_found)?;
            if row.state == "claimed" && row.claim_device.as_deref() == Some(dev.device_id.as_str()) {
                let seq = next_seq(tx)?;
                tx.execute(
                    "UPDATE inbox_offers SET state = 'pending', claim_device = NULL, lease_until = NULL, claim_started = NULL, seq = ?2 WHERE offer_id = ?1",
                    params![id.to_vec(), seq],
                )?;
            }
            Ok(())
        })
        .await?;
    Ok(empty(StatusCode::NO_CONTENT))
}

/// `POST /v1/contacts/inbox/{offer_id}/commit`.
pub async fn commit(
    State(st): State<AppState>,
    Path(offer): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    enabled(&st)?;
    let (ctx, body) = gate(&st, req, Gate::bearer(&[Rl::Device])).await?;
    let mut o = json_body(&ctx.parts, body, st.cfg.max_json_body_bytes, true).await?;
    let item = o.uuid("item_id", true);
    let id = parse_id(&offer, "/offer_id")?;
    o.finish()?;
    let item = item.ok_or_else(|| ApiError::internal("validated field missing"))?;
    let (dev, now, space) = (ctx.dev()?.clone(), ctx.now, ctx.space()?.clone());
    let space2 = space.clone();
    let author = dev.device_id.clone();
    let (purge, changed) = space
        .db
        .write(move |tx| {
            store::require_caller(tx, &dev)?;
            let row = offer_row(tx, &id)?
                .filter(|r| r.visible_to(&dev))
                .ok_or_else(ApiError::not_found)?;
            if row.state == "accepted" {
                return if row.item_id.as_deref() == Some(item.as_slice()) {
                    Ok((Vec::new(), false))
                } else {
                    Err(ApiError::new(Code::OfferClosed)
                        .detail("The offer was accepted with another item."))
                };
            }
            if !(row.live_lease(now) && row.claim_device.as_deref() == Some(dev.device_id.as_str()))
            {
                return Err(if row.live_lease(now) {
                    ApiError::new(Code::OfferClaimed).detail("Another device holds the lease.")
                } else {
                    ApiError::new(Code::OfferClosed)
                        .detail("The offer is not claimed by this device any more.")
                });
            }
            // The item must exist in this space, posted by this device: no receipt without a copy.
            let exists: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM items WHERE item_id = ?1 AND sender = ?2",
                    params![item.to_vec(), dev.device_id],
                    |r| r.get(0),
                )
                .optional()?;
            if exists.is_none() {
                return Err(ApiError::field(
                    "/item_id",
                    "no item of this device has this id",
                ));
            }
            let mut out = Vec::new();
            close_offer(tx, &id, "accepted", now, &mut out)?;
            tx.execute(
                "UPDATE inbox_offers SET item_id = ?2 WHERE offer_id = ?1",
                params![id.to_vec(), item.to_vec()],
            )?;
            Ok((out, true))
        })
        .await?;
    unlink(&space2, &purge);
    // The other devices of the recipient dismiss the request; the one that imported it knows.
    if changed {
        ring_inbox(
            &st,
            &space2,
            id,
            crate::push::Urgency::Normal,
            Some(&author),
        )
        .await;
    }
    Ok(json(
        StatusCode::OK,
        json!({ "offer_id": uuid_format(&id), "item_id": uuid_format(&item) }),
    ))
}

/// `POST /v1/contacts/inbox/{offer_id}/refuse`.
pub async fn refuse(
    State(st): State<AppState>,
    Path(offer): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    enabled(&st)?;
    let (ctx, _b) = gate(&st, req, Gate::bearer(&[Rl::Device])).await?;
    let id = parse_id(&offer, "/offer_id")?;
    let (dev, now, space) = (ctx.dev()?.clone(), ctx.now, ctx.space()?.clone());
    let space2 = space.clone();
    let author = dev.device_id.clone();
    let (purge, changed) = space
        .db
        .write(move |tx| {
            store::require_caller(tx, &dev)?;
            let row = offer_row(tx, &id)?
                .filter(|r| r.visible_to(&dev))
                .ok_or_else(ApiError::not_found)?;
            match row.effective(now) {
                "accepted" => {
                    return Err(ApiError::new(Code::OfferClosed).detail("The offer was accepted."))
                }
                "pending" => {}
                "claimed" if row.claim_device.as_deref() == Some(dev.device_id.as_str()) => {}
                "claimed" => {
                    return Err(
                        ApiError::new(Code::OfferClaimed).detail("Another device is importing it.")
                    )
                }
                // Already refused, withdrawn or expired: nothing changes, nothing rings.
                _ => return Ok((Vec::new(), false)),
            }
            let mut out = Vec::new();
            close_offer(tx, &id, "refused", now, &mut out)?;
            Ok((out, true))
        })
        .await?;
    unlink(&space2, &purge);
    if changed {
        ring_inbox(&st, &space, id, crate::push::Urgency::Normal, Some(&author)).await;
    }
    Ok(empty(StatusCode::NO_CONTENT))
}

// ---------------------------------------------------------------------------------------------
// Maintenance (§8.3)
// ---------------------------------------------------------------------------------------------

/// One pass on one space: leases that ran out, offers past their lifetime, reservations without an
/// offer, closed rows past `event_retention_days`. Returns the number of blobs collected and the rings
/// to send (async, once the contact lock is released) for the offers that changed state.
pub fn sweep(st: &crate::state::Inner, space: &Arc<Space>, now: i64) -> (u64, Vec<Ring>) {
    let (ttl, retention) = (
        i64::try_from(st.cfg.contact_reservation_ttl_secs.saturating_mul(1000)).unwrap_or(i64::MAX),
        i64::try_from(st.cfg.event_retention_days.saturating_mul(86_400_000)).unwrap_or(i64::MAX),
    );
    let mut purge = Vec::new();
    let mut changed: Vec<Vec<u8>> = Vec::new();
    let r = space.db.write_sync(|tx| {
        // A lease that ran out: the offer is pending again.
        let mut s = tx.prepare("SELECT offer_id FROM inbox_offers WHERE state = 'claimed' AND lease_until <= ?1")?;
        let lapsed: Vec<Vec<u8>> = s.query_map(params![now], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        for id in &lapsed {
            let seq = next_seq(tx)?;
            tx.execute(
                "UPDATE inbox_offers SET state = 'pending', claim_device = NULL, lease_until = NULL, claim_started = NULL, seq = ?2 WHERE offer_id = ?1",
                params![id, seq],
            )?;
        }
        changed.extend(lapsed.iter().cloned());
        // Past its lifetime (a live lease finishes first).
        let mut s = tx.prepare("SELECT offer_id FROM inbox_offers WHERE state = 'pending' AND expires_at <= ?1")?;
        let ids: Vec<Vec<u8>> = s.query_map(params![now], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        for id in &ids {
            close_offer(tx, id, "expired", now, &mut purge)?;
        }
        changed.extend(ids.iter().cloned());
        // Reservations that no offer ever claimed.
        let mut s = tx.prepare("SELECT blob_id FROM inbox_blobs WHERE offer_id IS NULL AND last_activity <= ?1")?;
        let loose: Vec<Vec<u8>> = s.query_map(params![now.saturating_sub(ttl)], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        for b in loose {
            tx.execute("DELETE FROM inbox_blobs WHERE blob_id = ?1", params![b])?;
            if let Ok(a) = <[u8; 16]>::try_from(b.as_slice()) {
                purge.push(a);
            }
        }
        tx.execute(
            "DELETE FROM inbox_offers WHERE closed_at IS NOT NULL AND closed_at <= ?1",
            params![now.saturating_sub(retention)],
        )?;
        tx.execute(
            "DELETE FROM inbox_message_blobs WHERE offer_id NOT IN (SELECT offer_id FROM inbox_offers)",
            [],
        )?;
        // Tombstones of removed links go with the retention too (the registered halves stay).
        tx.execute(
            "DELETE FROM contact_links WHERE state = 'removed' AND registered_at <= ?1",
            params![now.saturating_sub(retention)],
        )?;
        Ok(Tx::Commit(()))
    });
    let rings = if r.is_ok() {
        unlink(space, &purge);
        // A lapsed lease that also expired in this pass rings once.
        changed.sort();
        changed.dedup();
        changed
            .iter()
            .filter_map(|id| Ring::new(space, id, crate::push::Urgency::Normal, None))
            .collect()
    } else {
        Vec::new()
    };
    (purge.len() as u64, rings)
}

/// A space is going away: its link halves, the peers' halves, and every offer and blob it deposited
/// in other inboxes disappear (`api-v1.md` §4.15.8). Blocking; called before the space is unregistered.
pub fn forget_space(spaces: &crate::spaces::Spaces, gone: &SpaceId) {
    let _guard = spaces.contact_lock();
    for other in spaces.list() {
        if &other.id == gone {
            continue;
        }
        let mut purge = Vec::new();
        let r = other.db.write_sync(|tx| {
            tx.execute(
                "DELETE FROM contact_links WHERE peer_space = ?1",
                params![gone.to_vec()],
            )?;
            let mut s = tx.prepare("SELECT offer_id FROM inbox_offers WHERE sender_space = ?1")?;
            let ids: Vec<Vec<u8>> = s
                .query_map(params![gone.to_vec()], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for id in &ids {
                purge_offer_blobs(tx, id, &mut purge)?;
            }
            tx.execute(
                "DELETE FROM inbox_offers WHERE sender_space = ?1",
                params![gone.to_vec()],
            )?;
            let mut s = tx.prepare("SELECT blob_id FROM inbox_blobs WHERE sender_space = ?1")?;
            let loose: Vec<Vec<u8>> = s
                .query_map(params![gone.to_vec()], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for b in loose {
                tx.execute("DELETE FROM inbox_blobs WHERE blob_id = ?1", params![b])?;
                if let Ok(a) = <[u8; 16]>::try_from(b.as_slice()) {
                    purge.push(a);
                }
            }
            Ok(Tx::Commit(()))
        });
        if r.is_ok() {
            unlink(&other, &purge);
        }
    }
}
