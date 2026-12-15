//! `api-v1.md` §4.5 and §6.5 (UnifiedPush registration and wake-up), and the per-service push
//! health of §8.7. The distributor is a local double: nothing here reaches a network.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::result_large_err)]

mod common;

use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use common::*;
use serde_json::{json, Value};
use tomi_relay::admin::{self, Cmd};
use tomi_relay::fcm::{HttpPost, HttpReply};

/// A recorded POST: `(url, headers, body)`.
type RecordedPost = (String, Vec<(String, String)>, Vec<u8>);

/// A distributor: records every POST and answers with the status it was told.
struct FakeDistributor {
    posts: Mutex<Vec<RecordedPost>>,
    status: Mutex<u16>,
}

impl FakeDistributor {
    fn new(status: u16) -> Arc<Self> {
        Arc::new(Self {
            posts: Mutex::default(),
            status: Mutex::new(status),
        })
    }
    fn answer(&self, status: u16) {
        *self.status.lock().unwrap() = status;
    }
    fn posts(&self) -> Vec<RecordedPost> {
        self.posts.lock().unwrap().clone()
    }
}

#[async_trait]
impl HttpPost for FakeDistributor {
    async fn post(
        &self,
        url: &str,
        headers: &[(&str, String)],
        body: Vec<u8>,
    ) -> Result<HttpReply, String> {
        self.posts.lock().unwrap().push((
            url.to_owned(),
            headers
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect(),
            body,
        ));
        Ok(HttpReply {
            status: *self.status.lock().unwrap(),
            retry_after: None,
            body: Vec::new(),
        })
    }
}

async fn register_up(env: &Env, d: &Dev, endpoint: &str) {
    env.put(
        d,
        "/v1/me/push",
        json!({ "provider": "unifiedpush", "token": endpoint }),
    )
    .await
    .ok(204);
}

async fn env_with_unifiedpush(distributor: &Arc<FakeDistributor>) -> Env {
    let d = distributor.clone();
    Env::with(move |cfg, opts| {
        cfg.unifiedpush = true;
        opts.push = PushChoice::FromConfig;
        opts.unifiedpush_http = Some(d.clone());
    })
    .await
}

async fn status_json(env: &Env) -> Value {
    let out = admin::run(
        &env.state,
        Cmd::Status {
            json: true,
            space: None,
        },
    )
    .await;
    serde_json::from_str(&out.stdout).unwrap()
}

#[tokio::test]
async fn up1_an_endpoint_is_registered_replaced_and_never_shown() {
    let env = Env::new().await;
    let (devs, _) = env.space_of(2).await;
    let endpoint = "https://ntfy.example.org/upSecretTopic123";
    register_up(&env, &devs[0], endpoint).await;
    assert_eq!(
        env.sql_count("SELECT count(*) FROM push_registrations WHERE provider = 'unifiedpush'"),
        1
    );
    // Neither the device list nor the administration shows it.
    let devices = env.get(&devs[1], "/v1/devices").await;
    assert!(!String::from_utf8_lossy(&devices.body).contains("upSecretTopic123"));
    let admin_out = admin::run(
        &env.state,
        Cmd::Devices {
            space: None,
            json: true,
        },
    )
    .await;
    assert!(!admin_out.stdout.contains("upSecretTopic123"));

    // One registration per device: another provider replaces it, and so does another endpoint.
    env.put(
        &devs[0],
        "/v1/me/push",
        json!({ "provider": "fcm", "token": "fcm-token" }),
    )
    .await
    .ok(204);
    assert_eq!(
        env.sql_count("SELECT count(*) FROM push_registrations WHERE device_id IS NOT NULL"),
        1
    );
    register_up(&env, &devs[0], endpoint).await;
    register_up(&env, &devs[0], "https://ntfy.example.org/upOther").await;
    assert_eq!(env.sql_count("SELECT count(*) FROM push_registrations"), 1);
    // The same endpoint taken by another device of the space is removed from the first one.
    register_up(&env, &devs[1], "https://ntfy.example.org/upOther").await;
    assert_eq!(env.sql_count("SELECT count(*) FROM push_registrations"), 1);
    env.delete(&devs[1], "/v1/me/push").await.ok(204);
    assert_eq!(env.sql_count("SELECT count(*) FROM push_registrations"), 0);
}

#[tokio::test]
async fn up2_an_endpoint_that_must_not_be_reached_is_refused() {
    let env = Env::new().await;
    let (devs, _) = env.space_of(2).await;
    let long = format!("https://a.example.org/{}", "a".repeat(2100));
    let refused = [
        "http://ntfy.example.org/up1",
        "https://127.0.0.1/up1",
        "https://127.1/up1",
        "https://2130706433/up1",
        "https://[::1]/up1",
        "https://169.254.169.254/latest/meta-data/",
        "https://10.0.0.8/up1",
        "https://192.168.1.10:8443/up1",
        "https://localhost/up1",
        "https://nas.local/up1",
        "https://router.lan/up1",
        "https://user:secret-password@ntfy.example.org/up1",
        "https://ntfy.example.org@evil.example.net/up1",
        "https://ntfy.example.org/up 1",
        "https://ntfy.example.org/up#fragment",
        "file:///etc/passwd",
        "gopher://ntfy.example.org/up1",
        "ntfy.example.org/up1",
        "x",
        long.as_str(),
    ];
    for bad in refused {
        let r = env
            .put(
                &devs[0],
                "/v1/me/push",
                json!({ "provider": "unifiedpush", "token": bad }),
            )
            .await;
        r.err(422, "validation_failed");
        // The answer says what is wrong, never what was sent: the endpoint is a secret.
        let body = String::from_utf8_lossy(&r.body).into_owned();
        for fragment in [
            "secret-password",
            "169.254",
            "evil.example.net",
            "/etc/passwd",
        ] {
            assert!(!body.contains(fragment), "{bad:?} echoed in {body}");
        }
    }
    assert_eq!(env.sql_count("SELECT count(*) FROM push_registrations"), 0);
    // And the provider name itself is checked, with the new one in the list.
    let r = env
        .put(
            &devs[0],
            "/v1/me/push",
            json!({ "provider": "webpush", "token": "https://ntfy.example.org/up1" }),
        )
        .await;
    r.err(422, "validation_failed");
    assert!(String::from_utf8_lossy(&r.body).contains("unifiedpush"));
}

#[tokio::test]
async fn up3_a_sleeping_device_gets_a_constant_post() {
    let distributor = FakeDistributor::new(201);
    let env = env_with_unifiedpush(&distributor).await;
    let (devs, _) = env.space_of(3).await;
    register_up(&env, &devs[1], "https://ntfy.example.org/upBBB").await;
    register_up(&env, &devs[2], "https://push.example.net/UP/ccc").await;
    set_present(&env, &devs[2]).await;

    // B and C sleep or are present; the author's own device is never woken.
    register_up(&env, &devs[0], "https://ntfy.example.org/upAAA").await;
    env.send_item(&devs[0], &[]).await.1.ok(201);
    env.settle(500).await;

    let mut posts = distributor.posts();
    posts.sort_by(|a, b| a.0.cmp(&b.0));
    let urls: Vec<&str> = posts.iter().map(|p| p.0.as_str()).collect();
    assert_eq!(
        urls,
        vec![
            "https://ntfy.example.org/upBBB",
            "https://push.example.net/UP/ccc"
        ],
        "never to the author"
    );
    for (_, headers, body) in &posts {
        assert_eq!(body.as_slice(), br#"{"w":"1"}"#);
        let h = |name: &str| {
            headers
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(h("Content-Type"), Some("application/json"));
        assert_eq!(h("TTL"), Some("86400"));
        assert_eq!(headers.len(), 3, "nothing else: {headers:?}");
    }
    // C is the one that was present: it rings (high), B receives a normal one.
    let urgency = |url: &str| {
        posts.iter().find(|p| p.0 == url).and_then(|p| {
            p.1.iter()
                .find(|(k, _)| k == "Urgency")
                .map(|(_, v)| v.clone())
        })
    };
    assert_eq!(
        urgency("https://push.example.net/UP/ccc").as_deref(),
        Some("high")
    );
    assert_eq!(
        urgency("https://ntfy.example.org/upBBB").as_deref(),
        Some("normal")
    );
    // Nothing that identifies the item, its type or the sender goes out.
    let all: String = posts
        .iter()
        .map(|p| String::from_utf8_lossy(&p.2).into_owned())
        .collect();
    assert!(!all.contains(&devs[0].id) && !all.contains("seq") && !all.contains("item"));
}

#[tokio::test]
async fn up4_no_post_while_a_websocket_is_open() {
    let distributor = FakeDistributor::new(200);
    let env = env_with_unifiedpush(&distributor).await;
    let (devs, _) = env.space_of(2).await;
    register_up(&env, &devs[1], "https://ntfy.example.org/upBBB").await;
    let (addr, stop, _server) = serve(&env).await;
    let mut ws = Ws::open(addr, &devs[1]).await;
    env.send_item(&devs[0], &[]).await.1.ok(201);
    assert_eq!(ws.recv_json(1000).await.unwrap()["type"], "wake");
    // Reading answers the pings: the `wake` is confirmed, whatever the delay.
    assert_eq!(ws.recv_json(700).await, None);
    assert!(distributor.posts().is_empty(), "the doorbell is open");
    drop(ws);
    env.settle(300).await;
    assert!(distributor.posts().is_empty(), "nothing was left to push");
    let _ = stop.send(());
}

#[tokio::test]
async fn up4b_a_socket_that_only_looks_open_does_not_swallow_the_push() {
    let distributor = FakeDistributor::new(200);
    let env = env_with_unifiedpush(&distributor).await;
    let (devs, _) = env.space_of(2).await;
    register_up(&env, &devs[1], "https://ntfy.example.org/upBBB").await;
    let (addr, stop, _server) = serve(&env).await;
    // The phone froze or lost its network: the socket stays, nobody reads it.
    let ws = Ws::open(addr, &devs[1]).await;
    env.send_item(&devs[0], &[]).await.1.ok(201);
    // Past the confirmation delay, and past the end of the connection (pong timeout).
    env.settle(1300).await;
    let posts = distributor.posts();
    assert_eq!(posts.len(), 1, "pushed, and only once");
    assert_eq!(posts[0].2, br#"{"w":"1"}"#);
    assert!(posts[0]
        .1
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case("urgency") && v == "high"));
    drop(ws);
    let _ = stop.send(());
}

#[tokio::test]
async fn up4c_a_socket_closed_before_the_wake_was_read_is_pushed() {
    let distributor = FakeDistributor::new(200);
    let env = env_with_unifiedpush(&distributor).await;
    let (devs, _) = env.space_of(2).await;
    register_up(&env, &devs[1], "https://ntfy.example.org/upBBB").await;
    let (addr, stop, _server) = serve(&env).await;
    // The app leaves the screen just as the item arrives.
    let ws = Ws::open(addr, &devs[1]).await;
    env.send_item(&devs[0], &[]).await.1.ok(201);
    drop(ws);
    env.settle(500).await;
    assert_eq!(distributor.posts().len(), 1);
    let _ = stop.send(());
}

#[tokio::test]
async fn up4d_a_device_back_on_another_connection_is_not_pushed() {
    let distributor = FakeDistributor::new(200);
    let env = Env::with({
        let d = distributor.clone();
        move |cfg, opts| {
            cfg.unifiedpush = true;
            opts.push = PushChoice::FromConfig;
            opts.unifiedpush_http = Some(d.clone());
            // Only the end of the first connection is looked at here.
            opts.timing.ws_confirm_timeout = std::time::Duration::from_secs(30);
        }
    })
    .await;
    let (devs, _) = env.space_of(2).await;
    register_up(&env, &devs[1], "https://ntfy.example.org/upBBB").await;
    let (addr, stop, _server) = serve(&env).await;
    let first = Ws::open(addr, &devs[1]).await;
    env.send_item(&devs[0], &[]).await.1.ok(201);
    let mut second = Ws::open(addr, &devs[1]).await;
    drop(first);
    assert_eq!(second.recv_json(700).await, None);
    assert!(distributor.posts().is_empty(), "it caught up after `ready`");
    let _ = stop.send(());
}

#[tokio::test]
async fn up5_a_burst_is_merged() {
    let distributor = FakeDistributor::new(200);
    let env = env_with_unifiedpush(&distributor).await;
    let (devs, _) = env.space_of(2).await;
    register_up(&env, &devs[1], "https://ntfy.example.org/upBBB").await;
    for _ in 0..5 {
        env.send_item(&devs[0], &[]).await.1.ok(201);
    }
    env.settle(1300).await;
    assert_eq!(distributor.posts().len(), 2, "one now, one for the rest");
}

#[tokio::test]
async fn up6_a_gone_endpoint_is_dropped_but_a_failing_one_is_kept() {
    let distributor = FakeDistributor::new(410);
    let env = env_with_unifiedpush(&distributor).await;
    let (devs, _) = env.space_of(2).await;
    register_up(&env, &devs[1], "https://ntfy.example.org/upGone").await;
    env.send_item(&devs[0], &[]).await.1.ok(201);
    env.settle(400).await;
    assert_eq!(
        env.sql_count("SELECT count(*) FROM push_registrations"),
        0,
        "410: the distributor forgot the endpoint"
    );

    // A client error that is not "gone" is the relay's problem: the endpoint is kept.
    register_up(&env, &devs[1], "https://ntfy.example.org/upKept").await;
    distributor.answer(400);
    env.settle(600).await;
    env.send_item(&devs[0], &[]).await.1.ok(201);
    env.settle(400).await;
    assert_eq!(env.sql_count("SELECT count(*) FROM push_registrations"), 1);

    // 404 is gone too.
    distributor.answer(404);
    env.settle(600).await;
    env.send_item(&devs[0], &[]).await.1.ok(201);
    env.settle(400).await;
    assert_eq!(env.sql_count("SELECT count(*) FROM push_registrations"), 0);
}

#[tokio::test]
async fn up7_a_provider_that_is_not_configured_sends_nothing_and_keeps_the_endpoint() {
    let distributor = FakeDistributor::new(200);
    let d = distributor.clone();
    // `unifiedpush` stays off (the default): registrations are accepted, nothing is POSTed.
    let env = Env::with(move |_cfg, opts| {
        opts.push = PushChoice::FromConfig;
        opts.unifiedpush_http = Some(d.clone());
    })
    .await;
    let (devs, _) = env.space_of(2).await;
    register_up(&env, &devs[1], "https://ntfy.example.org/upBBB").await;
    env.send_item(&devs[0], &[]).await.1.ok(201);
    env.settle(400).await;
    assert!(distributor.posts().is_empty());
    assert_eq!(env.sql_count("SELECT count(*) FROM push_registrations"), 1);
    let v = status_json(&env).await;
    assert_eq!(v["fcm"]["state"], "disabled");
}

#[tokio::test]
async fn up8_health_is_per_service_and_one_broken_service_does_not_hide_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let account = dir.path().join("fcm.json");
    std::fs::write(&account, b"{ this is not a service account").unwrap();
    let distributor = FakeDistributor::new(201);
    let d = distributor.clone();
    let env = Env::in_dir(dir, move |cfg, opts| {
        cfg.fcm_service_account_file = Some(account.clone());
        cfg.unifiedpush = true;
        opts.push = PushChoice::FromConfig;
        opts.unifiedpush_http = Some(d.clone());
    })
    .await;

    // FCM is refused, UnifiedPush has not sent anything yet.
    let v = status_json(&env).await;
    assert_eq!(v["fcm"]["providers"]["fcm"]["state"], "auth_error");
    assert_eq!(v["fcm"]["providers"]["unifiedpush"]["state"], "unknown");
    assert_eq!(v["fcm"]["state"], "degraded", "not all of push is down");
    assert_eq!(v["fcm"]["failing"], json!(["fcm"]));
    assert!(
        v["fcm"]["providers"].get("apns").is_none(),
        "not configured"
    );

    // A successful UnifiedPush send turns that service `ok`; FCM stays refused.
    let (devs, _) = env.space_of(2).await;
    register_up(&env, &devs[1], "https://ntfy.example.org/upBBB").await;
    env.send_item(&devs[0], &[]).await.1.ok(201);
    env.settle(500).await;
    assert_eq!(distributor.posts().len(), 1);
    let v = status_json(&env).await;
    assert_eq!(v["fcm"]["providers"]["unifiedpush"]["state"], "ok");
    assert_eq!(v["fcm"]["providers"]["fcm"]["state"], "auth_error");
    assert_eq!(v["fcm"]["state"], "degraded");
    assert!(v["fcm"]["last_success_at"].is_string());
    assert!(v["fcm"]["last_error"]["class"].is_string());
    let text = admin::run(
        &env.state,
        Cmd::Status {
            json: false,
            space: None,
        },
    )
    .await
    .stdout;
    assert!(
        text.contains("push: degraded (fcm auth_error, unifiedpush ok)"),
        "{text}"
    );

    // The distributor failing says nothing about the relay: it never degrades the service.
    distributor.answer(503);
    for _ in 0..3 {
        env.settle(600).await;
        env.send_item(&devs[0], &[]).await.1.ok(201);
        env.settle(150).await;
    }
    let v = status_json(&env).await;
    assert_eq!(v["fcm"]["providers"]["unifiedpush"]["state"], "ok");
}

#[tokio::test]
async fn up9_the_health_of_a_database_without_the_new_table_is_read_as_nothing_recorded() {
    // `routing.db` of a previous version, opened as it is: the table is created, empty.
    let env = Env::with(|cfg, _| cfg.unifiedpush = true).await;
    env.state
        .spaces
        .routing()
        .write_sync(|tx| {
            tx.execute("DROP TABLE push_health_providers", [])?;
            Ok(tomi_relay::db::Tx::Commit(()))
        })
        .unwrap();
    let v = status_json(&env).await;
    assert_eq!(v["fcm"]["providers"]["unifiedpush"]["state"], "unknown");
    assert_eq!(v["fcm"]["state"], "unknown");
}

#[tokio::test]
async fn up10_the_services_that_can_send_are_announced_in_features() {
    // A relay with UnifiedPush on says so, in `hello` and in `SpaceState`; `push_listed` says the list is complete.
    let distributor = FakeDistributor::new(201);
    let env = env_with_unifiedpush(&distributor).await;
    let (devs, _) = env.space_of(1).await;
    let expected = json!(["attachment_tombstones", "push_listed", "push_unifiedpush"]);
    assert_eq!(
        env.send("GET", "/v1/hello", &[], None).await.ok(200)["features"],
        expected
    );
    assert_eq!(
        env.get(&devs[0], "/v1/space").await.ok(200)["features"],
        expected
    );

    // The same relay with the service off announces no push service, but still the list: "not served".
    let env = Env::with(|cfg, opts| {
        cfg.unifiedpush = false;
        opts.push = PushChoice::FromConfig;
    })
    .await;
    assert_eq!(
        env.send("GET", "/v1/hello", &[], None).await.ok(200)["features"],
        json!(["attachment_tombstones", "push_listed"])
    );
}

async fn set_present(env: &Env, d: &Dev) {
    env.put(d, "/v1/me/presence", json!({ "present": true }))
        .await
        .ok(204);
}
