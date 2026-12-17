//! The optional Prometheus endpoint (`metrics_bind`): a listener of its own, totals only.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::result_large_err)]

mod common;

use std::io::{Read, Write};
use std::net::SocketAddr;

use axum::body::Body;
use axum::http::Request;
use common::*;
use serde_json::json;
use tower::ServiceExt;

/// `method path` on the router of the metrics listener: status, content type, body.
async fn on_metrics(env: &Env, method: &str, path: &str) -> (u16, String, String) {
    let router = tomi_relay::metrics::router(env.state.clone());
    let req = Request::builder()
        .method(method)
        .uri(path)
        .body(Body::empty())
        .unwrap();
    let resp = router.oneshot(req).await.unwrap();
    let (parts, body) = resp.into_parts();
    let body = axum::body::to_bytes(body, usize::MAX).await.unwrap();
    let kind = parts
        .headers
        .get("content-type")
        .map(|v| v.to_str().unwrap().to_owned())
        .unwrap_or_default();
    (
        parts.status.as_u16(),
        kind,
        String::from_utf8(body.to_vec()).unwrap(),
    )
}

async fn scrape(env: &Env) -> String {
    let (status, _, text) = on_metrics(env, "GET", "/metrics").await;
    assert_eq!(status, 200);
    text
}

/// The value of one series, written exactly as in the exposition (name and labels).
#[track_caller]
fn value(text: &str, series: &str) -> u64 {
    text.lines()
        .find_map(|l| l.strip_prefix(series)?.strip_prefix(' '))
        .unwrap_or_else(|| panic!("no series {series} in:\n{text}"))
        .parse()
        .unwrap()
}

#[tokio::test]
async fn the_api_router_serves_no_metrics() {
    for bind in [None, Some(SocketAddr::from(([127, 0, 0, 1], 9100)))] {
        let env = Env::with(|cfg, _| cfg.metrics_bind = bind).await;
        for path in ["/metrics", "/metrics/", "/v1/metrics"] {
            let r = env.send("GET", path, &[], None).await;
            assert_eq!(r.status, 404, "{path}");
            assert!(!String::from_utf8_lossy(&r.body).contains("tomi_relay_"));
        }
    }
}

#[tokio::test]
async fn the_metrics_router_serves_the_exposition_and_nothing_else() {
    let env = Env::new().await;
    let (status, kind, text) = on_metrics(&env, "GET", "/metrics").await;
    assert_eq!(status, 200);
    assert_eq!(kind, "text/plain; version=0.0.4; charset=utf-8");
    assert!(text.ends_with('\n'));

    let families = [
        ("tomi_relay_info", "gauge"),
        ("tomi_relay_uptime_seconds", "gauge"),
        ("tomi_relay_spaces", "gauge"),
        ("tomi_relay_spaces_in_trash", "gauge"),
        ("tomi_relay_ws_connections", "gauge"),
        ("tomi_relay_disk_free_bytes", "gauge"),
        ("tomi_relay_storage_used_bytes", "gauge"),
        ("tomi_relay_http_requests_total", "counter"),
        ("tomi_relay_ratelimit_rejected_total", "counter"),
        ("tomi_relay_push_attempts_total", "counter"),
    ];
    for (name, kind) in families {
        assert!(text.contains(&format!("# HELP {name} ")), "{name}\n{text}");
        assert!(
            text.contains(&format!("# TYPE {name} {kind}\n")),
            "{name}\n{text}"
        );
    }
    // Every line is a comment or a sample of a declared family with a numeric value.
    let mut current = "";
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("# TYPE ") {
            current = rest.split(' ').next().unwrap();
        } else if !line.starts_with('#') {
            let (series, v) = line.rsplit_once(' ').unwrap();
            assert_eq!(series.split('{').next().unwrap(), current, "{line}");
            v.parse::<u64>().unwrap();
        }
    }
    let version = env!("CARGO_PKG_VERSION");
    assert_eq!(
        value(&text, &format!("tomi_relay_info{{version=\"{version}\"}}")),
        1
    );
    for class in ["2xx", "3xx", "4xx", "5xx"] {
        value(
            &text,
            &format!("tomi_relay_http_requests_total{{status_class=\"{class}\"}}"),
        );
    }
    for provider in ["fcm", "apns", "unifiedpush"] {
        for outcome in ["ok", "unregistered", "error"] {
            let series = format!(
                "tomi_relay_push_attempts_total{{provider=\"{provider}\",outcome=\"{outcome}\"}}"
            );
            assert_eq!(value(&text, &series), 0);
        }
    }

    for (method, path) in [
        ("GET", "/"),
        ("GET", "/healthz"),
        ("GET", "/v1/hello"),
        ("GET", "/metrics/"),
        ("POST", "/metrics"),
        ("DELETE", "/metrics"),
    ] {
        let (status, _, body) = on_metrics(&env, method, path).await;
        assert_eq!(status, 404, "{method} {path}");
        assert!(body.is_empty());
    }
}

#[tokio::test]
async fn the_values_follow_the_activity() {
    let env = Env::new().await;
    let before = scrape(&env).await;
    assert_eq!(value(&before, "tomi_relay_spaces"), 0);
    assert_eq!(value(&before, "tomi_relay_storage_used_bytes"), 0);
    assert_eq!(value(&before, "tomi_relay_uptime_seconds"), 0);

    let (devs, _) = env.space_of(2).await;
    env.send_item(&devs[0], &[]).await.1.ok(201);
    env.disk.set(123_456);
    env.clock.advance_ms(90_000);
    let text = scrape(&env).await;
    assert_eq!(value(&text, "tomi_relay_spaces"), 1);
    assert_eq!(value(&text, "tomi_relay_disk_free_bytes"), 123_456);
    assert_eq!(value(&text, "tomi_relay_uptime_seconds"), 90);
    assert!(value(&text, "tomi_relay_storage_used_bytes") >= 300);

    // One 200 and one 404 more; a scrape itself is not counted.
    let ok = "tomi_relay_http_requests_total{status_class=\"2xx\"}";
    let refused = "tomi_relay_http_requests_total{status_class=\"4xx\"}";
    env.send("GET", "/healthz", &[], None).await.ok(200);
    assert_eq!(env.send("GET", "/nowhere", &[], None).await.status, 404);
    let after = scrape(&env).await;
    assert_eq!(value(&after, ok), value(&text, ok) + 1);
    assert_eq!(value(&after, refused), value(&text, refused) + 1);
}

#[tokio::test]
async fn a_deleted_space_moves_to_the_trash_gauge() {
    let env = Env::new().await;
    env.space_of(1).await;
    assert_eq!(value(&scrape(&env).await, "tomi_relay_spaces_in_trash"), 0);
    let registry = env.state.spaces.lock_registry().await;
    env.state
        .delete_space_keep(&env.space(), registry, None, true)
        .await;
    let text = scrape(&env).await;
    assert_eq!(value(&text, "tomi_relay_spaces"), 0);
    assert_eq!(value(&text, "tomi_relay_spaces_in_trash"), 1);
}

#[tokio::test]
async fn refused_rate_limits_are_counted() {
    let env = Env::with(|cfg, _| {
        cfg.rl_ip_static = Rate {
            per_minute: 1.0,
            burst: 1,
        };
    })
    .await;
    env.send("GET", "/healthz", &[], None).await.ok(200);
    env.send("GET", "/healthz", &[], None)
        .await
        .err(429, "rate_limited");
    let text = scrape(&env).await;
    assert_eq!(value(&text, "tomi_relay_ratelimit_rejected_total"), 1);
    assert_eq!(
        value(
            &text,
            "tomi_relay_http_requests_total{status_class=\"4xx\"}"
        ),
        1
    );
}

#[tokio::test]
async fn open_websockets_are_counted() {
    let env = Env::new().await;
    let (devs, _) = env.space_of(2).await;
    let (addr, stop, server) = serve(&env).await;
    let gauge = "tomi_relay_ws_connections";
    assert_eq!(value(&scrape(&env).await, gauge), 0);
    let first = Ws::open(addr, &devs[0]).await;
    let second = Ws::open(addr, &devs[1]).await;
    assert_eq!(value(&scrape(&env).await, gauge), 2);
    drop(first);
    for _ in 0..100 {
        if value(&scrape(&env).await, gauge) == 1 {
            break;
        }
        env.settle(20).await;
    }
    assert_eq!(value(&scrape(&env).await, gauge), 1);
    drop(second);
    let _ = stop.send(());
    server.await.unwrap();
}

#[tokio::test]
async fn push_attempts_are_counted_by_service_and_outcome() {
    let env = Env::new().await;
    let (devs, _) = env.space_of(2).await;
    env.put(
        &devs[1],
        "/v1/me/push",
        json!({ "provider": "fcm", "token": "tok-metrics" }),
    )
    .await
    .ok(204);
    env.send_item(&devs[0], &[]).await.1.ok(201);
    env.settle(300).await;

    env.put(
        &devs[1],
        "/v1/me/push",
        json!({ "provider": "apns-sandbox", "token": "a1".repeat(32) }),
    )
    .await
    .ok(204);
    env.push.push_result(Err(PushError::InvalidArgument));
    // Past the anti-burst window of the tests.
    env.settle(600).await;
    env.send_item(&devs[0], &[]).await.1.ok(201);
    env.settle(300).await;

    let text = scrape(&env).await;
    let series = |p: &str, o: &str| {
        value(
            &text,
            &format!("tomi_relay_push_attempts_total{{provider=\"{p}\",outcome=\"{o}\"}}"),
        )
    };
    assert_eq!(series("fcm", "ok"), 1);
    assert_eq!(series("fcm", "error"), 0);
    assert_eq!(series("apns", "error"), 1);
    assert_eq!(series("apns", "ok"), 0);
    assert_eq!(series("apns", "unregistered"), 0);

    env.push.push_result(Err(PushError::Unregistered));
    env.settle(600).await;
    env.send_item(&devs[0], &[]).await.1.ok(201);
    env.settle(300).await;
    let text = scrape(&env).await;
    let unreg = value(
        &text,
        "tomi_relay_push_attempts_total{provider=\"apns\",outcome=\"unregistered\"}",
    );
    assert_eq!(unreg, 1);
}

#[tokio::test]
async fn nothing_identifies_a_space_a_device_or_a_caller() {
    let env = Env::new().await;
    let mut founder = Dev::new("Zanzibar-laptop");
    env.create_space(&mut founder).await;
    let mut phone = Dev::new("Quokka-phone");
    env.add_device(&founder, &mut phone).await;
    env.put(
        &phone,
        "/v1/me/push",
        json!({ "provider": "fcm", "token": "tok-private" }),
    )
    .await
    .ok(204);
    let (item, sent) = env.send_item(&founder, &[]).await;
    sent.ok(201);
    env.settle(300).await;
    let req = Request::builder()
        .uri(format!("/v1/secret-path-{}", founder.id))
        .header("x-forwarded-for", "203.0.113.77")
        .body(Body::empty())
        .unwrap();
    env.call_from(SocketAddr::from(([127, 0, 0, 1], 5000)), req)
        .await;

    let text = scrape(&env).await;
    for needle in [
        env.space_id.as_str(),
        &env.space_id[..8],
        founder.id.as_str(),
        phone.id.as_str(),
        "Zanzibar",
        "Quokka",
        item.as_str(),
        "tok-private",
        founder.tok(),
        "203.0.113",
        "127.0.0.1",
        "secret-path",
        "relay.test",
    ] {
        assert!(!text.contains(needle), "{needle} leaked:\n{text}");
    }
    // Only these labels exist.
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        if let Some((_, rest)) = line.split_once('{') {
            let labels = rest.split_once('}').unwrap().0;
            for label in labels.split(',') {
                let name = label.split_once('=').unwrap().0;
                assert!(
                    ["version", "status_class", "provider", "outcome"].contains(&name),
                    "{line}"
                );
            }
        }
    }
}

/// A plain HTTP/1.1 `GET` on a real socket: the whole answer.
async fn http_get(addr: SocketAddr, path: &'static str) -> String {
    tokio::task::spawn_blocking(move || {
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        write!(
            s,
            "GET {path} HTTP/1.1\r\nHost: relay\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn the_two_listeners_serve_and_stop_together() {
    use tomi_relay::app::{bind_metrics, serve_with_metrics};

    let env = Env::new().await;
    assert!(
        bind_metrics(&env.state.cfg).await.unwrap().is_none(),
        "no socket without metrics_bind"
    );
    let mut cfg = env.state.cfg.clone();
    cfg.metrics_bind = Some(SocketAddr::from(([127, 0, 0, 1], 0)));
    let metrics = bind_metrics(&cfg).await.unwrap().unwrap();
    let api = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (api_addr, metrics_addr) = (api.local_addr().unwrap(), metrics.local_addr().unwrap());
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(serve_with_metrics(
        env.state.clone(),
        api,
        Some(metrics),
        async {
            let _ = stopped.await;
        },
    ));

    let answer = http_get(metrics_addr, "/metrics").await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.contains("\ntomi_relay_spaces 0\n"), "{answer}");
    assert!(http_get(api_addr, "/metrics")
        .await
        .starts_with("HTTP/1.1 404"));

    let _ = stop.send(());
    tokio::time::timeout(std::time::Duration::from_secs(10), server)
        .await
        .expect("the relay did not stop")
        .unwrap()
        .unwrap();
    assert!(
        std::net::TcpStream::connect(metrics_addr).is_err(),
        "the metrics listener is closed"
    );
}
