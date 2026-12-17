//! `POST /v1/space/adopt` (`api-v1.md` §3.2.1): a space recreated on another relay.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::result_large_err)]

mod common;

use common::*;
use serde_json::{json, Value};
use tomi_core::MemberList;

const EPOCH: u32 = 7;

fn member_list(env: &Env, issuer: &Dev, others: &[&Dev], key_epoch: u32) -> MemberList {
    let mut trust = TrustStore::new(&env.space_id, &issuer.keys.public(), key_epoch).unwrap();
    for d in others {
        trust.add_verified_peer(&d.keys.public()).unwrap();
    }
    trust
        .issue_member_list(&issuer.keys, env.clock.now_ms() as u64)
        .unwrap()
}

fn entry(env: &Env, issuer: &Dev, d: &Dev) -> Value {
    json!({
        "device_id": d.id,
        "name": d.name,
        "platform": "android",
        "sign_pk": b64(&d.keys.public().ed25519),
        "box_pk": b64(&d.keys.public().x25519),
        "certificate": b64(&env.cert(&issuer.keys, &d.keys)),
    })
}

/// The request a device sends for itself (`devices[0]`, the signer) and the others.
fn request(env: &Env, token: &str, devices: &[&Dev]) -> Value {
    let (issuer, others) = devices.split_first().unwrap();
    json!({
        "install_token": token,
        "space_id": env.space_id,
        "key_epoch": EPOCH,
        "member_list": b64(&member_list(env, issuer, others, EPOCH).to_bytes().unwrap()),
        "devices": devices.iter().map(|d| entry(env, issuer, d)).collect::<Vec<_>>(),
    })
}

async fn adopt(env: &Env, body: Value) -> Resp {
    env.send("POST", "/v1/space/adopt", &[], Some(body)).await
}

#[tokio::test]
async fn a_space_is_recreated_with_its_devices_and_they_log_in() {
    let env = Env::new().await;
    let mut a = Dev::new("PC");
    let mut b = Dev::new("Phone");
    let token = env.install_token.clone();

    let v = adopt(&env, request(&env, &token, &[&a, &b])).await.ok(201);
    assert_eq!(v["space_id"], env.space_id);
    assert_eq!(v["key_epoch"], EPOCH);
    assert_eq!(v["head_seq"], 0);

    // Every listed device has a session without any pairing.
    let session = env.login(&mut a, 1, 1).await;
    assert_eq!(session["space"]["key_epoch"], EPOCH);
    env.login(&mut b, 1, 1).await;
    let devices = env.get(&b, "/v1/devices").await.ok(200);
    assert_eq!(devices["devices"].as_array().unwrap().len(), 2);
    // Nothing else came with the space.
    let events = env.get(&a, "/v1/events?after=0").await.ok(200);
    assert!(events["events"].as_array().unwrap().is_empty());

    // The invitation is spent, and the space is not created a second time.
    adopt(&env, request(&env, &token, &[&a, &b]))
        .await
        .err(409, "space_exists");
    let other = env.another_space().await;
    let again = env.for_space(&env.space_id);
    adopt(&again, request(&again, &other.install_token, &[&a, &b]))
        .await
        .err(409, "space_exists");
    // A refusal does not spend the invitation.
    let c = Dev::new("Tablet");
    adopt(&other, request(&other, &other.install_token, &[&c]))
        .await
        .ok(201);
}

#[tokio::test]
async fn a_wrong_token_or_an_incoherent_list_creates_nothing() {
    let env = Env::new().await;
    let (a, b, stranger) = (Dev::new("PC"), Dev::new("Phone"), Dev::new("Stranger"));
    let token = env.install_token.clone();

    adopt(&env, request(&env, "not-an-invitation", &[&a, &b]))
        .await
        .err(403, "install_token_invalid");

    // A device that the signed list does not name.
    let mut body = request(&env, &token, &[&a, &b]);
    body["devices"]
        .as_array_mut()
        .unwrap()
        .push(entry(&env, &a, &stranger));
    adopt(&env, body).await.err(422, "validation_failed");

    // A listed device that the request leaves out.
    let mut body = request(&env, &token, &[&a, &b]);
    body["devices"].as_array_mut().unwrap().pop();
    adopt(&env, body).await.err(422, "validation_failed");

    // A list signed for another epoch, and one whose signature does not hold.
    let mut body = request(&env, &token, &[&a, &b]);
    body["key_epoch"] = json!(EPOCH + 1);
    adopt(&env, body).await.err(422, "validation_failed");
    let mut list = member_list(&env, &a, &[&b], EPOCH);
    list.signature[0] ^= 1;
    let mut body = request(&env, &token, &[&a, &b]);
    body["member_list"] = json!(b64(&list.to_bytes().unwrap()));
    adopt(&env, body).await.err(422, "validation_failed");

    // A certificate that the signer of the list did not issue.
    let mut body = request(&env, &token, &[&a, &b]);
    body["devices"][1] = entry(&env, &stranger, &b);
    adopt(&env, body).await.err(422, "validation_failed");

    // The keys of one device under the id of another.
    let mut body = request(&env, &token, &[&a, &b]);
    body["devices"][1]["device_id"] = json!(stranger.id);
    adopt(&env, body).await.err(422, "validation_failed");

    assert!(env.space_db().is_none());
    // The invitation is still there.
    adopt(&env, request(&env, &token, &[&a, &b])).await.ok(201);
}

#[tokio::test]
async fn a_device_of_another_space_is_not_adopted() {
    let env = Env::new().await;
    let mut a = Dev::new("PC");
    env.create_space(&mut a).await;
    let other = env.another_space().await;
    let b = Dev::new("Phone");
    adopt(&other, request(&other, &other.install_token, &[&b, &a]))
        .await
        .err(409, "device_exists");
    adopt(&other, request(&other, &other.install_token, &[&b]))
        .await
        .ok(201);
}
