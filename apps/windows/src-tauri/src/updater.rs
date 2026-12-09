//! Self-update of the Windows app, from the GitHub release marked "Latest".
//!
//! Policy (decided by the owner): the app *notifies*, the person *confirms*; nothing is ever installed
//! silently. A check runs a little after start-up and then about once a day (unless the person turned it
//! off), or when "Check now" is pressed. A newer version is downloaded in the background and verified
//! against the minisign public key compiled into `tauri.conf.json`; only a click on "Install and restart"
//! launches the installer. Every failure is quiet: the state goes back to idle and the next check tries
//! again, no toast, no log line with the version, the URL or the response.
//!
//! Everything is driven from Rust. The webview only reads the state (`update_state`), listens to
//! `update-changed` and sends four commands; the updater plugin itself has no permission in
//! `capabilities/default.json`, so the page cannot check, download or install on its own.
//!
//! The pure part (the state machine, the version rule, the "is this build configured" rule) is tested
//! without network. The manifest it reads is `latest-windows.json`, built by CI next to the installer
//! (`docs/updates.md`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use semver::Version;
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{RemoteRelease, Update, UpdaterExt};

use crate::core_api::SpaceState;
use crate::error::{AppError, AppResult};
use crate::queue::JobState;
use crate::state::AppState;

/// The first check waits for the start-up work (and a PC that was just switched on) to settle.
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(45);
/// Between two automatic checks.
const CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// How often the loop looks at whether a check is due (the setting may have just been turned on).
const LOOP_TICK: Duration = Duration::from_secs(30 * 60);
/// The manifest is a few hundred bytes.
const CHECK_TIMEOUT: Duration = Duration::from_secs(20);
/// The installer (tens of MB) over a slow line.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// What `plugins.updater.pubkey` holds in a build that has no update key (a fork, a development
/// checkout). Such a build reports "updates not available" and never touches the network.
pub const PLACEHOLDER_PUBKEY: &str = "TOMI-UPDATER-PUBKEY-NOT-CONFIGURED";

/// The event the windows listen to; its payload is an [`UpdateView`].
pub const CHANGED_EVENT: &str = "update-changed";

// ---------------------------------------------------------------------------------------------
// Pure rules
// ---------------------------------------------------------------------------------------------

/// Whether the manifest's version is an update for `current`: strictly newer, in semver order. A
/// suffix counts: `0.2.0-beta.1 < 0.2.0-beta.2 < 0.2.0`, so a beta is offered the next beta and then
/// the final release, and a final release is never offered a beta of the same numbers. (The
/// manifest is published with the release that GitHub marks "Latest", which a development build
/// never is.) Same as the plugin's own comparator, kept here to be named and tested.
pub fn is_update(current: &Version, remote: &Version) -> bool {
    remote > current
}

/// Whether the `plugins.updater` section of `tauri.conf.json` is usable: a public key that is not
/// the placeholder, and at least one `https` endpoint.
pub fn is_configured(section: Option<&Value>) -> bool {
    let Some(section) = section else {
        return false;
    };
    let key = section
        .get("pubkey")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let https_endpoint = section
        .get("endpoints")
        .and_then(Value::as_array)
        .is_some_and(|list| {
            !list.is_empty()
                && list
                    .iter()
                    .all(|e| e.as_str().is_some_and(|u| u.starts_with("https://")))
        });
    !key.is_empty() && key != PLACEHOLDER_PUBKEY && https_endpoint
}

/// Where the updater is, as the webview sees it. `Available` is the instant between "a newer
/// version exists" and "its download started".
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "phase", rename_all = "camelCase")]
pub enum Phase {
    Idle,
    Checking,
    #[serde(rename_all = "camelCase")]
    Available {
        version: String,
    },
    #[serde(rename_all = "camelCase")]
    Downloading {
        version: String,
        /// 0 to 100, `None` while the size is not known.
        percent: Option<u8>,
    },
    #[serde(rename_all = "camelCase")]
    Ready {
        version: String,
    },
    /// The installer was handed over; the app is about to exit.
    #[serde(rename_all = "camelCase")]
    Installing {
        version: String,
    },
}

/// How the last finished check ended (for the line in the settings).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LastCheck {
    Never,
    /// The endpoint answered (nothing newer, or a newer version that is being handled).
    UpToDate,
    Failed,
}

/// The state machine. Every transition is guarded: a call in the wrong phase changes nothing and
/// says so, so two overlapping triggers (the daily check and a click) cannot start two downloads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    phase: Phase,
    last: LastCheck,
    /// "Plus tard": the banner of this version stays away until the next start.
    dismissed: Option<String>,
}

impl Default for Machine {
    fn default() -> Self {
        Self {
            phase: Phase::Idle,
            last: LastCheck::Never,
            dismissed: None,
        }
    }
}

impl Machine {
    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    pub fn last(&self) -> LastCheck {
        self.last
    }

    /// Idle → Checking. Refused while anything else is going on, or once an update is ready.
    pub fn start_check(&mut self) -> bool {
        if self.phase == Phase::Idle {
            self.phase = Phase::Checking;
            true
        } else {
            false
        }
    }

    /// Checking → Idle, nothing newer.
    pub fn up_to_date(&mut self) {
        if self.phase == Phase::Checking {
            self.phase = Phase::Idle;
            self.last = LastCheck::UpToDate;
        }
    }

    /// Checking → Idle, the check failed (network, signature, malformed manifest): quiet.
    pub fn check_failed(&mut self) {
        if self.phase == Phase::Checking {
            self.phase = Phase::Idle;
            self.last = LastCheck::Failed;
        }
    }

    /// Checking → Available.
    pub fn found(&mut self, version: &str) -> bool {
        if self.phase == Phase::Checking {
            self.phase = Phase::Available {
                version: version.to_owned(),
            };
            // The endpoint answered: an earlier failure is behind us.
            self.last = LastCheck::UpToDate;
            true
        } else {
            false
        }
    }

    /// Available → Downloading.
    pub fn start_download(&mut self) -> bool {
        if let Phase::Available { version } = &self.phase {
            self.phase = Phase::Downloading {
                version: version.clone(),
                percent: None,
            };
            true
        } else {
            false
        }
    }

    /// Progress of the download; never goes backwards. Returns whether the value changed.
    pub fn progress(&mut self, percent: u8) -> bool {
        let percent = percent.min(100);
        if let Phase::Downloading {
            percent: current, ..
        } = &mut self.phase
        {
            if current.is_none_or(|c| percent > c) {
                *current = Some(percent);
                return true;
            }
        }
        false
    }

    /// Downloading → Ready (the plugin has verified the signature by then).
    pub fn downloaded(&mut self) -> bool {
        if let Phase::Downloading { version, .. } = &self.phase {
            self.phase = Phase::Ready {
                version: version.clone(),
            };
            true
        } else {
            false
        }
    }

    /// Downloading → Idle: quiet, the next check starts over.
    pub fn download_failed(&mut self) {
        if matches!(self.phase, Phase::Downloading { .. }) {
            self.phase = Phase::Idle;
            self.last = LastCheck::Failed;
        }
    }

    /// "Plus tard" on the banner of the ready version.
    pub fn dismiss(&mut self) {
        if let Phase::Ready { version } = &self.phase {
            self.dismissed = Some(version.clone());
        }
    }

    /// Ready → Installing. Only a ready update can be installed, and only once.
    pub fn begin_install(&mut self) -> Option<String> {
        if let Phase::Ready { version } = &self.phase {
            let version = version.clone();
            self.phase = Phase::Installing {
                version: version.clone(),
            };
            Some(version)
        } else {
            None
        }
    }

    /// Installing → Ready: the installer could not be launched, the app is still here.
    pub fn install_failed(&mut self) {
        if let Phase::Installing { version } = &self.phase {
            self.phase = Phase::Ready {
                version: version.clone(),
            };
        }
    }

    /// The banner is shown for a ready version the person did not put off.
    pub fn banner(&self) -> bool {
        matches!(&self.phase, Phase::Ready { version } if self.dismissed.as_ref() != Some(version))
    }
}

/// What decides whether the one-time "Keep Tomi up to date?" suggestion is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptInputs {
    /// This build has an update key and an endpoint.
    pub configured: bool,
    /// This PC is in a real space that works (paired, active), not the demo space.
    pub in_real_space: bool,
    /// The welcome screens are over.
    pub onboarded: bool,
    /// The automatic check is already on.
    pub enabled: bool,
    /// The suggestion was answered once.
    pub answered: bool,
    /// An update banner is on screen: that one comes first.
    pub update_banner: bool,
}

/// Calm and rare: only a configured build, only a person settled in a real space (never during the
/// welcome, the pairing or the demo), only while the check is off, only once (the answer is
/// remembered), and never on top of an update banner.
pub fn should_prompt(i: PromptInputs) -> bool {
    i.configured && i.in_real_space && i.onboarded && !i.enabled && !i.answered && !i.update_banner
}

/// What the windows get: the machine, the setting and whether this build can update at all.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateView {
    /// This build has an update key and an endpoint (forks and development checkouts do not).
    pub configured: bool,
    /// "Check for updates automatically".
    pub enabled: bool,
    #[serde(flatten)]
    pub phase: Phase,
    pub last_check: LastCheck,
    /// Show the banner (a ready update the person has not put off).
    pub banner: bool,
    /// Show the one-time suggestion to turn the automatic check on ([`should_prompt`]).
    pub prompt: bool,
}

// ---------------------------------------------------------------------------------------------
// Runtime
// ---------------------------------------------------------------------------------------------

/// A downloaded, verified installer, kept in memory until the person decides.
struct Pending {
    update: Update,
    bytes: Vec<u8>,
}

/// Managed by Tauri next to `AppState`.
pub struct UpdaterState {
    machine: Mutex<Machine>,
    pending: Mutex<Option<Pending>>,
    /// When the last automatic check started (in memory: a restart checks again after the delay).
    last_started: Mutex<Option<std::time::Instant>>,
    /// The "before exit" hook of the plugin ran: the core is shut down, so a failure after it must
    /// restart the app rather than leave it half closed.
    hook_ran: AtomicBool,
}

impl UpdaterState {
    pub fn new() -> Self {
        Self {
            machine: Mutex::new(Machine::default()),
            pending: Mutex::new(None),
            last_started: Mutex::new(None),
            hook_ran: AtomicBool::new(false),
        }
    }

    fn machine(&self) -> MutexGuard<'_, Machine> {
        self.machine.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn pending(&self) -> MutexGuard<'_, Option<Pending>> {
        self.pending.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl Default for UpdaterState {
    fn default() -> Self {
        Self::new()
    }
}

fn configured(app: &AppHandle) -> bool {
    is_configured(app.config().plugins.0.get("updater"))
}

pub fn view(app: &AppHandle) -> UpdateView {
    let state = app.state::<UpdaterState>();
    let machine = state.machine();
    let app_state = app.state::<AppState>();
    let (enabled, answered, onboarded) = {
        let s = app_state.settings();
        (s.update_check, s.update_prompt_answered, s.onboarding_done)
    };
    let status = app_state.core.status();
    let configured = configured(app);
    let banner = machine.banner();
    UpdateView {
        configured,
        enabled,
        phase: machine.phase().clone(),
        last_check: machine.last(),
        banner,
        prompt: should_prompt(PromptInputs {
            configured,
            in_real_space: status.paired
                && status.space == SpaceState::Active
                && status.unavailable.is_none()
                && !app_state.core.is_demo(),
            onboarded,
            enabled,
            answered,
            update_banner: banner,
        }),
    }
}

fn announce(app: &AppHandle) {
    let _ = app.emit(CHANGED_EVENT, view(app));
}

/// Start-up delay, then a check whenever one is due (once a day, only while the setting is on).
/// Does nothing in a debug build: a developer's machine does not update itself.
pub async fn run(app: AppHandle) {
    if cfg!(debug_assertions) {
        return;
    }
    tokio::time::sleep(FIRST_CHECK_DELAY).await;
    loop {
        let due = {
            let state = app.state::<UpdaterState>();
            let last = *state.last_started.lock().unwrap_or_else(|p| p.into_inner());
            last.is_none_or(|t| t.elapsed() >= CHECK_EVERY)
        };
        if due && app.state::<AppState>().settings().update_check {
            check(&app).await;
        }
        tokio::time::sleep(LOOP_TICK).await;
    }
}

/// One check, and the download of what it finds. Quiet on every failure.
pub async fn check(app: &AppHandle) {
    if !configured(app) {
        return;
    }
    let state = app.state::<UpdaterState>();
    if !state.machine().start_check() {
        return;
    }
    announce(app);

    match find(app).await {
        Ok(None) => state.machine().up_to_date(),
        Ok(Some(update)) => {
            let version = update.version.clone();
            state.machine().found(&version);
            announce(app);
            download(app, update).await;
        }
        Err(()) => state.machine().check_failed(),
    }
    // A failure (offline at start-up, GitHub unreachable) is retried at the next tick of the loop
    // rather than a day later; a check that worked counts for the day.
    if state.machine().last() != LastCheck::Failed {
        *state.last_started.lock().unwrap_or_else(|p| p.into_inner()) =
            Some(std::time::Instant::now());
    }
    announce(app);
}

/// Asks the endpoint. `Err(())` hides the cause on purpose (nothing about the request or the answer
/// is kept or logged).
async fn find(app: &AppHandle) -> Result<Option<Update>, ()> {
    let hook_app = app.clone();
    let updater = app
        .updater_builder()
        .version_comparator(|current, remote: RemoteRelease| is_update(&current, &remote.version))
        .timeout(CHECK_TIMEOUT)
        // Runs in the plugin just before it starts the installer and exits the process, which
        // bypasses Tauri's own exit event: do what a quit does (`crate::shutdown`).
        .on_before_exit(move || {
            hook_app
                .state::<UpdaterState>()
                .hook_ran
                .store(true, Ordering::SeqCst);
            crate::shutdown(&hook_app);
        })
        .build()
        .map_err(|_| ())?;
    updater.check().await.map_err(|_| ())
}

async fn download(app: &AppHandle, mut update: Update) {
    let state = app.state::<UpdaterState>();
    if !state.machine().start_download() {
        return;
    }
    announce(app);
    // The manifest request has a short timeout; the installer gets a long one.
    update.timeout = Some(DOWNLOAD_TIMEOUT);

    let progress_app = app.clone();
    let mut received: u64 = 0;
    let result = update
        .download(
            move |chunk, total| {
                received += chunk as u64;
                let Some(total) = total.filter(|t| *t > 0) else {
                    return;
                };
                let percent = (received.saturating_mul(100) / total).min(100) as u8;
                let changed = progress_app
                    .state::<UpdaterState>()
                    .machine()
                    .progress(percent);
                if changed {
                    announce(&progress_app);
                }
            },
            || {},
        )
        .await;
    match result {
        Ok(bytes) => {
            *state.pending() = Some(Pending { update, bytes });
            state.machine().downloaded();
        }
        Err(_) => state.machine().download_failed(),
    }
}

/// "Plus tard".
pub fn dismiss(app: &AppHandle) {
    app.state::<UpdaterState>().machine().dismiss();
    announce(app);
}

/// "Installer et redémarrer": the only way an update is ever installed. The plugin checks the
/// signature again, runs `crate::shutdown` (clipboard wipe, decrypted copies, core), starts the
/// installer and exits; the installer starts the new version when it is done.
pub async fn install(app: &AppHandle) -> AppResult<()> {
    let state = app.state::<UpdaterState>();
    // Not while something is on its way out: the restart would cut it. The person tries again in
    // a moment, nothing is lost.
    let sending = app
        .state::<AppState>()
        .queue
        .active()
        .iter()
        .any(|j| matches!(j.state, JobState::Pending { .. } | JobState::Sending { .. }));
    if sending {
        return Err(AppError::new("error.update_busy"));
    }
    if state.machine().begin_install().is_none() {
        return Err(AppError::new("error.update_unavailable"));
    }
    let Some(pending) = state.pending().take() else {
        state.machine().install_failed();
        return Err(AppError::new("error.update_unavailable"));
    };
    announce(app);

    let handle = app.clone();
    let outcome = tauri::async_runtime::spawn_blocking(move || {
        let result = pending.update.install(&pending.bytes);
        (result, pending)
    })
    .await;

    // Only reached when the installer was NOT started (on Windows the plugin exits the process).
    let state = handle.state::<UpdaterState>();
    match outcome {
        Ok((Err(_), pending)) => {
            if state.hook_ran.load(Ordering::SeqCst) {
                // The core is already shut down: start the app again rather than keep half of it.
                handle.restart();
            }
            *state.pending() = Some(pending);
            state.machine().install_failed();
            announce(&handle);
            Err(AppError::new("error.update_install"))
        }
        // A panic in the plugin: same answer as a refusal.
        Err(_) => {
            state.machine().install_failed();
            announce(&handle);
            Err(AppError::new("error.update_install"))
        }
        Ok((Ok(()), _)) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn only_a_newer_version_is_an_update() {
        assert!(is_update(&v("0.1.0"), &v("0.1.1")));
        assert!(is_update(&v("0.9.9"), &v("0.10.0")));
        assert!(is_update(&v("0.1.0"), &v("1.0.0")));
        assert!(!is_update(&v("0.2.0"), &v("0.2.0")));
        assert!(!is_update(&v("0.2.0"), &v("0.1.9")));
        // numeric, not lexical
        assert!(!is_update(&v("0.10.0"), &v("0.9.0")));
        // a suffix is part of the order: beta to beta, beta to final, never back
        assert!(is_update(&v("0.1.0"), &v("0.2.0-beta.1")));
        assert!(is_update(&v("0.2.0-beta.1"), &v("0.2.0-beta.2")));
        assert!(is_update(&v("0.2.0-beta.9"), &v("0.2.0-beta.10")));
        assert!(is_update(&v("0.2.0-beta.2"), &v("0.2.0")));
        assert!(!is_update(&v("0.2.0"), &v("0.2.0-beta.3")));
        assert!(!is_update(&v("0.2.0-beta.2"), &v("0.2.0-beta.2")));
        assert!(!is_update(&v("0.2.0-beta.2"), &v("0.2.0-beta.1")));
    }

    #[test]
    fn a_build_is_configured_only_with_a_real_key_and_https_endpoints() {
        let ok = json!({"pubkey": "dW50cnVzdGVkIGNvbW1lbnQ6IGE=", "endpoints": ["https://example.org/latest.json"]});
        assert!(is_configured(Some(&ok)));
        assert!(!is_configured(None));
        assert!(!is_configured(Some(&json!({}))));
        let placeholder =
            json!({"pubkey": PLACEHOLDER_PUBKEY, "endpoints": ["https://example.org/x.json"]});
        assert!(!is_configured(Some(&placeholder)));
        let empty_key = json!({"pubkey": "  ", "endpoints": ["https://example.org/x.json"]});
        assert!(!is_configured(Some(&empty_key)));
        let no_endpoint = json!({"pubkey": "abc", "endpoints": []});
        assert!(!is_configured(Some(&no_endpoint)));
        let clear = json!({"pubkey": "abc", "endpoints": ["http://example.org/x.json"]});
        assert!(!is_configured(Some(&clear)));
        let mixed = json!({"pubkey": "abc", "endpoints": ["https://a.org/x", "http://b.org/x"]});
        assert!(!is_configured(Some(&mixed)));
    }

    #[test]
    fn the_happy_path_ends_at_the_install_and_only_there() {
        let mut m = Machine::default();
        assert!(m.start_check());
        assert_eq!(m.phase(), &Phase::Checking);
        assert!(m.found("0.2.0"));
        assert!(m.start_download());
        assert!(m.progress(10));
        assert!(m.downloaded());
        assert_eq!(
            m.phase(),
            &Phase::Ready {
                version: "0.2.0".into()
            }
        );
        assert!(m.banner());
        assert_eq!(m.begin_install().as_deref(), Some("0.2.0"));
        // a second click does nothing
        assert_eq!(m.begin_install(), None);
    }

    #[test]
    fn nothing_overlaps() {
        let mut m = Machine::default();
        assert!(m.start_check());
        assert!(!m.start_check(), "a check is already running");
        m.found("0.2.0");
        assert!(!m.start_check(), "an update is being handled");
        assert!(m.start_download());
        assert!(!m.start_download());
        assert!(!m.start_check());
        m.downloaded();
        assert!(!m.start_check(), "a ready update is not replaced");
    }

    #[test]
    fn nothing_is_installed_without_a_ready_update() {
        let mut m = Machine::default();
        assert_eq!(m.begin_install(), None);
        m.start_check();
        assert_eq!(m.begin_install(), None);
        m.found("0.2.0");
        assert_eq!(m.begin_install(), None);
        m.start_download();
        assert_eq!(m.begin_install(), None, "still downloading");
    }

    #[test]
    fn failures_are_quiet_and_retryable() {
        let mut m = Machine::default();
        m.start_check();
        m.check_failed();
        assert_eq!(m.phase(), &Phase::Idle);
        assert_eq!(m.last(), LastCheck::Failed);
        assert!(!m.banner());
        assert!(m.start_check());
        m.found("0.2.0");
        m.start_download();
        m.download_failed();
        assert_eq!(m.phase(), &Phase::Idle);
        assert!(m.start_check(), "the next check starts over");
        m.up_to_date();
        assert_eq!(m.last(), LastCheck::UpToDate);
        // a failure is forgotten once a later check reaches the endpoint, even if it finds an update
        m.start_check();
        m.check_failed();
        m.start_check();
        m.found("0.2.0");
        assert_eq!(m.last(), LastCheck::UpToDate);
    }

    #[test]
    fn transitions_out_of_their_phase_change_nothing() {
        let mut m = Machine::default();
        m.up_to_date();
        m.check_failed();
        m.download_failed();
        m.install_failed();
        assert!(!m.found("0.2.0"));
        assert!(!m.start_download());
        assert!(!m.downloaded());
        assert!(!m.progress(50));
        assert_eq!(m, Machine::default());
    }

    #[test]
    fn progress_never_goes_back_and_is_capped() {
        let mut m = Machine::default();
        m.start_check();
        m.found("0.2.0");
        m.start_download();
        assert!(m.progress(40));
        assert!(!m.progress(40));
        assert!(!m.progress(30));
        assert!(m.progress(250));
        assert_eq!(
            m.phase(),
            &Phase::Downloading {
                version: "0.2.0".into(),
                percent: Some(100)
            }
        );
    }

    #[test]
    fn later_hides_the_banner_of_that_version_only() {
        let mut m = Machine::default();
        m.dismiss();
        assert_eq!(m.dismissed, None, "nothing to put off yet");
        m.start_check();
        m.found("0.2.0");
        m.start_download();
        m.downloaded();
        assert!(m.banner());
        m.dismiss();
        assert!(!m.banner());
        // the install is still possible from the settings
        assert_eq!(m.begin_install().as_deref(), Some("0.2.0"));
    }

    #[test]
    fn a_failed_install_goes_back_to_ready() {
        let mut m = Machine::default();
        m.start_check();
        m.found("0.2.0");
        m.start_download();
        m.downloaded();
        m.begin_install();
        m.install_failed();
        assert_eq!(
            m.phase(),
            &Phase::Ready {
                version: "0.2.0".into()
            }
        );
        assert!(m.begin_install().is_some());
    }

    fn settled() -> PromptInputs {
        PromptInputs {
            configured: true,
            in_real_space: true,
            onboarded: true,
            enabled: false,
            answered: false,
            update_banner: false,
        }
    }

    #[test]
    fn the_suggestion_is_shown_to_a_settled_person() {
        assert!(should_prompt(settled()));
    }

    #[test]
    fn the_suggestion_waits_for_everything_to_be_in_place() {
        let cases = [
            (
                "a build without an update key has nothing to suggest",
                PromptInputs {
                    configured: false,
                    ..settled()
                },
            ),
            (
                "not paired, blocked, or in the demo",
                PromptInputs {
                    in_real_space: false,
                    ..settled()
                },
            ),
            (
                "not during the welcome",
                PromptInputs {
                    onboarded: false,
                    ..settled()
                },
            ),
            (
                "already on",
                PromptInputs {
                    enabled: true,
                    ..settled()
                },
            ),
            (
                "answered once, never again by itself",
                PromptInputs {
                    answered: true,
                    ..settled()
                },
            ),
            (
                "an update banner comes first",
                PromptInputs {
                    update_banner: true,
                    ..settled()
                },
            ),
        ];
        for (why, inputs) in cases {
            assert!(!should_prompt(inputs), "{why}");
        }
    }

    #[test]
    fn the_view_is_flat_for_the_webview() {
        let view = UpdateView {
            configured: true,
            enabled: true,
            phase: Phase::Downloading {
                version: "0.2.0".into(),
                percent: Some(12),
            },
            last_check: LastCheck::Never,
            banner: false,
            prompt: false,
        };
        assert_eq!(
            serde_json::to_value(view).unwrap(),
            json!({
                "configured": true,
                "enabled": true,
                "phase": "downloading",
                "version": "0.2.0",
                "percent": 12,
                "lastCheck": "never",
                "banner": false,
                "prompt": false
            })
        );
    }

    /// The manifest CI publishes (`docs/updates.md`) is read by the plugin as it is.
    #[test]
    fn the_manifest_of_a_release_is_understood() {
        let manifest = r#"{
          "version": "0.2.0",
          "notes": "https://github.com/tomi-share/tomi/releases/tag/v0.2.0",
          "pub_date": "2026-12-05T10:00:00Z",
          "platforms": {
            "windows-x86_64": {
              "signature": "c2lnbmF0dXJl",
              "url": "https://github.com/tomi-share/tomi/releases/download/v0.2.0/tomi-windows-0.2.0-setup.exe"
            }
          }
        }"#;
        let release: RemoteRelease = serde_json::from_str(manifest).unwrap();
        assert_eq!(release.version, v("0.2.0"));
        assert!(release
            .download_url("windows-x86_64")
            .unwrap()
            .as_str()
            .ends_with("tomi-windows-0.2.0-setup.exe"));
        assert!(release.download_url("darwin-aarch64").is_err());
    }

    /// `tauri.conf.json` keeps what the code relies on: the update never needs an administrator
    /// (current-user install, passive mode), and the key is either the placeholder or a minisign
    /// public key (what `tauri signer generate` prints, base64 of the two-line key file).
    #[test]
    fn the_configuration_in_tauri_conf_is_sound() {
        use base64::Engine;
        let conf: Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).expect("tauri.conf.json");
        let section = conf
            .pointer("/plugins/updater")
            .expect("plugins.updater is configured");
        let endpoints = section["endpoints"].as_array().expect("endpoints");
        assert_eq!(endpoints.len(), 1);
        let endpoint = endpoints[0].as_str().unwrap();
        assert!(
            endpoint.starts_with("https://github.com/")
                && endpoint.ends_with("/releases/latest/download/latest-windows.json"),
            "the endpoint is the manifest of the release marked Latest"
        );
        assert_eq!(section["windows"]["installMode"], "passive");
        assert_eq!(
            conf["bundle"]["windows"]["nsis"]["installMode"],
            "currentUser"
        );
        let key = section["pubkey"].as_str().expect("pubkey");
        if key != PLACEHOLDER_PUBKEY {
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(key)
                .expect("the public key is base64");
            let text = String::from_utf8(decoded).expect("the public key file is text");
            assert!(
                text.starts_with("untrusted comment: minisign public key"),
                "that is not a minisign public key"
            );
        }
    }
}
