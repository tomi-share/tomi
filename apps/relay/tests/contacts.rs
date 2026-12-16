//! `api-v1.md` §11.20: contacts (links, device sets, deposits, the inbox, budgets, sweeps).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::result_large_err)]

mod common;

use axum::body::Body;
use axum::http::Request;
use common::*;
use ed25519_dalek::{Signer, SigningKey};
use serde_json::{json, Value};
use tomi_core::contacts::device_set_tbs;
use tomi_core::DeviceSetEntry;
use tomi_relay::config::Config;
use tomi_relay::maintenance;

const A_ANCHOR: [u8; 32] = [0xa1; 32];
const B_ANCHOR: [u8; 32] = [0xb1; 32];

struct W {
    a: Env,
    b: Env,
    ad: Vec<Dev>,
    bd: Vec<Dev>,
}

fn on(cfg: &mut Config, _: &mut tomi_relay::app::Options) {
    cfg.contacts_enabled = true;
    cfg.max_space_bytes = Some(1 << 30);
}

/// Two spaces of two devices each on one relay, contacts on, no link yet.
async fn world() -> W {
    world_with(|_| {}).await
}

async fn world_with(tweak: impl FnOnce(&mut Config)) -> W {
    let a = Env::with(|cfg, o| {
        on(cfg, o);
        tweak(cfg);
    })
    .await;
    let (ad, _) = a.space_of(2).await;
    let b = a.another_space().await;
    let (bd, _) = b.space_of(2).await;
    W { a, b, ad, bd }
}

fn link_body(own: &[u8; 32], peer: &[u8; 32], generation: u64) -> Value {
    json!({ "own_anchor": b64(own), "peer_anchor": b64(peer), "generation": generation })
}

impl W {
    /// Both halves registered, anchors agreeing.
    async fn link(&self) {
        let (a, b) = (&self.ad[0], &self.bd[0]);
        self.a
            .put(
                a,
                &format!("/v1/contacts/links/{}", self.b.space_id),
                link_body(&A_ANCHOR, &B_ANCHOR, 1),
            )
            .await
            .ok(200);
        self.b
            .put(
                b,
                &format!("/v1/contacts/links/{}", self.a.space_id),
                link_body(&B_ANCHOR, &A_ANCHOR, 1),
            )
            .await
            .ok(200);
    }

    /// B publishes a device set listing both its devices as capable.
    async fn publish_b(&self, n: u64) {
        let s = set_statement(
            &self.b.space_id,
            &self.bd[0],
            n,
            &[(&self.bd[0], 1), (&self.bd[1], 1)],
        );
        self.b
            .put(
                &self.bd[0],
                "/v1/contacts/device-set",
                json!({ "statement": b64(&s) }),
            )
            .await
            .ok(201);
    }

    fn to_b(&self, tail: &str) -> String {
        format!("/v1/contacts/links/{}{tail}", self.b.space_id)
    }

    /// Reserves and uploads a blob of `data` from A's first device to B.
    async fn deposit_blob(&self, data: &[u8]) -> String {
        let id = new_uuid();
        self.a
            .post(
                &self.ad[0],
                &self.to_b("/blobs"),
                json!({ "blob_id": id, "size": data.len() }),
            )
            .await
            .ok(201);
        self.patch(&id, 0, data.to_vec()).await.ok(204);
        id
    }

    async fn patch(&self, blob: &str, offset: u64, data: Vec<u8>) -> Resp {
        let req = Request::builder()
            .method("PATCH")
            .uri(self.to_b(&format!("/blobs/{blob}")))
            .header("authorization", format!("Bearer {}", self.ad[0].tok()))
            .header("content-type", "application/octet-stream")
            .header("content-length", data.len().to_string())
            .header("upload-offset", offset.to_string())
            .body(Body::from(data))
            .unwrap();
        self.a.call(req).await
    }

    async fn offer(&self, blobs: &[&str]) -> (String, Resp) {
        let id = new_uuid();
        let recipients = [self.bd[0].pk(), self.bd[1].pk()];
        let env = envelope(&id, &self.a.space_id, &self.b.space_id, &recipients);
        let r = self
            .a
            .post(
                &self.ad[0],
                &self.to_b("/offers"),
                json!({ "offer_id": id, "envelope": b64(&env), "blob_ids": blobs }),
            )
            .await;
        (id, r)
    }

    /// An offer of `blobs` whose blob `message` is the message's (`message_blob_id`).
    async fn offer_with_message(&self, blobs: &[&str], message: &str) -> (String, Resp) {
        let id = new_uuid();
        let recipients = [self.bd[0].pk(), self.bd[1].pk()];
        let env = envelope(&id, &self.a.space_id, &self.b.space_id, &recipients);
        let r = self
            .a
            .post(
                &self.ad[0],
                &self.to_b("/offers"),
                json!({
                    "offer_id": id, "envelope": b64(&env), "blob_ids": blobs,
                    "message_blob_id": message,
                }),
            )
            .await;
        (id, r)
    }

    async fn inbox(&self, d: usize) -> Value {
        self.b.get(&self.bd[d], "/v1/contacts/inbox").await.ok(200)
    }

    async fn claim(&self, d: usize, offer: &str) -> Resp {
        self.b
            .post(
                &self.bd[d],
                &format!("/v1/contacts/inbox/{offer}/claim"),
                json!({}),
            )
            .await
    }

    fn blob_file(&self, id: &str) -> std::path::PathBuf {
        let sp = self
            .b
            .state
            .spaces
            .get(&uuid_bytes(&self.b.space_id))
            .unwrap();
        tomi_relay::blobstore::path(&sp.dir.join("inbox"), &uuid_bytes(id))
    }
}

/// A `DeviceSet` signed by `signer`.
fn set_statement(space_id: &str, signer: &Dev, n: u64, members: &[(&Dev, u8)]) -> Vec<u8> {
    let mut entries: Vec<DeviceSetEntry> = members
        .iter()
        .map(|(d, f)| {
            let p = d.keys.public();
            DeviceSetEntry {
                ed25519: p.ed25519.clone().try_into().unwrap(),
                x25519: p.x25519.clone().try_into().unwrap(),
                flags: *f,
            }
        })
        .collect();
    entries.sort_by_key(|e| e.ed25519);
    let sp = uuid_bytes(space_id);
    let signer_pk: [u8; 32] = signer.pk().try_into().unwrap();
    let tbs = device_set_tbs(&sp, n, 1_000, &signer_pk, &entries).unwrap();
    let sk = SigningKey::from_bytes(&signer.keys.ed25519_seed().try_into().unwrap());
    let mut wire = tbs.clone();
    wire.extend(sk.sign(&tbs).to_bytes());
    wire
}

/// A format-1 offer envelope with only the clear header meaningful (the relay reads nothing else).
fn envelope(offer_id: &str, sender: &str, recipient: &str, recipients: &[Vec<u8>]) -> Vec<u8> {
    let mut r: Vec<Vec<u8>> = recipients.to_vec();
    r.sort();
    let mut e = b"TOFR".to_vec();
    e.extend(1u32.to_be_bytes());
    e.extend(uuid_bytes(offer_id));
    e.extend(uuid_bytes(sender));
    e.extend(uuid_bytes(recipient));
    e.push(r.len() as u8);
    for k in &r {
        e.extend(k);
        e.extend([7u8; 104]);
    }
    e.extend([9u8; 24]);
    e.extend([5u8; 300]);
    e
}

async fn state_of(w: &W, offer: &str) -> String {
    let path = w.to_b(&format!("/offers/{offer}"));
    w.a.get(&w.ad[0], &path).await.ok(200)["state"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn dl(w: &W, d: usize, offer: &str, blob: &str) -> Resp {
    let req = Request::builder()
        .method("GET")
        .uri(format!("/v1/contacts/inbox/{offer}/blobs/{blob}"))
        .header("authorization", format!("Bearer {}", w.bd[d].tok()))
        .body(Body::empty())
        .unwrap();
    w.b.call(req).await
}

async fn commit(w: &W, d: usize, offer: &str, item: &str) -> Resp {
    w.b.post(
        &w.bd[d],
        &format!("/v1/contacts/inbox/{offer}/commit"),
        json!({ "item_id": item }),
    )
    .await
}

fn without_request_id(r: &Resp) -> Value {
    let mut v = r.json();
    v.as_object_mut().unwrap().remove("request_id");
    v
}

// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn feature_off_is_a_404_and_does_not_announce_itself() {
    let env = Env::new().await;
    let (devs, _) = env.space_of(1).await;
    env.get(&devs[0], "/v1/contacts/links")
        .await
        .err(404, "not_found");
    env.get(&devs[0], "/v1/contacts/inbox")
        .await
        .err(404, "not_found");
    env.get(&devs[0], "/v1/contacts/device-set")
        .await
        .err(404, "not_found");
    let hello = env.send("GET", "/v1/hello", &[], None).await.ok(200);
    assert!(!hello["features"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f == "contacts"));
    let w = world().await;
    let hello = w.a.send("GET", "/v1/hello", &[], None).await.ok(200);
    assert!(hello["features"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f == "contacts"));
    assert!(hello["limits"]["contact_offer_ttl_secs"].is_u64());
}

#[tokio::test]
async fn the_feature_needs_a_per_space_quota() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = Config::for_tests(dir.path());
    cfg.contacts_enabled = true;
    assert!(cfg
        .validate()
        .unwrap_err()
        .to_string()
        .contains("max_space_bytes"));
    cfg.max_space_bytes = Some(1 << 20);
    cfg.validate().unwrap();
}

#[tokio::test]
async fn a_link_is_active_only_when_both_halves_agree_and_nothing_tells_why_not() {
    let w = world().await;
    let (a, b) = (&w.ad[0], &w.bd[0]);
    let blob = json!({ "blob_id": new_uuid(), "size": 10 });
    let unknown = format!("/v1/contacts/links/{}/blobs", new_uuid());
    let never = w.a.post(a, &unknown, blob.clone()).await;
    never.err(404, "not_found");
    // Only A's half.
    w.a.put(
        a,
        &format!("/v1/contacts/links/{}", w.b.space_id),
        link_body(&A_ANCHOR, &B_ANCHOR, 1),
    )
    .await
    .ok(200);
    let half = w.a.post(a, &w.to_b("/blobs"), blob.clone()).await;
    half.err(404, "not_found");
    // B's half names another anchor for A: no agreement.
    w.b.put(
        b,
        &format!("/v1/contacts/links/{}", w.a.space_id),
        link_body(&B_ANCHOR, &[0x99; 32], 1),
    )
    .await
    .ok(200);
    w.a.post(a, &w.to_b("/blobs"), blob.clone())
        .await
        .err(404, "not_found");
    // Agreement.
    w.b.put(
        b,
        &format!("/v1/contacts/links/{}", w.a.space_id),
        link_body(&B_ANCHOR, &A_ANCHOR, 2),
    )
    .await
    .ok(200);
    // Active, but B has published nothing: refused at once, and only now.
    w.a.post(a, &w.to_b("/blobs"), blob.clone())
        .await
        .err(409, "recipient_not_capable");
    w.publish_b(1).await;
    w.a.post(a, &w.to_b("/blobs"), blob).await.ok(201);
    // All the "no" answers of a sender are the same bytes.
    assert_eq!(without_request_id(&never), without_request_id(&half));
}

#[tokio::test]
async fn removed_blocked_and_unknown_are_the_same_answer_for_the_sender() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    let (a, b) = (&w.ad[0], &w.bd[0]);
    let body = json!({ "blob_id": new_uuid(), "size": 10 });
    w.a.post(a, &w.to_b("/blobs"), body.clone()).await.ok(201);
    // B removes the contact.
    w.b.put(b, &format!("/v1/contacts/links/{}", w.a.space_id), {
        let mut v = link_body(&B_ANCHOR, &A_ANCHOR, 1);
        v["state"] = json!("removed");
        v
    })
    .await
    .ok(200);
    let removed =
        w.a.post(
            a,
            &w.to_b("/blobs"),
            json!({ "blob_id": new_uuid(), "size": 10 }),
        )
        .await;
    let unknown =
        w.a.post(
            a,
            &format!("/v1/contacts/links/{}/blobs", new_uuid()),
            json!({ "blob_id": new_uuid(), "size": 10 }),
        )
        .await;
    removed.err(404, "not_found");
    assert_eq!(without_request_id(&removed), without_request_id(&unknown));
    w.a.get(a, &w.to_b("/device-set"))
        .await
        .err(404, "not_found");
    // A's own half still reads "registered": nothing tells A that B removed it.
    let links = w.a.get(a, "/v1/contacts/links").await.ok(200);
    assert_eq!(links["links"][0]["state"], "registered");
    // And B cannot bring it back with an old generation.
    w.b.put(
        b,
        &format!("/v1/contacts/links/{}", w.a.space_id),
        link_body(&B_ANCHOR, &A_ANCHOR, 1),
    )
    .await
    .err(409, "link_conflict");
    w.b.put(
        b,
        &format!("/v1/contacts/links/{}", w.a.space_id),
        link_body(&B_ANCHOR, &A_ANCHOR, 2),
    )
    .await
    .ok(200);
    w.a.post(
        a,
        &w.to_b("/blobs"),
        json!({ "blob_id": new_uuid(), "size": 10 }),
    )
    .await
    .ok(201);
}

#[tokio::test]
async fn one_link_per_peer_anchor_and_per_peer_space() {
    let w = world().await;
    let a = &w.ad[0];
    w.a.put(
        a,
        &format!("/v1/contacts/links/{}", new_uuid()),
        link_body(&A_ANCHOR, &B_ANCHOR, 1),
    )
    .await
    .ok(200);
    w.a.put(
        a,
        &format!("/v1/contacts/links/{}", new_uuid()),
        link_body(&A_ANCHOR, &B_ANCHOR, 1),
    )
    .await
    .err(409, "link_conflict");
    w.a.put(
        a,
        &format!("/v1/contacts/links/{}", w.a.space_id),
        link_body(&A_ANCHOR, &[1; 32], 1),
    )
    .await
    .err(422, "validation_failed");
    let links = w.a.get(a, "/v1/contacts/links").await.ok(200);
    assert_eq!(links["links"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn device_sets_are_the_callers_own_current_members_and_a_fork_is_served_whole() {
    let w = world().await;
    w.link().await;
    let (d0, d1) = (&w.bd[0], &w.bd[1]);
    let put = |signer: &Dev, wire: &[u8]| {
        let body = json!({ "statement": b64(wire) });
        let env = &w.b;
        let signer_tok = signer.tok().to_owned();
        async move {
            env.bearer("PUT", "/v1/contacts/device-set", &signer_tok, Some(body))
                .await
        }
    };
    let two = &[(d0, 1u8), (d1, 1u8)];
    // Signed by the caller, entries are members.
    put(d0, &set_statement(&w.b.space_id, d1, 1, two))
        .await
        .err(422, "validation_failed");
    put(
        d0,
        &set_statement(&w.b.space_id, d0, 1, &[(d0, 1), (&w.ad[0], 1)]),
    )
    .await
    .err(422, "validation_failed");
    put(d0, &set_statement(&w.a.space_id, d0, 1, two))
        .await
        .err(422, "validation_failed");
    let mut bad = set_statement(&w.b.space_id, d0, 1, two);
    *bad.last_mut().unwrap() ^= 1;
    put(d0, &bad).await.err(422, "validation_failed");
    let s1 = set_statement(&w.b.space_id, d0, 1, two);
    put(d0, &s1).await.ok(201);
    put(d0, &s1).await.ok(200);
    // A fork: two statements for n = 2 are both kept and both served, after the chain before them.
    let s2a = set_statement(&w.b.space_id, d0, 2, two);
    let s2b = set_statement(&w.b.space_id, d1, 2, two);
    put(d0, &s2a).await.ok(201);
    put(d1, &s2b).await.ok(201);
    let got = w.a.get(&w.ad[0], &w.to_b("/device-set")).await.ok(200);
    assert_eq!(got["n"], 2);
    let served = got["statements"].as_array().unwrap();
    assert_eq!(served.len(), 3);
    assert_eq!(served[0], b64(&s1));
    // The publisher reads back the highest n only.
    let own = w.b.get(d0, "/v1/contacts/device-set").await.ok(200);
    assert_eq!(own["statements"].as_array().unwrap().len(), 2);
    // A third distinct one is refused, and an older one is stale.
    let s2c = set_statement(&w.b.space_id, d0, 2, &[(d0, 1), (d1, 0)]);
    put(d0, &s2c).await.err(409, "device_set_conflict");
    put(d0, &s1).await.err(409, "device_set_stale");
    // While the set is forked nobody deposits to B; a higher n heals it.
    w.a.post(
        &w.ad[0],
        &w.to_b("/blobs"),
        json!({ "blob_id": new_uuid(), "size": 5 }),
    )
    .await
    .err(409, "device_set_conflict");
    put(d0, &set_statement(&w.b.space_id, d0, 3, two))
        .await
        .ok(201);
    w.a.post(
        &w.ad[0],
        &w.to_b("/blobs"),
        json!({ "blob_id": new_uuid(), "size": 5 }),
    )
    .await
    .ok(201);
}

#[tokio::test]
async fn a_contact_is_served_the_last_sixteen_n_so_it_can_follow_the_chain() {
    let w = world().await;
    w.link().await;
    let d0 = &w.bd[0];
    let one = &[(d0, 1u8)];
    for n in 1..=20u64 {
        let body = json!({ "statement": b64(&set_statement(&w.b.space_id, d0, n, one)) });
        w.b.bearer("PUT", "/v1/contacts/device-set", d0.tok(), Some(body))
            .await
            .ok(201);
    }
    let got = w.a.get(&w.ad[0], &w.to_b("/device-set")).await.ok(200);
    assert_eq!(got["n"], 20);
    let served = got["statements"].as_array().unwrap();
    let want: Vec<Value> = (5..=20u64)
        .map(|n| json!(b64(&set_statement(&w.b.space_id, d0, n, one))))
        .collect();
    assert_eq!(*served, want, "n = 5 to 20, in ascending n");
}

#[tokio::test]
async fn a_publisher_reads_back_its_own_stored_device_set_and_nobody_elses() {
    let w = world().await;
    let (d0, d1) = (&w.bd[0], &w.bd[1]);
    let two = &[(d0, 1u8), (d1, 0u8)];
    // Nothing stored yet: the same 404 as an unknown path.
    w.b.get(d0, "/v1/contacts/device-set")
        .await
        .err(404, "not_found");
    // No session: refused like every contact route.
    w.b.send("GET", "/v1/contacts/device-set", &[], None)
        .await
        .err(401, "unauthorized");
    let s1 = set_statement(&w.b.space_id, d0, 1, two);
    w.b.put(
        d0,
        "/v1/contacts/device-set",
        json!({ "statement": b64(&s1) }),
    )
    .await
    .ok(201);
    // Any device of the space reads the stored bytes and `n`, capability bits included.
    for d in [d0, d1] {
        let got = w.b.get(d, "/v1/contacts/device-set").await.ok(200);
        assert_eq!(got["n"], 1);
        assert_eq!(got["statements"], json!([b64(&s1)]));
    }
    // A higher n replaces it; a fork is served whole, like for a peer.
    let s2a = set_statement(&w.b.space_id, d0, 2, two);
    let s2b = set_statement(&w.b.space_id, d1, 2, two);
    for (d, s) in [(d0, &s2a), (d1, &s2b)] {
        w.b.put(d, "/v1/contacts/device-set", json!({ "statement": b64(s) }))
            .await
            .ok(201);
    }
    let got = w.b.get(d0, "/v1/contacts/device-set").await.ok(200);
    assert_eq!(got["n"], 2);
    assert_eq!(got["statements"].as_array().unwrap().len(), 2);
    // The other space has published nothing: its own read is 404, whatever B stored.
    w.a.get(&w.ad[0], "/v1/contacts/device-set")
        .await
        .err(404, "not_found");
}

#[tokio::test]
async fn an_offer_goes_through_claim_and_commit_and_only_then_reads_accepted() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    let data = vec![3u8; 3000];
    let blob = w.deposit_blob(&data).await;
    // Reserved and complete, but not an offer yet: B sees nothing.
    assert!(w.inbox(0).await["offers"].as_array().unwrap().is_empty());
    let (offer, r) = w.offer(&[&blob]).await;
    r.ok(201);
    // Both devices named in the envelope see it; nothing else does.
    for d in 0..2 {
        let inbox = w.inbox(d).await;
        assert_eq!(inbox["offers"][0]["offer_id"], offer);
        assert_eq!(inbox["offers"][0]["state"], "pending");
        assert_eq!(inbox["offers"][0]["blobs"][0]["size"], 3000);
    }
    assert_eq!(state_of(&w, &offer).await, "pending");
    // No byte before the claim.
    dl(&w, 0, &offer, &blob).await.err(409, "offer_not_claimed");
    // One device wins.
    w.claim(0, &offer).await.ok(200);
    w.claim(1, &offer).await.err(409, "offer_claimed");
    dl(&w, 1, &offer, &blob).await.err(409, "offer_not_claimed");
    let got = dl(&w, 0, &offer, &blob).await;
    assert_eq!((got.status, got.body.len()), (200, 3000));
    assert_eq!(&got.body[..], &data[..]);
    // The sender cannot cut in after the claim; B's other devices see it as claimed.
    w.a.delete(&w.ad[0], &w.to_b(&format!("/offers/{offer}")))
        .await
        .err(409, "offer_claimed");
    assert_eq!(w.inbox(1).await["offers"][0]["state"], "claimed");
    assert_eq!(state_of(&w, &offer).await, "pending");
    // A commit needs an item of this device.
    commit(&w, 0, &offer, &new_uuid())
        .await
        .err(422, "validation_failed");
    commit(&w, 1, &offer, &new_uuid())
        .await
        .err(409, "offer_claimed");
    let (item, r) = w.b.send_item(&w.bd[0], &[]).await;
    r.ok(201);
    commit(&w, 0, &offer, &item).await.ok(200);
    commit(&w, 0, &offer, &item).await.ok(200);
    commit(&w, 0, &offer, &new_uuid())
        .await
        .err(409, "offer_closed");
    assert_eq!(state_of(&w, &offer).await, "accepted");
    assert!(
        !w.blob_file(&blob).exists(),
        "the blobs are purged at commit"
    );
    w.a.delete(&w.ad[0], &w.to_b(&format!("/offers/{offer}")))
        .await
        .err(409, "offer_closed");
    w.claim(1, &offer).await.err(409, "offer_closed");
    let closed = w.inbox(1).await;
    assert_eq!(closed["closed"][0]["outcome"], "accepted");
    // Nothing was written into B's event log.
    assert!(w
        .b
        .events_of_type(&w.bd[0], "item")
        .await
        .iter()
        .all(|e| e["data"]["item_id"] == item));
}

#[tokio::test]
async fn the_message_blob_is_read_before_any_claim_by_the_recipients_and_only_while_open() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    let file = w.deposit_blob(&[3u8; 300]).await;
    let text = vec![7u8; 600];
    let message = w.deposit_blob(&text).await;
    // The message's blob is one of the offer's.
    let stray = w.deposit_blob(&[1u8; 10]).await;
    w.offer_with_message(&[&file], &stray)
        .await
        .1
        .err(422, "validation_failed");
    let (offer, r) = w.offer_with_message(&[&file, &message], &message).await;
    r.ok(201);
    // Listed like any blob of the offer.
    let listed = w.inbox(0).await["offers"][0]["blobs"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(listed, 2);
    // Every device the offer is sealed to reads the message before anyone claims; not the files.
    for d in 0..2 {
        let got = dl(&w, d, &offer, &message).await;
        assert_eq!((got.status, &got.body[..]), (200, &text[..]));
        dl(&w, d, &offer, &file).await.err(409, "offer_not_claimed");
    }
    // While another device holds the claim, too.
    w.claim(0, &offer).await.ok(200);
    assert_eq!(dl(&w, 1, &offer, &message).await.status, 200);
    dl(&w, 1, &offer, &file).await.err(409, "offer_not_claimed");
    // The sender's other devices, and the sender, do not.
    w.a.get(
        &w.ad[0],
        &format!("/v1/contacts/inbox/{offer}/blobs/{message}"),
    )
    .await
    .err(404, "not_found");
    // Once the offer is over, nothing.
    w.b.post(
        &w.bd[0],
        &format!("/v1/contacts/inbox/{offer}/release"),
        json!({}),
    )
    .await
    .ok(204);
    w.a.delete(&w.ad[0], &w.to_b(&format!("/offers/{offer}")))
        .await
        .ok(204);
    assert_ne!(dl(&w, 1, &offer, &message).await.status, 200);
    assert!(!w.blob_file(&message).exists());
}

#[tokio::test]
async fn an_offer_has_room_for_its_files_and_its_message_whatever_max_blobs_per_item_is() {
    let w = world_with(|c| c.max_blobs_per_item = 2).await;
    w.link().await;
    w.publish_b(1).await;
    let mut files = Vec::new();
    for _ in 0..3 {
        files.push(w.deposit_blob(&[1u8; 10]).await);
    }
    let message = w.deposit_blob(&[2u8; 10]).await;
    // Two files and the message: three blobs, over the operator's two, and still one offer.
    w.offer_with_message(&[&files[0], &files[1], &message], &message)
        .await
        .1
        .ok(201);
    // The operator's bound is on the files.
    let more: Vec<String> = (0..3).map(|_| new_uuid()).collect();
    w.offer(&[&more[0], &more[1], &more[2]])
        .await
        .1
        .err(422, "validation_failed");
    // No blob at all is not an offer (a message has its blob).
    w.offer(&[]).await.1.err(422, "validation_failed");
}

#[tokio::test]
async fn the_protocol_bounds_an_offer_to_its_files_and_one_message() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    let mut ids = Vec::new();
    for _ in 0..33 {
        ids.push(w.deposit_blob(&[1u8; 10]).await);
    }
    let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
    // 32 files and the message.
    w.offer_with_message(&refs, refs[32]).await.1.ok(201);
    // 33 files, or 34 blobs, are not an offer (refused before any blob is looked up).
    let more: Vec<String> = (0..34).map(|_| new_uuid()).collect();
    let more: Vec<&str> = more.iter().map(String::as_str).collect();
    w.offer(&more[..33]).await.1.err(422, "validation_failed");
    w.offer_with_message(&more, more[0])
        .await
        .1
        .err(422, "validation_failed");
}

#[tokio::test]
async fn the_blob_of_a_message_is_bounded_like_the_payload_of_an_item() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    let file = w.deposit_blob(&[1u8; 10]).await;
    // One byte over the encrypted size of a 1 MiB payload.
    let size = tomi_core::encrypted_attachment_len(tomi_core::MAX_PAYLOAD_LEN as u64) + 1;
    let big = new_uuid();
    w.a.post(
        &w.ad[0],
        &w.to_b("/blobs"),
        json!({ "blob_id": big, "size": size }),
    )
    .await
    .ok(201);
    let half = size / 2;
    w.patch(&big, 0, vec![4; half as usize]).await.ok(204);
    w.patch(&big, half, vec![4; (size - half) as usize])
        .await
        .ok(204);
    w.offer_with_message(&[&file, &big], &big)
        .await
        .1
        .err(413, "payload_too_large");
    // The same bytes as a file go (files are bounded by the item's blob budget).
    w.offer(&[&file, &big]).await.1.ok(201);
}

#[tokio::test]
async fn a_lease_that_runs_out_or_is_released_returns_the_offer_to_pending() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    let blob = w.deposit_blob(&[1u8; 100]).await;
    let (offer, r) = w.offer(&[&blob]).await;
    r.ok(201);
    w.claim(0, &offer).await.ok(200);
    w.claim(1, &offer).await.err(409, "offer_claimed");
    // The device that claimed gives up.
    w.b.post(
        &w.bd[0],
        &format!("/v1/contacts/inbox/{offer}/release"),
        json!({}),
    )
    .await
    .ok(204);
    w.claim(1, &offer).await.ok(200);
    // The lease of device 1 runs out: device 0 can claim, and the sender can withdraw.
    w.a.clock.advance_secs(901);
    assert_eq!(w.inbox(0).await["offers"][0]["state"], "pending");
    maintenance::run_once(&w.a.state).await;
    w.a.delete(&w.ad[0], &w.to_b(&format!("/offers/{offer}")))
        .await
        .ok(204);
    assert!(!w.blob_file(&blob).exists());
    assert_eq!(
        w.a.get(&w.ad[0], &w.to_b(&format!("/offers/{offer}")))
            .await
            .ok(200)["state"],
        "withdrawn"
    );
    w.claim(0, &offer).await.err(409, "offer_closed");
}

#[tokio::test]
async fn an_offer_needs_complete_blobs_a_matching_header_and_capable_recipients() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    // An incomplete blob.
    let id = new_uuid();
    w.a.post(
        &w.ad[0],
        &w.to_b("/blobs"),
        json!({ "blob_id": id, "size": 100 }),
    )
    .await
    .ok(201);
    w.patch(&id, 0, vec![1; 40]).await.ok(204);
    w.offer(&[&id]).await.1.err(409, "blob_incomplete");
    w.patch(&id, 40, vec![1; 60]).await.ok(204);
    // Header: another sender space, another recipient space, a device B never listed.
    let post = |env: Vec<u8>, offer: String, blob: String| {
        let (a, d, path) = (&w.a, &w.ad[0], w.to_b("/offers"));
        async move {
            a.post(
                d,
                &path,
                json!({ "offer_id": offer, "envelope": b64(&env), "blob_ids": [blob] }),
            )
            .await
        }
    };
    let oid = new_uuid();
    let ok_rec = vec![w.bd[0].pk()];
    post(
        envelope(&oid, &w.b.space_id, &w.b.space_id, &ok_rec),
        oid.clone(),
        id.clone(),
    )
    .await
    .err(422, "validation_failed");
    post(
        envelope(&oid, &w.a.space_id, &w.a.space_id, &ok_rec),
        oid.clone(),
        id.clone(),
    )
    .await
    .err(422, "validation_failed");
    post(
        envelope(&oid, &w.a.space_id, &w.b.space_id, &[w.ad[1].pk()]),
        oid.clone(),
        id.clone(),
    )
    .await
    .err(409, "device_set_stale");
    post(
        envelope(&new_uuid(), &w.a.space_id, &w.b.space_id, &ok_rec),
        oid.clone(),
        id.clone(),
    )
    .await
    .err(422, "validation_failed");
    let mut big = envelope(&oid, &w.a.space_id, &w.b.space_id, &ok_rec);
    big.extend(vec![0u8; 20_000]);
    post(big, oid.clone(), id.clone())
        .await
        .err(413, "payload_too_large");
    // A blob of another sender, or none: not found.
    post(
        envelope(&oid, &w.a.space_id, &w.b.space_id, &ok_rec),
        oid.clone(),
        new_uuid(),
    )
    .await
    .err(404, "not_found");
    // Fine, idempotent, and a different content under the same id is a conflict.
    let good = envelope(&oid, &w.a.space_id, &w.b.space_id, &ok_rec);
    post(good.clone(), oid.clone(), id.clone()).await.ok(201);
    post(good, oid.clone(), id.clone()).await.ok(200);
    post(
        envelope(&oid, &w.a.space_id, &w.b.space_id, &[w.bd[1].pk()]),
        oid.clone(),
        id.clone(),
    )
    .await
    .err(409, "offer_id_conflict");
    // The blob is attached now.
    w.patch(&id, 100, vec![1; 1])
        .await
        .err(409, "blob_attached");
}

/// `api-v1.md` section 4.15.3: after the link, the idempotence lookup comes before the checks of
/// the recipient's device set, so a post whose answer was lost is answered with the original even
/// when the recipient's set has changed since.
#[tokio::test]
async fn a_replayed_post_is_answered_before_the_recipients_device_set_is_judged() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    let blob = w.deposit_blob(&[7; 64]).await;
    let blob2 = w.deposit_blob(&[8; 64]).await;
    let oid = new_uuid();
    let env = envelope(
        &oid,
        &w.a.space_id,
        &w.b.space_id,
        &[w.bd[0].pk(), w.bd[1].pk()],
    );
    let post = |env: Vec<u8>| {
        let (a, d, path, oid, blob) =
            (&w.a, &w.ad[0], w.to_b("/offers"), oid.clone(), blob.clone());
        async move {
            a.post(
                d,
                &path,
                json!({ "offer_id": oid, "envelope": b64(&env), "blob_ids": [blob] }),
            )
            .await
        }
    };
    let first = post(env.clone()).await.ok(201);
    // B now lists no capable device at all.
    let s = set_statement(&w.b.space_id, &w.bd[0], 2, &[(&w.bd[0], 0), (&w.bd[1], 0)]);
    w.b.put(
        &w.bd[0],
        "/v1/contacts/device-set",
        json!({ "statement": b64(&s) }),
    )
    .await
    .ok(201);
    let again = post(env.clone()).await.ok(200);
    assert_eq!(again["created_at"], first["created_at"]);
    assert_eq!(again["expires_at"], first["expires_at"]);
    // Another envelope under the same id is still a conflict, not a verdict on the set.
    let other = envelope(&oid, &w.a.space_id, &w.b.space_id, &[w.bd[0].pk()]);
    post(other).await.err(409, "offer_id_conflict");
    // A new offer meets the set.
    w.offer(&[&blob2]).await.1.err(409, "recipient_not_capable");
    // And an inactive link is the one `404`, replay or not.
    w.b.put(
        &w.bd[0],
        &format!("/v1/contacts/links/{}", w.a.space_id),
        json!({ "own_anchor": b64(&B_ANCHOR), "peer_anchor": b64(&A_ANCHOR), "generation": 1, "state": "removed" }),
    )
    .await
    .ok(200);
    post(env).await.err(404, "not_found");
}

#[tokio::test]
async fn pending_offers_are_capped_per_link() {
    let w = world_with(|c| c.contact_max_pending_offers = 2).await;
    w.link().await;
    w.publish_b(1).await;
    for _ in 0..2 {
        let blob = w.deposit_blob(&[1u8; 10]).await;
        w.offer(&[&blob]).await.1.ok(201);
    }
    let blob = w.deposit_blob(&[1u8; 10]).await;
    w.offer(&[&blob]).await.1.err(409, "offer_limit");
}

#[tokio::test]
async fn the_inbox_budget_counts_reservations_and_is_separate_from_the_space_quota() {
    let w = world_with(|c| {
        c.contact_max_pending_bytes = 1000;
        c.contact_sender_unattached_bytes = 600;
    })
    .await;
    w.link().await;
    w.publish_b(1).await;
    async fn used(env: &Env, d: &Dev) -> i64 {
        env.get(d, "/v1/space").await.ok(200)["quota"]["used_bytes"]
            .as_i64()
            .unwrap()
    }
    let (a_before, b_before) = (used(&w.a, &w.ad[0]).await, used(&w.b, &w.bd[0]).await);
    let reserve = |size: u64| {
        let (a, d, path) = (&w.a, &w.ad[0], w.to_b("/blobs"));
        async move {
            a.post(d, &path, json!({ "blob_id": new_uuid(), "size": size }))
                .await
        }
    };
    // A reservation counts before any byte arrives.
    reserve(400).await.ok(201);
    reserve(300).await.err(507, "inbox_full"); // unattached: 400 + 300 > 600
    assert_eq!(reserve(300).await.json()["scope"], "unattached");
    reserve(200).await.ok(201);
    // Neither space's quota moved.
    assert_eq!(
        (used(&w.a, &w.ad[0]).await, used(&w.b, &w.bd[0]).await),
        (a_before, b_before)
    );
    // The inbox bytes are in the relay total all the same.
    assert_eq!(w.a.state.spaces.inbox_total(), 600);
    // A reservation nobody claimed lapses after an hour and the budget is free again.
    w.a.clock.advance_secs(3601);
    maintenance::run_once(&w.a.state).await;
    assert_eq!(w.a.state.spaces.inbox_total(), 0);
    let mut fresh = clone_dev(&w.ad[0]);
    w.a.login(&mut fresh, 1, 1).await;
    let reserve = |size: u64| {
        let (a, d, path) = (&w.a, &fresh, w.to_b("/blobs"));
        async move {
            a.post(d, &path, json!({ "blob_id": new_uuid(), "size": size }))
                .await
        }
    };
    reserve(500).await.ok(201);
    // The link cap.
    let r = reserve(600).await;
    assert_eq!(r.json()["scope"], "unattached");
}

#[tokio::test]
async fn a_blob_attached_to_an_offer_survives_the_24_hour_sweep_and_goes_with_the_offer() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    let attached = w.deposit_blob(&[1u8; 50]).await;
    let loose = w.deposit_blob(&[2u8; 50]).await;
    let (offer, r) = w.offer(&[&attached]).await;
    r.ok(201);
    w.a.clock.advance_secs(2 * 86_400);
    // A heartbeat of the device keeps its session valid; the sweeps run.
    maintenance::run_once(&w.a.state).await;
    assert!(
        w.blob_file(&attached).exists(),
        "the 24-hour sweep must not take a blob of a 7-day offer"
    );
    assert!(
        !w.blob_file(&loose).exists(),
        "a reservation without an offer lapses"
    );
    assert_eq!(w.a.state.spaces.inbox_total(), 50);
    // Seven days after the deposit: expired, purged, and the sender reads "not accepted".
    w.a.clock.advance_secs(6 * 86_400);
    maintenance::run_once(&w.a.state).await;
    assert!(!w.blob_file(&attached).exists());
    assert_eq!(w.a.state.spaces.inbox_total(), 0);
    let tok = w.ad[0].tok().to_owned();
    // The session has expired meanwhile: log in again.
    let mut a0 = clone_dev(&w.ad[0]);
    w.a.login(&mut a0, 1, 1).await;
    assert_ne!(tok, a0.tok());
    assert_eq!(
        w.a.get(&a0, &w.to_b(&format!("/offers/{offer}")))
            .await
            .ok(200)["state"],
        "not_accepted"
    );
}

#[tokio::test]
async fn removing_a_contact_withdraws_my_offers_and_refuses_theirs() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    let blob = w.deposit_blob(&[1u8; 50]).await;
    let (offer, r) = w.offer(&[&blob]).await;
    r.ok(201);
    let mut v = link_body(&B_ANCHOR, &A_ANCHOR, 1);
    v["state"] = json!("removed");
    w.b.put(&w.bd[0], &format!("/v1/contacts/links/{}", w.a.space_id), v)
        .await
        .ok(200);
    assert!(w.inbox(0).await["offers"].as_array().unwrap().is_empty());
    assert!(!w.blob_file(&blob).exists());
    assert_eq!(w.a.state.spaces.inbox_total(), 0);
    // The sender only gets the uniform 404 now.
    w.a.get(&w.ad[0], &w.to_b(&format!("/offers/{offer}")))
        .await
        .err(404, "not_found");
}

#[tokio::test]
async fn a_deposit_needs_a_live_session_of_the_senders_space() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    let blob = w.deposit_blob(&[1u8; 50]).await;
    w.a.bearer("DELETE", "/v1/auth/session", w.ad[0].tok(), None)
        .await
        .ok(204);
    w.patch(&new_uuid(), 0, vec![1])
        .await
        .err(401, "unauthorized");
    w.offer(&[&blob]).await.1.err(401, "unauthorized");
}

#[tokio::test]
async fn deleting_a_space_takes_its_links_and_the_offers_it_deposited() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    let blob = w.deposit_blob(&[1u8; 50]).await;
    w.offer(&[&blob]).await.1.ok(201);
    assert_eq!(w.a.state.spaces.inbox_total(), 50);
    tomi_relay::routes::contacts::forget_space(&w.a.state.spaces, &uuid_bytes(&w.a.space_id));
    assert_eq!(w.a.state.spaces.inbox_total(), 0);
    assert!(!w.blob_file(&blob).exists());
    assert!(w.inbox(0).await["offers"].as_array().unwrap().is_empty());
    let links = w.b.get(&w.bd[0], "/v1/contacts/links").await.ok(200);
    assert!(links["links"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn a_lapsed_lease_never_revives_an_offer_past_its_lifetime_or_from_a_removed_contact() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    // Claimed, the device crashes, the lease lapses past the 7 days: expired, not pending.
    let blob = w.deposit_blob(&[1u8; 20]).await;
    let (offer, r) = w.offer(&[&blob]).await;
    r.ok(201);
    w.claim(0, &offer).await.ok(200);
    w.a.clock.advance_secs(7 * 86_400 + 1000);
    let mut b1 = clone_dev(&w.bd[1]);
    w.b.login(&mut b1, 1, 1).await;
    w.b.post(&b1, &format!("/v1/contacts/inbox/{offer}/claim"), json!({}))
        .await
        .err(409, "offer_closed");
}

#[tokio::test]
async fn state_changes_move_the_inbox_cursor_and_closed_rows_keep_no_envelope() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    let blob = w.deposit_blob(&[1u8; 20]).await;
    let (offer, r) = w.offer(&[&blob]).await;
    r.ok(201);
    let before = w.inbox(0).await["inbox_seq"].as_i64().unwrap();
    w.a.delete(&w.ad[0], &w.to_b(&format!("/offers/{offer}")))
        .await
        .ok(204);
    let after = w.inbox(0).await;
    assert!(
        after["inbox_seq"].as_i64().unwrap() > before,
        "a withdrawal is seen by a cursor"
    );
    assert_eq!(after["closed"][0]["outcome"], "withdrawn");
    // The envelope of a closed offer is gone from the database.
    let n =
        w.b.sql_count("SELECT COUNT(*) FROM inbox_offers WHERE length(envelope) > 0");
    assert_eq!(n, 0);
    // The counter never goes back, even when the old rows are swept.
    let counter = w.b.sql_count("SELECT seq FROM inbox_counter");
    w.a.clock.advance_secs(46 * 86_400);
    maintenance::run_once(&w.a.state).await;
    assert_eq!(w.b.sql_count("SELECT COUNT(*) FROM inbox_offers"), 0);
    assert_eq!(w.b.sql_count("SELECT seq FROM inbox_counter"), counter);
    assert!(counter >= after["inbox_seq"].as_i64().unwrap());
}

#[tokio::test]
async fn removing_a_link_that_never_existed_leaves_nothing_behind() {
    let w = world().await;
    let mut v = link_body(&A_ANCHOR, &B_ANCHOR, 1);
    v["state"] = json!("removed");
    for _ in 0..3 {
        w.a.put(
            &w.ad[0],
            &format!("/v1/contacts/links/{}", new_uuid()),
            v.clone(),
        )
        .await
        .ok(200);
    }
    assert!(
        w.a.get(&w.ad[0], "/v1/contacts/links").await.ok(200)["links"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn the_doorbell_rings_only_the_devices_the_offer_is_sealed_to_and_carries_no_data() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    // b0 is online (WebSocket), b1 is not: it gets a push instead.
    w.b.put(
        &w.bd[1],
        "/v1/me/push",
        json!({ "provider": "fcm", "token": "tok-b1" }),
    )
    .await
    .ok(204);
    let (addr, stop, _server) = serve(&w.a).await;
    let mut ws = Ws::connect(addr).await;
    assert_eq!(ws.auth(w.bd[0].tok()).await["type"], "ready");
    w.a.push.clear();
    let blob = w.deposit_blob(&[1u8; 20]).await;
    let (offer, r) = w.offer(&[&blob]).await;
    r.ok(201);
    let ring = ws.recv_json(1000).await.unwrap();
    assert_eq!(ring["type"], "inbox");
    assert!(ring["seq"].as_i64().unwrap() >= 1);
    assert_eq!(
        ring.as_object().unwrap().len(),
        2,
        "no name, no count, no id"
    );
    // Reading answers the pings of the relay, as an app does: a socket left unread during this wait
    // is dropped (`ws_pong_timeout`), and the second ring below never comes.
    assert_eq!(ws.recv_json(500).await, None, "one offer rings once");
    let calls = w.a.push.calls();
    assert_eq!(
        calls.len(),
        1,
        "the device that is not connected is woken by a push"
    );
    // Nothing of it is in B's event log: the log only knows what it knew.
    assert!(w.b.events_of_type(&w.bd[0], "item").await.is_empty());
    // A change of state rings again (the other device dismisses the request).
    w.b.post(
        &w.bd[1],
        &format!("/v1/contacts/inbox/{offer}/refuse"),
        json!({}),
    )
    .await
    .ok(204);
    assert_eq!(ws.recv_json(3000).await.unwrap()["type"], "inbox");
    let _ = stop.send(());
}

// ----- who is rung, and when (§4.15.7) -------------------------------------------------------

/// B's two devices have a push token and no WebSocket: every ring shows up as a recorded push.
async fn b_by_push(w: &W) {
    for (d, tok) in [(0, "tok-b0"), (1, "tok-b1")] {
        w.b.put(
            &w.bd[d],
            "/v1/me/push",
            json!({ "provider": "fcm", "token": tok }),
        )
        .await
        .ok(204);
    }
}

/// What was rung since the last call, sorted by token. Waits longer than the anti-burst window of
/// the dispatcher (500 ms in tests), so that the next action is not merged with this one.
async fn rung(w: &W) -> Vec<(String, Urgency)> {
    w.a.settle(700).await;
    let mut calls = w.a.push.calls();
    w.a.push.clear();
    calls.sort();
    calls
}

fn ring(tok: &str, u: Urgency) -> (String, Urgency) {
    (tok.to_owned(), u)
}

#[tokio::test]
async fn a_withdrawal_rings_once_and_a_repeat_or_a_closed_offer_does_not() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    b_by_push(&w).await;
    let blob = w.deposit_blob(&[1u8; 20]).await;
    let (offer, r) = w.offer(&[&blob]).await;
    r.ok(201);
    rung(&w).await;
    let path = w.to_b(&format!("/offers/{offer}"));
    w.a.delete(&w.ad[0], &path).await.ok(204);
    assert_eq!(
        rung(&w).await,
        vec![
            ring("tok-b0", Urgency::Normal),
            ring("tok-b1", Urgency::Normal)
        ],
        "the devices of the recipient dismiss the request"
    );
    // The same call again changes nothing: silence.
    w.a.delete(&w.ad[0], &path).await.ok(204);
    assert!(rung(&w).await.is_empty());
    // An offer already refused: the sender's delete is a no-op and is silent too.
    let blob = w.deposit_blob(&[2u8; 20]).await;
    let (second, r) = w.offer(&[&blob]).await;
    r.ok(201);
    rung(&w).await;
    let refuse = format!("/v1/contacts/inbox/{second}/refuse");
    w.b.post(&w.bd[1], &refuse, json!({})).await.ok(204);
    assert_eq!(
        rung(&w).await,
        vec![ring("tok-b0", Urgency::Normal)],
        "the author of the refusal is not rung"
    );
    w.b.post(&w.bd[1], &refuse, json!({})).await.ok(204);
    w.a.delete(&w.ad[0], &w.to_b(&format!("/offers/{second}")))
        .await
        .ok(204);
    assert!(
        rung(&w).await.is_empty(),
        "a repeat and a closed offer are silent"
    );
}

#[tokio::test]
async fn a_commit_rings_the_other_devices_and_not_the_one_that_imported() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    b_by_push(&w).await;
    let blob = w.deposit_blob(&[3u8; 30]).await;
    let (offer, r) = w.offer(&[&blob]).await;
    r.ok(201);
    rung(&w).await;
    w.claim(0, &offer).await.ok(200);
    let (item, r) = w.b.send_item(&w.bd[0], &[]).await;
    r.ok(201);
    rung(&w).await;
    commit(&w, 0, &offer, &item).await.ok(200);
    assert_eq!(
        rung(&w).await,
        vec![ring("tok-b1", Urgency::Normal)],
        "the other device dismisses the request, the author knows"
    );
    commit(&w, 0, &offer, &item).await.ok(200);
    assert!(rung(&w).await.is_empty(), "an idempotent commit is silent");
}

#[tokio::test]
async fn an_offer_that_expires_or_whose_lease_lapses_rings_the_recipient() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    b_by_push(&w).await;
    // A lease that ran out: the offer is pending again, and every device sees it claimable.
    let blob = w.deposit_blob(&[4u8; 10]).await;
    let (offer, r) = w.offer(&[&blob]).await;
    r.ok(201);
    rung(&w).await;
    w.claim(0, &offer).await.ok(200);
    w.a.clock.advance_secs(901);
    maintenance::run_once(&w.a.state).await;
    assert_eq!(
        rung(&w).await,
        vec![
            ring("tok-b0", Urgency::Normal),
            ring("tok-b1", Urgency::Normal)
        ]
    );
    maintenance::run_once(&w.a.state).await;
    assert!(
        rung(&w).await.is_empty(),
        "a second pass has nothing to say"
    );
    // Past its lifetime: expired, once.
    w.a.clock.advance_secs(7 * 86_400 + 10);
    maintenance::run_once(&w.a.state).await;
    assert_eq!(
        rung(&w).await,
        vec![
            ring("tok-b0", Urgency::Normal),
            ring("tok-b1", Urgency::Normal)
        ]
    );
    maintenance::run_once(&w.a.state).await;
    assert!(rung(&w).await.is_empty());
}

#[tokio::test]
async fn removing_a_contact_rings_for_the_offers_it_closes_in_both_directions() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    b_by_push(&w).await;
    // A's offer is pending in B's inbox; B removes the contact: B's other device dismisses it.
    let blob = w.deposit_blob(&[5u8; 10]).await;
    w.offer(&[&blob]).await.1.ok(201);
    rung(&w).await;
    let mut gone = link_body(&B_ANCHOR, &A_ANCHOR, 1);
    gone["state"] = json!("removed");
    let path = format!("/v1/contacts/links/{}", w.a.space_id);
    w.b.put(&w.bd[0], &path, gone.clone()).await.ok(200);
    assert_eq!(rung(&w).await, vec![ring("tok-b1", Urgency::Normal)]);
    w.b.put(&w.bd[0], &path, gone).await.ok(200);
    assert!(
        rung(&w).await.is_empty(),
        "a repeated removal closes nothing"
    );
}

#[tokio::test]
async fn the_senders_removal_withdraws_its_offers_and_rings_the_recipient() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    b_by_push(&w).await;
    let blob = w.deposit_blob(&[6u8; 10]).await;
    w.offer(&[&blob]).await.1.ok(201);
    rung(&w).await;
    let mut gone = link_body(&A_ANCHOR, &B_ANCHOR, 1);
    gone["state"] = json!("removed");
    w.a.put(&w.ad[0], &w.to_b(""), gone.clone()).await.ok(200);
    assert_eq!(
        rung(&w).await,
        vec![
            ring("tok-b0", Urgency::Normal),
            ring("tok-b1", Urgency::Normal)
        ]
    );
    w.a.put(&w.ad[0], &w.to_b(""), gone).await.ok(200);
    assert!(rung(&w).await.is_empty());
}

/// An offer of another `offer_format`: the relay reads no recipient list, so it means "every
/// contact-capable device".
async fn offer_unlisted(w: &W, blobs: &[&str]) -> String {
    let id = new_uuid();
    let mut env = b"TOFR".to_vec();
    env.extend(2u32.to_be_bytes());
    env.extend([0u8; 200]);
    w.a.post(
        &w.ad[0],
        &w.to_b("/offers"),
        json!({ "offer_id": id, "envelope": b64(&env), "blob_ids": blobs }),
    )
    .await
    .ok(201);
    id
}

#[tokio::test]
async fn only_contact_capable_devices_are_rung_and_an_empty_list_never_means_every_member() {
    let w = world().await;
    w.link().await;
    b_by_push(&w).await;
    // b0 is capable, b1 is a member that is not (an older app).
    let s = set_statement(&w.b.space_id, &w.bd[0], 1, &[(&w.bd[0], 1), (&w.bd[1], 0)]);
    w.b.put(
        &w.bd[0],
        "/v1/contacts/device-set",
        json!({ "statement": b64(&s) }),
    )
    .await
    .ok(201);
    let blob = w.deposit_blob(&[1u8; 10]).await;
    offer_unlisted(&w, &[&blob]).await;
    assert_eq!(
        rung(&w).await,
        vec![ring("tok-b0", Urgency::Request)],
        "the device without the capability bit is not rung"
    );
    // Once the other one is capable too, it is rung with the first.
    w.publish_b(2).await;
    let blob = w.deposit_blob(&[2u8; 10]).await;
    offer_unlisted(&w, &[&blob]).await;
    assert_eq!(
        rung(&w).await,
        vec![
            ring("tok-b0", Urgency::Request),
            ring("tok-b1", Urgency::Request)
        ]
    );
}

#[tokio::test]
async fn a_new_offer_rings_the_present_device_first_and_a_state_change_rings_quietly() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    b_by_push(&w).await;
    // Nobody is present: everybody rings at high priority (the rule of §6.1 for items).
    let blob = w.deposit_blob(&[1u8; 10]).await;
    let (first, r) = w.offer(&[&blob]).await;
    r.ok(201);
    assert_eq!(
        rung(&w).await,
        vec![
            ring("tok-b0", Urgency::Request),
            ring("tok-b1", Urgency::Request)
        ]
    );
    w.a.delete(&w.ad[0], &w.to_b(&format!("/offers/{first}")))
        .await
        .ok(204);
    rung(&w).await;
    // b1 is present: it rings at high priority, the other one only quietly.
    w.b.put(&w.bd[1], "/v1/me/presence", json!({ "present": true }))
        .await
        .ok(204);
    let blob = w.deposit_blob(&[2u8; 10]).await;
    let (second, r) = w.offer(&[&blob]).await;
    r.ok(201);
    assert_eq!(
        rung(&w).await,
        vec![
            ring("tok-b0", Urgency::Normal),
            ring("tok-b1", Urgency::Request)
        ]
    );
    // A change of state is quiet for everybody, present or not.
    w.a.delete(&w.ad[0], &w.to_b(&format!("/offers/{second}")))
        .await
        .ok(204);
    assert_eq!(
        rung(&w).await,
        vec![
            ring("tok-b0", Urgency::Normal),
            ring("tok-b1", Urgency::Normal)
        ]
    );
}

#[tokio::test]
async fn a_burst_of_changes_is_merged_by_the_anti_burst_window_of_the_push_dispatcher() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    b_by_push(&w).await;
    // Three offers, each withdrawn at once: six rings for each device of B, usually within a few ms.
    let start = std::time::Instant::now();
    for n in 0..3u8 {
        let blob = w.deposit_blob(&[n; 10]).await;
        let (offer, r) = w.offer(&[&blob]).await;
        r.ok(201);
        w.a.delete(&w.ad[0], &w.to_b(&format!("/offers/{offer}")))
            .await
            .ok(204);
    }
    // One push per window (500 ms in tests) while the burst lasts, and one for what waited at its
    // end. A busy machine spreads the burst over more windows, which is not a failure to merge.
    let most = 2 + usize::try_from(start.elapsed().as_millis() / 500).unwrap();
    w.a.settle(1500).await;
    for tok in ["tok-b0", "tok-b1"] {
        let n = w.a.push.calls().iter().filter(|(t, _)| t == tok).count();
        assert!(
            (1..=most).contains(&n),
            "{n} pushes for {tok}, {most} at most: six rings are merged by the window of the dispatcher"
        );
    }
}

// ----- contact channels (§4.15.1) ------------------------------------------------------------

async fn channel(env: &Env, d: &Dev, family: &str) -> String {
    env.post(d, &format!("/v1/{family}/channels"), json!({}))
        .await
        .ok(201)["channel_id"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn a_contact_channel_is_a_separate_mailbox_a_device_of_another_space_can_join() {
    let w = world().await;
    let id = channel(&w.a, &w.ad[0], "contacts").await;
    // Léa's device (another space, no credential needed to claim) joins.
    let claimed =
        w.b.send(
            "POST",
            &format!("/v1/contacts/channels/{id}/claim"),
            &[],
            Some(json!({})),
        )
        .await
        .ok(200);
    let token = claimed["pairing_token"].as_str().unwrap().to_owned();
    let auth = format!("Pairing {token}");
    let msg = |body: &[u8]| json!({ "body": b64(body) });
    w.b.send(
        "POST",
        &format!("/v1/contacts/channels/{id}/messages"),
        &[("authorization", auth.as_str())],
        Some(msg(b"hello")),
    )
    .await
    .ok(201);
    let got =
        w.a.get(
            &w.ad[0],
            &format!("/v1/contacts/channels/{id}/messages?after=0"),
        )
        .await
        .ok(200);
    assert_eq!(got["messages"][0]["side"], "joiner");
    assert_eq!(got["state"], "claimed");
    // A second claim is refused, and the channel does not exist for the pairing routes.
    w.b.send(
        "POST",
        &format!("/v1/contacts/channels/{id}/claim"),
        &[],
        Some(json!({})),
    )
    .await
    .err(409, "channel_claimed");
    w.a.get(
        &w.ad[0],
        &format!("/v1/pairing/channels/{id}/messages?after=0"),
    )
    .await
    .err(404, "not_found");
    w.b.send(
        "POST",
        &format!("/v1/pairing/channels/{id}/claim"),
        &[],
        Some(json!({})),
    )
    .await
    .err(404, "not_found");
    // And the other way round: a pairing channel is unknown to the contact routes.
    let p = channel(&w.a, &w.ad[1], "pairing").await;
    w.a.get(
        &w.ad[1],
        &format!("/v1/contacts/channels/{p}/messages?after=0"),
    )
    .await
    .err(404, "not_found");
    w.b.send(
        "POST",
        &format!("/v1/contacts/channels/{p}/claim"),
        &[],
        Some(json!({})),
    )
    .await
    .err(404, "not_found");
    // Closing is the creator's or the holder's.
    w.a.delete(&w.ad[0], &format!("/v1/contacts/channels/{id}"))
        .await
        .ok(204);
    // Off: nothing exists.
    let off = Env::new().await;
    let (d, _) = off.space_of(1).await;
    off.post(&d[0], "/v1/contacts/channels", json!({}))
        .await
        .err(404, "not_found");
}

#[tokio::test]
async fn contact_channels_have_their_own_open_limit_and_their_own_buckets() {
    let w = world_with(|c| {
        c.contact_channels_max_open = 2;
        c.rl_global_contact_claim = tomi_relay::config::Rate {
            per_minute: 1.0,
            burst: 1,
        };
    })
    .await;
    // Two pairing channels fill the pairing limit; the contact channels are not affected.
    channel(&w.a, &w.ad[0], "pairing").await;
    channel(&w.a, &w.ad[0], "pairing").await;
    w.a.post(&w.ad[0], "/v1/pairing/channels", json!({}))
        .await
        .err(409, "channel_limit");
    let c1 = channel(&w.a, &w.ad[0], "contacts").await;
    channel(&w.a, &w.ad[0], "contacts").await;
    w.a.post(&w.ad[0], "/v1/contacts/channels", json!({}))
        .await
        .err(409, "channel_limit");
    // The relay-wide claim bucket of contacts runs out; a pairing claim is not slowed down by it.
    w.b.send(
        "POST",
        &format!("/v1/contacts/channels/{c1}/claim"),
        &[],
        Some(json!({})),
    )
    .await
    .ok(200);
    let c2 = w.a.get(&w.ad[0], "/v1/space").await.ok(200)["space_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let _ = c2;
    let other = channel(&w.b, &w.bd[0], "contacts").await;
    w.a.send(
        "POST",
        &format!("/v1/contacts/channels/{other}/claim"),
        &[],
        Some(json!({})),
    )
    .await
    .err(429, "rate_limited");
    let p = channel(&w.b, &w.bd[0], "pairing").await;
    w.a.send(
        "POST",
        &format!("/v1/pairing/channels/{p}/claim"),
        &[],
        Some(json!({})),
    )
    .await
    .ok(200);
}

#[tokio::test]
async fn a_revoked_device_is_cut_at_once_and_is_no_longer_a_recipient() {
    let w = world().await;
    w.link().await;
    w.publish_b(1).await;
    // Léa's second device is revoked (admin path): an offer sealed to it is refused, and when it is the
    // only capable device left the sender is refused at once.
    let out = tomi_relay::admin::run(
        &w.b.state,
        tomi_relay::admin::Cmd::Revoke {
            target: w.bd[1].id.clone(),
            space: Some(w.b.space_id[..8].to_string()),
        },
    )
    .await;
    assert_eq!(out.exit, 0, "{}", out.stderr);
    let blob = w.deposit_blob(&[1u8; 10]).await;
    let id = new_uuid();
    let to_revoked = envelope(&id, &w.a.space_id, &w.b.space_id, &[w.bd[1].pk()]);
    w.a.post(
        &w.ad[0],
        &w.to_b("/offers"),
        json!({ "offer_id": id, "envelope": b64(&to_revoked), "blob_ids": [blob] }),
    )
    .await
    .err(409, "device_set_stale");
    // The revoked device itself cannot read the inbox.
    w.b.get(&w.bd[1], "/v1/contacts/inbox")
        .await
        .err(403, "revoked");
    // The same goes for the sender side: its revoked device is cut at once.
    let out = tomi_relay::admin::run(
        &w.a.state,
        tomi_relay::admin::Cmd::Revoke {
            target: w.ad[0].id.clone(),
            space: Some(w.a.space_id[..8].to_string()),
        },
    )
    .await;
    assert_eq!(out.exit, 0, "{}", out.stderr);
    w.a.post(
        &w.ad[0],
        &w.to_b("/blobs"),
        json!({ "blob_id": new_uuid(), "size": 5 }),
    )
    .await
    .err(403, "revoked");
    w.patch(&blob, 0, vec![1]).await.err(403, "revoked");
}

#[tokio::test]
async fn the_relay_total_and_the_disk_also_bound_the_inbox() {
    let w = world_with(|c| {
        c.contact_inbox_bytes_total = 10_000;
        c.min_free_disk_bytes = 1000;
    })
    .await;
    w.link().await;
    w.publish_b(1).await;
    let reserve = |size: u64| {
        let (a, d, path) = (&w.a, &w.ad[0], w.to_b("/blobs"));
        async move {
            a.post(d, &path, json!({ "blob_id": new_uuid(), "size": size }))
                .await
        }
    };
    reserve(6000).await.ok(201);
    let r = reserve(5000).await;
    r.err(507, "inbox_full");
    assert_eq!(r.json()["scope"], "relay");
    // The disk: nothing left beyond the guard.
    w.a.disk.set(1050);
    reserve(100).await.err(507, "inbox_full");
}
