//! Contact channels (`api-v1.md` §4.15.1): the rendezvous mailbox of the contact exchange. The same
//! machine as the pairing channels (`pairing.rs`) with **its own tables, routes, open-channel limit and
//! rate-limit buckets**; the channel numbers are one pool for the relay. A contact channel is unknown
//! to every pairing route and a pairing channel is unknown to every route here.

use axum::extract::{Path, Request, State};
use axum::response::Response;

use super::pairing::{
    claim_with, close_with, create_with, get_messages_with, post_message_with, CONTACT_SPEC,
};
use crate::error::ApiResult;
use crate::state::AppState;

/// `POST /v1/contacts/channels`.
pub async fn create(State(st): State<AppState>, req: Request) -> ApiResult<Response> {
    create_with(&st, req, &CONTACT_SPEC).await
}

/// `POST /v1/contacts/channels/{channel_id}/claim`.
pub async fn claim(
    State(st): State<AppState>,
    Path(channel_id): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    claim_with(&st, channel_id, req, &CONTACT_SPEC).await
}

/// `POST /v1/contacts/channels/{channel_id}/messages`.
pub async fn post_message(
    State(st): State<AppState>,
    Path(channel_id): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    post_message_with(&st, channel_id, req, &CONTACT_SPEC).await
}

/// `GET /v1/contacts/channels/{channel_id}/messages?after=&wait=`.
pub async fn get_messages(
    State(st): State<AppState>,
    Path(channel_id): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    get_messages_with(&st, channel_id, req, &CONTACT_SPEC).await
}

/// `DELETE /v1/contacts/channels/{channel_id}`.
pub async fn close(
    State(st): State<AppState>,
    Path(channel_id): Path<String>,
    req: Request,
) -> ApiResult<Response> {
    close_with(&st, channel_id, req, &CONTACT_SPEC).await
}
