//! Optional Prometheus metrics (`metrics_bind`, off by default), served as `GET /metrics` on a
//! listener of their own: never a route of the API. Totals of the whole relay only: no label ever
//! holds a space, a device, a name, an address or a URL.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;

use axum::extract::State;
use axum::http::header::CONTENT_TYPE;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;

use crate::push::{health_key, HEALTH_KEYS};
use crate::state::AppState;

/// The Prometheus text format.
pub const CONTENT_TYPE_TEXT: &str = "text/plain; version=0.0.4; charset=utf-8";

const STATUS_CLASSES: [&str; 4] = ["2xx", "3xx", "4xx", "5xx"];
const PUSH_OUTCOMES: [&str; 3] = ["ok", "unregistered", "error"];

/// Result class of a single push attempt for metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PushAttemptOutcome {
    Ok = 0,
    Unregistered = 1,
    Error = 2,
}

/// The counters, in memory: a restart starts them again from zero.
#[derive(Debug)]
pub struct Metrics {
    started_ms: i64,
    /// Answers by status class, in the order of [`STATUS_CLASSES`].
    http: [AtomicU64; 4],
    ratelimit_rejected: AtomicU64,
    /// Counts for each service of [`HEALTH_KEYS`], in the order of [`PUSH_OUTCOMES`].
    push: [[AtomicU64; PUSH_OUTCOMES.len()]; HEALTH_KEYS.len()],
}

impl Metrics {
    pub fn new(started_ms: i64) -> Self {
        Self {
            started_ms,
            http: Default::default(),
            ratelimit_rejected: AtomicU64::new(0),
            push: Default::default(),
        }
    }

    /// One answer of the API listener. Every `429` (rate limits and admin action ceilings) is counted.
    pub(crate) fn http_response(&self, status: u16) {
        if let Some(c) = usize::from(status / 100)
            .checked_sub(2)
            .and_then(|i| self.http.get(i))
        {
            c.fetch_add(1, Relaxed);
        }
        if status == StatusCode::TOO_MANY_REQUESTS.as_u16() {
            self.ratelimit_rejected.fetch_add(1, Relaxed);
        }
    }

    /// One attempt for a push service. `provider` is the one of the registration (`apns-sandbox`
    /// counts as `apns`); an unknown one is not counted.
    pub(crate) fn push_attempt(&self, provider: &str, outcome: PushAttemptOutcome) {
        let Some(key) = health_key(provider) else {
            return;
        };
        if let Some(c) = HEALTH_KEYS.iter().position(|k| *k == key) {
            self.push[c][outcome as usize].fetch_add(1, Relaxed);
        }
    }
}

/// One family: `# HELP`, `# TYPE`, then a line for each `(labels, value)`.
fn family(out: &mut String, name: &str, kind: &str, help: &str, samples: &[(String, u64)]) {
    // Writing into a `String` cannot fail.
    let _ = writeln!(out, "# HELP {name} {help}");
    let _ = writeln!(out, "# TYPE {name} {kind}");
    for (labels, value) in samples {
        let _ = writeln!(out, "{name}{labels} {value}");
    }
}

fn gauge(out: &mut String, name: &str, help: &str, value: u64) {
    family(out, name, "gauge", help, &[(String::new(), value)]);
}

/// The whole exposition. A value that cannot be read (database or disk probe) is left out of
/// this scrape rather than reported as zero or `u64::MAX`.
pub async fn render(st: &AppState) -> String {
    let inner = Arc::clone(st);
    // Sums in the databases (no walk of the files) and the disk probe, off the async workers.
    let (trash, used, disk_free) = tokio::task::spawn_blocking(move || {
        let trash = inner
            .spaces
            .routing()
            .read_sync(|tx| crate::trash::rows(tx))
            .ok()
            .map(|r| r.len() as u64);
        let used = inner.spaces.others_used(None).ok();
        let disk_free = Some(inner.disk_free()).filter(|&b| b != u64::MAX);
        (trash, used, disk_free)
    })
    .await
    .unwrap_or((None, None, None));

    let m = &st.metrics;
    let mut out = String::new();
    family(
        &mut out,
        "tomi_relay_info",
        "gauge",
        "Version of the relay; always 1.",
        &[(format!("{{version=\"{}\"}}", env!("CARGO_PKG_VERSION")), 1)],
    );
    gauge(
        &mut out,
        "tomi_relay_uptime_seconds",
        "Seconds since the relay started.",
        u64::try_from((st.now() - m.started_ms) / 1000).unwrap_or(0),
    );
    gauge(
        &mut out,
        "tomi_relay_spaces",
        "Spaces hosted by the relay.",
        st.spaces.list().len() as u64,
    );
    if let Some(n) = trash {
        gauge(
            &mut out,
            "tomi_relay_spaces_in_trash",
            "Deleted spaces still in the trash.",
            n,
        );
    }
    gauge(
        &mut out,
        "tomi_relay_ws_connections",
        "Authenticated WebSocket connections open.",
        st.hub.total_connections() as u64,
    );
    if let Some(n) = disk_free {
        gauge(
            &mut out,
            "tomi_relay_disk_free_bytes",
            "Free bytes on the filesystem of the data directory.",
            n,
        );
    }
    if let Some(n) = used {
        gauge(
            &mut out,
            "tomi_relay_storage_used_bytes",
            "Bytes counted against the relay quota, all spaces together.",
            n,
        );
    }
    let classes: Vec<(String, u64)> = STATUS_CLASSES
        .iter()
        .zip(&m.http)
        .map(|(class, c)| (format!("{{status_class=\"{class}\"}}"), c.load(Relaxed)))
        .collect();
    family(
        &mut out,
        "tomi_relay_http_requests_total",
        "counter",
        "Requests answered by the API listener, by status class (101 upgrades are not counted).",
        &classes,
    );
    family(
        &mut out,
        "tomi_relay_ratelimit_rejected_total",
        "counter",
        "Requests refused with 429.",
        &[(String::new(), m.ratelimit_rejected.load(Relaxed))],
    );
    let push: Vec<(String, u64)> = HEALTH_KEYS
        .iter()
        .zip(&m.push)
        .flat_map(|(provider, counts)| {
            PUSH_OUTCOMES.iter().zip(counts).map(move |(outcome, c)| {
                (
                    format!("{{provider=\"{provider}\",outcome=\"{outcome}\"}}"),
                    c.load(Relaxed),
                )
            })
        })
        .collect();
    family(
        &mut out,
        "tomi_relay_push_attempts_total",
        "counter",
        "Push wake-up attempts by provider and outcome (ok, unregistered, error), retries included.",
        &push,
    );
    out
}

async fn metrics(State(st): State<AppState>) -> Response {
    ([(CONTENT_TYPE, CONTENT_TYPE_TEXT)], render(&st).await).into_response()
}

async fn not_found() -> StatusCode {
    StatusCode::NOT_FOUND
}

/// The router of the metrics listener: `GET /metrics`, and `404` for everything else.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/metrics", get(metrics).fallback(not_found))
        .fallback(not_found)
        .with_state(state)
}
