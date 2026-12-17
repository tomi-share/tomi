//! Assembly: opening the relay (data directory, lock, database, start-up clean-up, push),
//! and serving it.

use std::collections::HashSet;
use std::future::{Future, IntoFuture};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::params;

use crate::apns::{ApnsCredentials, ApnsSender, Http2Poster};
use crate::blobstore;
use crate::clock::{Clock, SystemClock};
use crate::config::{Config, Timing};
use crate::db::Db;
use crate::disk::{DiskProbe, RealDisk};
use crate::fcm::{FcmCredentials, FcmSender, HttpPost, UreqPoster};
use crate::hub::{close, Hub};
use crate::install;
use crate::metrics::Metrics;
use crate::push::{
    set_health, Counted, ProviderSenders, PushDispatcher, PushSender, Switched, HEALTH_APNS,
    HEALTH_FCM, HEALTH_UNIFIEDPUSH,
};
use crate::ratelimit::Limiter;
use crate::routes;
use crate::spaces::{data_refused, Space, Spaces};
use crate::state::{AppState, Inner, PairingWatch};
use crate::unifiedpush::{UnifiedPushPoster, UnifiedPushSender};

/// Start of the error given when another process holds the data directory (`relay.lock`): the
/// administration commands recognise it to explain what to do.
pub const DATA_DIR_IN_USE: &str = "another tomi-relay is using";

/// How push is wired.
#[derive(Clone, Default)]
pub enum PushChoice {
    /// FCM if `fcm_service_account_file` is configured, else disabled.
    #[default]
    FromConfig,
    /// No push.
    Disabled,
    /// A given sender (tests).
    Custom(Arc<dyn PushSender>),
}

/// What the caller can replace (tests, `admin`).
#[derive(Clone)]
pub struct Options {
    pub clock: Arc<dyn Clock>,
    pub disk: Arc<dyn DiskProbe>,
    pub timing: Timing,
    pub push: PushChoice,
    /// Start the periodic purge and compaction.
    pub background: bool,
    /// Take `<data_dir>/relay.lock` (a serving relay, or an `admin` command that writes).
    pub hold_lock: bool,
    /// Look, do not touch: for an `admin` command that only reads and holds no lock. Nothing is
    /// written to the data directory (no migration, no `routing.db` created, no row deleted, no
    /// directory created) and every write fails with `503`. Implies no `cleanup`.
    pub read_only: bool,
    /// Run the start-up clean-up (legacy token file, orphan blob files, partial uploads). Only
    /// safe when no other process serves the same data directory.
    pub cleanup: bool,
    /// HTTP client of the FCM sender (default: real HTTPS).
    pub fcm_http: Option<Arc<dyn HttpPost>>,
    /// Base URL of the FCM API (default: Google's).
    pub fcm_base: Option<String>,
    /// HTTP client of the APNs sender (default: real HTTP/2).
    pub apns_http: Option<Arc<dyn HttpPost>>,
    /// Base URL replacing both APNs endpoints (default: Apple's).
    pub apns_base: Option<String>,
    /// HTTP client of the UnifiedPush sender (default: the real one, which refuses everything
    /// that is not a public https endpoint; tests plug a double).
    pub unifiedpush_http: Option<Arc<dyn HttpPost>>,
}

/// The bundle identifier of the Tomi apps of Apple.
const APNS_DEFAULT_TOPIC: &str = "eu.shaffe.tomi";

impl Default for Options {
    fn default() -> Self {
        Self {
            clock: Arc::new(SystemClock),
            disk: Arc::new(RealDisk),
            timing: Timing::default(),
            push: PushChoice::FromConfig,
            background: true,
            hold_lock: true,
            read_only: false,
            cleanup: true,
            fcm_http: None,
            fcm_base: None,
            apns_http: None,
            apns_base: None,
            unifiedpush_http: None,
        }
    }
}

/// Opens the relay: directories, lock, `routing.db` and the spaces, start-up clean-up, push
/// dispatcher.
pub async fn open(cfg: Config, opts: Options) -> anyhow::Result<AppState> {
    cfg.validate()?;
    let trusted = cfg.trusted_nets()?;
    if opts.read_only && opts.hold_lock {
        anyhow::bail!("a read-only open holds no lock");
    }
    // Before anything is created in the data directory (§8.6): a volume that is not mounted
    // must not turn into a new, empty relay.
    if cfg.require_existing_data_dir && looks_empty(&cfg.data_dir) {
        return Err(data_refused(anyhow::anyhow!(
            "data_dir looks empty (volume not mounted?): refusing to start; set require_existing_data_dir = false for a first installation"
        )));
    }
    if !opts.read_only {
        std::fs::create_dir_all(&cfg.data_dir).map_err(|e| {
            data_refused(anyhow::Error::new(e).context(format!(
                "cannot create the data directory {}",
                cfg.data_dir.display()
            )))
        })?;
    }

    let lock_file = if opts.hold_lock {
        // A lock file that cannot be opened is the data's fault (`78`); only a lock that is
        // really held by another process is an ordinary failure (`1`).
        let f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(cfg.path("relay.lock"))
            .map_err(|e| data_refused(anyhow::Error::new(e).context("cannot open relay.lock")))?;
        f.try_lock().map_err(|e| match e {
            std::fs::TryLockError::WouldBlock => {
                anyhow::anyhow!("{DATA_DIR_IN_USE} {}", cfg.data_dir.display())
            }
            std::fs::TryLockError::Error(e) => {
                data_refused(anyhow::Error::new(e).context("cannot lock relay.lock"))
            }
        })?;
        Some(f)
    } else {
        None
    };

    // The layout of a single-space relay is migrated here, before anything is opened (only by a
    // process that may write: a read-only one refuses an unmigrated directory).
    let spaces = Arc::new(if opts.read_only {
        Spaces::open_read_only(&cfg.data_dir)?
    } else {
        Spaces::open(&cfg.data_dir)?
    });
    let now = opts.clock.now_ms();
    if opts.cleanup && !opts.read_only {
        startup_cleanup(&cfg, &spaces, now).map_err(data_refused)?;
    }

    let hub = Arc::new(Hub::new());
    let metrics = Arc::new(Metrics::new(now));
    // The dispatcher, the services it can send through that nothing switches while the relay runs
    // (announced to the clients in `features`), and whether it holds the UnifiedPush sender that the
    // web panel switches.
    let (push, push_services, unifiedpush_switch) = match opts.push.clone() {
        PushChoice::Disabled => (PushDispatcher::disabled(), Vec::new(), false),
        // A test double: what it serves is not announced.
        PushChoice::Custom(sender) => (
            PushDispatcher::spawn(
                Arc::new(Counted::new(sender, metrics.clone())),
                spaces.clone(),
                hub.clone(),
                opts.clock.clone(),
                opts.timing.push_min_interval,
            ),
            Vec::new(),
            false,
        ),
        PushChoice::FromConfig => {
            let mut senders = ProviderSenders::default();
            // The services that are configured but cannot work, with the class of the problem:
            // each is recorded under its own name, the others are not touched.
            let mut broken: Vec<(&'static str, &'static str)> = Vec::new();
            if let Some(file) = &cfg.fcm_service_account_file {
                match FcmCredentials::load(file, cfg.fcm_project_id.as_deref()) {
                    Ok(creds) => {
                        let http: Arc<dyn HttpPost> = opts
                            .fcm_http
                            .clone()
                            .unwrap_or_else(|| Arc::new(UreqPoster::default()));
                        senders.fcm = Some(Arc::new(FcmSender::new(
                            creds,
                            http,
                            opts.clock.clone(),
                            opts.fcm_base.clone(),
                        )));
                    }
                    Err(e) => {
                        // The relay keeps serving; only that push doorbell is out (§6.3).
                        tracing::error!(
                            "push: the FCM service account is unusable ({e}); FCM is disabled"
                        );
                        broken.push((HEALTH_FCM, "invalid_service_account"));
                    }
                }
            }
            if let Some(file) = &cfg.apns_key_file {
                let creds = match (&cfg.apns_key_id, &cfg.apns_team_id) {
                    (Some(key_id), Some(team_id)) => ApnsCredentials::load(
                        file,
                        key_id,
                        team_id,
                        cfg.apns_topic.as_deref().unwrap_or(APNS_DEFAULT_TOPIC),
                    )
                    .map_err(|e| e.to_string()),
                    _ => Err(
                        "apns_key_id and apns_team_id are required with apns_key_file".to_owned(),
                    ),
                };
                let http: Result<Arc<dyn HttpPost>, String> = match opts.apns_http.clone() {
                    Some(http) => Ok(http),
                    None => Http2Poster::new().map(|p| Arc::new(p) as Arc<dyn HttpPost>),
                };
                match creds.and_then(|c| http.map(|h| (c, h))) {
                    Ok((creds, http)) => {
                        senders.apns = Some(Arc::new(ApnsSender::new(
                            creds,
                            http,
                            opts.clock.clone(),
                            opts.apns_base.clone(),
                        )));
                    }
                    Err(e) => {
                        // The same: the relay serves, the Apple devices are not woken (§6.4).
                        tracing::error!("push: the APNs key is unusable ({e}); APNs is disabled");
                        broken.push((HEALTH_APNS, "invalid_apns_key"));
                    }
                }
            }
            // No credential to get wrong: the sender always works. It always exists, behind a
            // switch (the configuration, then what the web panel sets), so that the panel can turn
            // UnifiedPush on without a restart; off, it sends nothing.
            let up_http: Arc<dyn HttpPost> = opts
                .unifiedpush_http
                .clone()
                .unwrap_or_else(|| Arc::new(UnifiedPushPoster::default()));
            let (up_spaces, up_config) = (spaces.clone(), cfg.unifiedpush);
            senders.unifiedpush = Some(Arc::new(Switched::new(
                Arc::new(UnifiedPushSender::new(up_http)),
                move || up_spaces.panel_unifiedpush().unwrap_or(up_config),
            )));
            let unifiedpush_on = spaces.panel_unifiedpush().unwrap_or(cfg.unifiedpush);
            for &(provider, class) in &broken {
                write_health(spaces.routing(), now, provider, "auth_error", Some(class));
            }
            let working = [
                (HEALTH_FCM, senders.fcm.is_some()),
                (HEALTH_APNS, senders.apns.is_some()),
                (HEALTH_UNIFIEDPUSH, unifiedpush_on),
            ];
            for (provider, on) in working {
                if on {
                    write_health(spaces.routing(), now, provider, "unknown", None);
                }
            }
            let services = senders.services();
            (
                PushDispatcher::spawn(
                    Arc::new(Counted::new(Arc::new(senders), metrics.clone())),
                    spaces.clone(),
                    hub.clone(),
                    opts.clock.clone(),
                    opts.timing.push_min_interval,
                ),
                services,
                true,
            )
        }
    };

    let limiter = Limiter::new(opts.clock.clone());
    // The panel, if asked for: its secret path is created at the first start with it on. A
    // read-only open (an `admin` command that only looks) never serves it.
    let admin_web = if cfg.admin_web && !opts.read_only {
        Some(crate::admin_web::AdminWeb::open(
            &cfg,
            spaces.routing(),
            now,
        )?)
    } else {
        None
    };
    let state: AppState = Arc::new(Inner {
        cfg,
        timing: opts.timing,
        clock: opts.clock,
        spaces,
        hub,
        limiter,
        disk: opts.disk,
        push,
        metrics,
        push_services,
        unifiedpush_switch,
        trusted,
        pairing: PairingWatch::default(),
        admin_web,
        blob_busy: Mutex::new(HashSet::new()),
        lock_file: Mutex::new(lock_file),
    });
    if opts.background {
        crate::maintenance::spawn(state.clone());
    }
    Ok(state)
}

/// Whether `data_dir` holds nothing of a relay: neither `routing.db`, nor `spaces/`, nor the
/// layout of the one-space relay (`tomi.db`, `blobs/`, `install-token`, §10.1.1). A directory
/// that does not exist or cannot be read looks empty too.
fn looks_empty(data_dir: &std::path::Path) -> bool {
    let present = |name: &str| std::fs::symlink_metadata(data_dir.join(name)).is_ok();
    ![
        crate::spaces::ROUTING_FILE,
        crate::spaces::SPACES_DIR,
        "tomi.db",
        "blobs",
        "install-token",
    ]
    .iter()
    .any(|n| present(n))
}

fn write_health(routing: &Db, now: i64, provider: &str, state: &str, error: Option<&str>) {
    let (state, error) = (state.to_owned(), error.map(str::to_owned));
    let r = routing.write_sync(|tx| {
        set_health(tx, now, provider, &state, error.as_deref(), false)?;
        Ok(crate::db::Tx::Commit(()))
    });
    if r.is_err() {
        tracing::warn!("cannot record the push health");
    }
}

/// The installation token of a relay that has neither a space nor a pending invitation (a
/// fresh install): an invitation is created and its token returned, so that the caller can show
/// it. `None` when the relay already has a space or an invitation (`api-v1.md` §3.1).
///
/// The token is shown exactly once; the relay keeps only its hash. [`announce_invitation`] calls it
/// and logs the token; the `admin` commands never do.
pub fn first_invitation(st: &AppState) -> anyhow::Result<Option<String>> {
    if !st.spaces.is_empty() || !install::list(st.spaces.routing())?.is_empty() {
        return Ok(None);
    }
    Ok(Some(install::create(st.spaces.routing(), st.now())?))
}

/// What `tomi-relay` does about invitations once it is open and about to serve: on a fresh install
/// it creates the first invitation and logs its token, the one documented exception to "no token
/// in the logs" (`api-v1.md` §3.1); otherwise it logs no token. The relay keeps only the hash of
/// a token, so a token is shown here once; `admin invite --new` makes another. Returns the token
/// if one was created.
pub fn announce_invitation(st: &AppState) -> anyhow::Result<Option<String>> {
    let token = first_invitation(st)?;
    match &token {
        Some(t) => tracing::warn!("install token: {t}"),
        None if st.spaces.is_empty() => tracing::info!(
            "no space yet: `tomi-relay admin invite --new` creates an installation token"
        ),
        None => {}
    }
    Ok(token)
}

/// Start-up clean-up (§3.1, §8.3): the legacy installation token file, and, in every space,
/// blob files without a row and partial uploads whose file does not match the recorded offset.
fn startup_cleanup(cfg: &Config, spaces: &Spaces, now: i64) -> anyhow::Result<()> {
    // The older layout kept the token in clear in a file: it becomes an invitation (so the token
    // stays valid) unless a space exists, and the file goes.
    if let Some(token) = install::take_legacy_file(&cfg.data_dir) {
        if spaces.is_empty() {
            install::insert(spaces.routing(), &install::hash(&token), now)?;
        }
    }
    for space in spaces.list() {
        cleanup_space(&space)?;
    }
    Ok(())
}

fn cleanup_space(space: &Space) -> anyhow::Result<()> {
    cleanup_blob_dir(
        space,
        &space.dir,
        "SELECT blob_id, complete, upload_offset FROM blobs",
        "UPDATE blobs SET upload_offset = ?2 WHERE blob_id = ?1",
        "blob",
    )?;
    cleanup_blob_dir(
        space,
        &space.dir.join("inbox"),
        "SELECT blob_id, complete, upload_offset FROM inbox_blobs",
        "UPDATE inbox_blobs SET upload_offset = ?2 WHERE blob_id = ?1",
        "inbox blob",
    )?;
    Ok(())
}

fn cleanup_blob_dir(
    space: &Space,
    dir: &std::path::Path,
    select_sql: &str,
    update_sql: &str,
    label: &str,
) -> anyhow::Result<()> {
    let db = &space.db;
    let rows: Vec<(Vec<u8>, i64, i64)> = db.read_sync(|tx| {
        let mut st = tx.prepare(select_sql)?;
        let v = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(v)
    })?;
    let known: HashSet<[u8; 16]> = rows
        .iter()
        .filter_map(|(id, _, _)| <[u8; 16]>::try_from(id.as_slice()).ok())
        .collect();
    let mut removed = 0usize;
    for id in blobstore::list(dir) {
        if !known.contains(&id) {
            blobstore::remove(dir, &id);
            removed += 1;
        }
    }
    if removed > 0 {
        tracing::info!(
            space = space.short_id(),
            "start-up: {removed} orphan {label} files removed"
        );
    }
    for (id, complete, offset) in rows {
        let Ok(id) = <[u8; 16]>::try_from(id.as_slice()) else {
            continue;
        };
        if complete != 0 {
            continue;
        }
        let file = blobstore::path(dir, &id);
        let len =
            std::fs::metadata(&file).map_or(0, |m| i64::try_from(m.len()).unwrap_or(i64::MAX));
        if len > offset {
            // A part was being written when the process stopped: cut it off.
            if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&file) {
                let _ = f.set_len(u64::try_from(offset).unwrap_or(0));
            }
        } else if len < offset {
            db.write_sync(|tx| {
                tx.execute(update_sql, params![id.to_vec(), len])?;
                Ok(crate::db::Tx::Commit(()))
            })?;
        }
    }
    Ok(())
}
/// Serves the API on `listener` until `shutdown` completes. The WebSocket connections are
/// closed with `1001 going_away` first (§5.4).
pub async fn serve(
    state: AppState,
    listener: tokio::net::TcpListener,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let app = routes::router(state.clone());
    let hub = state.hub.clone();
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown.await;
        hub.close_all(close::GOING_AWAY, "going_away").await;
    })
    .await
}

/// The listener of `GET /metrics`, or `None` (no socket at all) without `metrics_bind`. A
/// non-loopback address is accepted, with a warning.
pub async fn bind_metrics(cfg: &Config) -> std::io::Result<Option<tokio::net::TcpListener>> {
    let Some(addr) = cfg.metrics_bind else {
        return Ok(None);
    };
    let listener = tokio::net::TcpListener::bind(addr).await?;
    if !addr.ip().to_canonical().is_loopback() {
        tracing::warn!(
            "metrics_bind {addr} is not a loopback address: /metrics has no authentication, keep it out of reach of the internet"
        );
    }
    tracing::info!(metrics = %addr, "metrics listening");
    Ok(Some(listener))
}

/// [`serve`], plus `GET /metrics` on `metrics` when there is a listener for it. The same
/// `shutdown` stops both.
pub async fn serve_with_metrics(
    state: AppState,
    listener: tokio::net::TcpListener,
    metrics: Option<tokio::net::TcpListener>,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let Some(metrics) = metrics else {
        return serve(state, listener, shutdown).await;
    };
    let (stop, mut stopped) = tokio::sync::watch::channel(());
    let server = axum::serve(metrics, crate::metrics::router(state.clone()))
        .with_graceful_shutdown(async move {
            // Fires on the signal, and also if the API server ends without one.
            let _ = stopped.changed().await;
        });
    let mut side = tokio::spawn(server.into_future());
    let result = serve(state, listener, async move {
        shutdown.await;
        let _ = stop.send(());
    })
    .await;
    // A scraper that stalls must not hold the stop of the relay.
    if tokio::time::timeout(Duration::from_secs(2), &mut side)
        .await
        .is_err()
    {
        side.abort();
    }
    result
}
