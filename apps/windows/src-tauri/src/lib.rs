mod account_auth;
mod actions;
mod add_contact;
mod cli_api;
mod cli_path;
mod cli_server;
mod clip_clears;
mod clipboard;
mod commands;
mod contact_view;
mod contacts;
mod core_api;
mod deeplink;
mod departure;
mod departure_host;
mod detect;
mod draft;
mod error;
mod events;
mod executable_names;
mod expiry;
// The in-memory stand-in of the demo mode: tests and debug builds only, never a release.
#[cfg(any(test, debug_assertions))]
mod fake_core;
mod files;
mod inactivity;
mod ingest;
mod limits;
mod model;
mod network_cost;
mod notify;
mod pairing;
mod paths;
mod placement;
mod popover;
mod qr;
mod queue;
mod real_core;
mod recipient;
mod relay_notices;
mod render;
mod request_notifier;
mod request_view;
mod secret;
mod sendto;
mod sent_offers;
mod session_watch;
mod settings;
mod shortcut;
mod state;
mod strings;
mod strong_auth;
mod tray;
mod unlock;
mod updater;
mod view;
mod wrapkey;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex};

use tauri::{DragDropEvent, Emitter, Manager, RunEvent, WindowEvent};

use crate::clip_clears::ClipboardClears;
use crate::core_api::TomiCore;
#[cfg(debug_assertions)]
use crate::fake_core::FakeCore;
use crate::paths::PathRegistry;
use crate::queue::SendQueue;
use crate::real_core::{RealCore, RealCoreConfig, DEFAULT_RELAY_URL};
use crate::settings::Settings;
use crate::state::AppState;

type SetupResult = Result<(), Box<dyn std::error::Error>>;

/// Acquires a mutex, recovering from poison (a panic elsewhere must not cascade).
pub(crate) fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// A task asked on the command line instead of starting the app: today, only the one of the
/// uninstaller (`cli_path.rs`). `None` when the app should start, else whether the task succeeded.
pub fn maintenance() -> Option<bool> {
    let asked = std::env::args_os().nth(1)? == cli_path::REMOVE_ARG;
    asked.then(cli_path::remove_for_uninstall)
}

/// Brings the PATH in line with the "Command line" setting (`cli_path.rs`). Blocking. A failure
/// leaves the PATH as it was; the settings then say that the command is not available.
pub(crate) fn sync_cli_path(app: &tauri::AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    if let Err(e) = cli_path::sync(|| state.settings().cli_enabled) {
        eprintln!("tomi: the PATH was not changed ({:?})", e.kind());
    }
}

pub fn run() {
    let app = tauri::Builder::default()
        // Must be first: a second launch (SendTo, tomi-share:// URL, autostart twice)
        // is forwarded here and the plugin relays URLs to the deep-link plugin.
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if args.len() <= 1 {
                popover::show_popover(app);
            } else {
                ingest::handle_args(app, args, true);
            }
        }))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        // Self-update: driven from Rust only (updater.rs); no capability gives the webview access to it.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--autostart"]),
        ))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _shortcut, event| {
                    if event.state() == tauri_plugin_global_shortcut::ShortcutState::Pressed {
                        popover::toggle_from_shortcut(app);
                    }
                })
                .build(),
        )
        .on_window_event(|window, event| {
            // Files dropped on a window: Rust sees them first-hand and records them, so
            // that `describe_files` / `send_draft` can tell them from a path the webview
            // merely claims.
            if let WindowEvent::DragDrop(DragDropEvent::Drop { paths, .. }) = event {
                if let Some(state) = window.app_handle().try_state::<AppState>() {
                    for p in paths {
                        state.paths.register_user_file(p);
                    }
                }
            }
            // The pairing screen lives in the full window: closing it leaves the screen, which
            // abandons a code on show or codes being compared (`pairing-v1.md` §11.2). The
            // code on it must not stay valid for a window that is gone.
            if matches!(event, WindowEvent::Destroyed) && window.label() == popover::HISTORY {
                if let Some(state) = window.app_handle().try_state::<AppState>() {
                    state.core.pairing_leave();
                }
            }
        })
        .setup(|app| setup(app))
        .invoke_handler(tauri::generate_handler![
            commands::list_items,
            commands::render_item,
            commands::render_markdown,
            commands::item_view,
            commands::read_code_file,
            commands::read_image,
            commands::copy_item,
            commands::copy_secret,
            commands::copy_hidden_selection,
            commands::reveal_secret,
            commands::pin_item,
            commands::unpin_item,
            commands::archive_item,
            commands::unarchive_item,
            commands::open_item,
            commands::open_link,
            commands::save_item,
            commands::reveal_in_folder,
            commands::delete_item,
            commands::delete_attachment,
            commands::attachment_removal_everywhere,
            commands::mark_read,
            commands::mark_seen,
            commands::mark_unread,
            commands::consume_revealed,
            commands::start_drag,
            commands::detect_content,
            commands::clipboard_sensitive,
            commands::expiry_rules,
            commands::describe_files,
            commands::pick_files,
            commands::stage_blob,
            commands::max_file_bytes,
            commands::discard_staged,
            commands::send_draft,
            commands::recipient_state,
            commands::recipient_picker,
            commands::send_to_contact,
            commands::cancel_job,
            commands::retry_job,
            commands::dismiss_job,
            commands::active_jobs,
            commands::take_prefill,
            commands::app_info,
            commands::take_relay_notices,
            commands::enter_demo,
            commands::leave_demo,
            commands::devices,
            commands::rename_device,
            commands::revoke_device,
            commands::departure_state,
            commands::departure_open_leave,
            commands::departure_confirm_leave,
            commands::departure_confirm_delete,
            commands::departure_open_erase,
            commands::departure_set_erase_checked,
            commands::departure_confirm_erase,
            commands::departure_dismiss,
            commands::departure_retry,
            commands::departure_cancel,
            commands::departure_cancel_running,
            commands::departure_poke,
            #[cfg(debug_assertions)]
            commands::demo_departure,
            commands::sync_now,
            commands::transfers,
            commands::send_history,
            commands::answer_history,
            commands::cancel_transfer,
            commands::defer_transfers_on_metered,
            commands::set_defer_transfers_on_metered,
            commands::allow_transfer_on_metered,
            commands::diagnostic_report,
            commands::save_diagnostic_report,
            commands::pairing_options,
            commands::pairing_state,
            commands::pairing_create_space,
            commands::pairing_invite,
            commands::pairing_join,
            commands::pairing_confirm,
            commands::pairing_cancel,
            commands::pairing_leave,
            commands::pairing_dismiss,
            commands::pairing_complete_word,
            commands::pairing_check_code,
            commands::pairing_suggest_words,
            commands::pairing_read_input,
            commands::contacts_available,
            commands::contacts_add_open,
            commands::contacts_add_state,
            commands::contacts_add_select_mode,
            commands::contacts_add_continue,
            commands::contacts_add_save_name,
            commands::contacts_add_live_call,
            commands::contacts_add_show_code,
            commands::contacts_add_enter_code,
            commands::contacts_add_submit_code,
            commands::contacts_add_confirm,
            commands::contacts_add_different,
            commands::contacts_add_back,
            commands::contacts_add_retry,
            commands::contacts_add_close,
            commands::contacts_list_view,
            commands::contacts_sheet,
            commands::contacts_safety_code,
            commands::contacts_list,
            commands::contacts_recent,
            commands::contacts_get,
            commands::contacts_pending_count,
            commands::contacts_requests_view,
            commands::contacts_requests_seen,
            commands::contacts_request_accept,
            commands::contacts_request_refuse,
            commands::contacts_request_block,
            commands::contacts_request_dismiss,
            commands::contacts_outgoing_offers,
            commands::contacts_presented_name,
            commands::contacts_set_presented_name,
            commands::contacts_start_invite,
            commands::contacts_join,
            commands::contacts_exchange_view,
            commands::contacts_exchange_await_peer,
            commands::contacts_exchange_confirm,
            commands::contacts_exchange_await_done,
            commands::contacts_exchange_cancel,
            commands::contacts_rename,
            commands::contacts_set_favourite,
            commands::contacts_refresh_all,
            commands::contacts_refresh_devices,
            commands::contacts_remove,
            commands::contacts_block,
            commands::contacts_unblock,
            commands::contacts_send_item,
            commands::contacts_sent_view,
            commands::contacts_withdraw_offer,
            commands::contacts_dismiss_offer,
            commands::contacts_sync_inbox,
            commands::contacts_item_provenance,
            commands::take_pair_link,
            commands::take_setup_link,
            commands::set_shortcut,
            commands::set_notifications,
            commands::set_autostart,
            commands::set_render_mode,
            commands::choose_download_dir,
            commands::complete_onboarding,
            commands::set_pinned,
            commands::hide_popover,
            commands::open_window,
            commands::quit_app,
            commands::update_state,
            commands::update_check_now,
            commands::update_install,
            commands::update_dismiss,
            commands::set_update_check,
            commands::update_prompt_answer,
            commands::set_cli_enabled,
            #[cfg(debug_assertions)]
            commands::demo_receive,
        ])
        .build(tauri::generate_context!())
        .expect("error while building the Tomi application");

    app.run(|app, event| match event {
        // Closing the history window must not quit: Tomi lives in the tray.
        RunEvent::ExitRequested { api, code, .. } => {
            if code.is_none() {
                api.prevent_exit();
            }
        }
        RunEvent::Exit => shutdown(app),
        _ => {}
    });
}

/// What leaving the app does, whether the person quits or an update restarts it (the updater
/// calls this just before it hands over to the installer, which exits the process without
/// Tauri's exit event).
///
/// Quitting within 30 s of copying a secret: nobody would wipe it afterwards. The decrypted
/// copies of attachments do not outlive the session either. Safe to run twice.
pub(crate) fn shutdown(app: &tauri::AppHandle) {
    // The command-line pipe first: nothing may be queued while the core is shutting down.
    if let Some(server) = app.try_state::<cli_server::CliServer>() {
        server.stop();
    }
    if let Some(state) = app.try_state::<AppState>() {
        if let Some(pending) = state.clip_clears.take_any() {
            actions::wipe(&pending);
        }
        state.core.shutdown();
    }
    // Staged copies of pasted/dropped files are plaintext: do not leave them on
    // disk between sessions. They are also wiped at the next start, but a job that
    // failed keeps its files until then, so clear them here too.
    if let Ok(dir) = app.path().app_local_data_dir() {
        let _ = std::fs::remove_dir_all(dir.join("staging"));
    }
}

fn setup(app: &mut tauri::App) -> SetupResult {
    use tauri_plugin_deep_link::DeepLinkExt;

    let handle = app.handle().clone();
    // The popover is described in `tauri.conf.json` and made here (`"create": false`), because
    // what it does with a link clicked in a preview can only be said in code.
    tauri::WebviewWindowBuilder::from_config(&handle, &app.config().app.windows[0])?
        .on_new_window(popover::external_links(handle.clone()))
        .build()?;
    let config_dir = app.path().app_config_dir()?;
    let data_dir = app.path().app_local_data_dir()?;

    let settings_path = config_dir.join("settings.json");
    let settings = Settings::load(&settings_path);

    // Staged files belong to jobs that only lived in memory: start clean.
    let staging_dir = data_dir.join("staging");
    let _ = std::fs::remove_dir_all(&staging_dir);
    std::fs::create_dir_all(&staging_dir)?;
    let paths = Arc::new(PathRegistry::new(&staging_dir));

    // A secret copied by a run that crashed is still on the clipboard (nothing wiped it): empty
    // it now, only if it still carries Tomi's secret marker (never reading the content).
    std::thread::spawn(|| {
        let _ = clipboard::clear_leftover_secret();
    });

    // The real core, unless this is a debug build started with `TOMI_DEMO=1`: the in-memory
    // stand-in, nothing is encrypted, stored or sent. A release build does not compile the
    // stand-in; its way into a demo is the real core's demo space, entered from the pairing
    // screen (`commands::enter_demo`).
    #[cfg(debug_assertions)]
    let (core, fake): (Arc<dyn TomiCore>, Option<Arc<FakeCore>>) =
        if std::env::var_os("TOMI_DEMO").is_some() {
            let fake = Arc::new(FakeCore::new(data_dir.join("fake-core")));
            for kind in ["link", "text", "markdown", "secret"] {
                if let Ok(item) = commands::demo_item(fake.other_device(), kind) {
                    fake.inject_incoming(item);
                }
            }
            (fake.clone(), Some(fake))
        } else {
            (open_real_core(app, &data_dir), None)
        };
    #[cfg(not(debug_assertions))]
    let core: Arc<dyn TomiCore> = open_real_core(app, &data_dir);
    let rx = core.subscribe();

    // The core cannot know whether the connection is metered: tell it now (before the first sync)
    // and at every change, so that a history transfer can wait for another one when the setting
    // asks for it. Back to "not metered", the transfers that waited are advanced at once; the first
    // answer is not a change (the start-up syncs anyway).
    {
        let core = core.clone();
        let was_metered = std::sync::atomic::AtomicBool::new(false);
        network_cost::start(move |metered| {
            core.set_network_metered(metered);
            if was_metered.swap(metered, std::sync::atomic::Ordering::SeqCst) && !metered {
                let core = core.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = core.sync().await;
                });
            }
        });
    }

    // The departure screens: the rules that protect an irreversible action (Windows Hello,
    // the 2 s anti-tap, the back-off) live in Rust, the webview only draws them.
    let auth = strong_auth::system();
    let departure = departure::LeaveFlow::new(
        core.clone(),
        auth.clone(),
        Arc::new(departure_host::TauriHost::new(handle.clone())),
        Arc::new(model::now_ms),
        Arc::new(|task| {
            tauri::async_runtime::spawn(task);
        }),
        Arc::new(departure::random_jitter),
    );

    let startup_core = core.clone();
    let queue = SendQueue::new(
        core.clone(),
        Arc::new(events::TauriSink {
            app: handle.clone(),
        }),
        queue::SEND_DELAY,
        paths.clone(),
    );

    // "Add a contact": its course lives in Rust. The window is told, without a payload, that it moved
    // (to the big window only: what it shows are codes), and asks for the view.
    let contact_flow = add_contact::ContactFlow::new(
        Arc::new(add_contact::CoreContacts(core.clone())),
        tauri::async_runtime::handle().inner().clone(),
    );
    {
        let mut moved = contact_flow.subscribe();
        let h = handle.clone();
        tauri::async_runtime::spawn(async move {
            while moved.changed().await.is_ok() {
                let _ = h.emit_to(popover::HISTORY, "contacts-add-changed", ());
            }
        });
    }

    app.manage(AppState {
        core,
        contact_flow,
        secret_gate: unlock::SecretGate::new(auth.clone()),
        auth,
        departure: departure.clone(),
        #[cfg(debug_assertions)]
        fake,
        queue,
        settings: Mutex::new(settings.clone()),
        settings_path,
        paths,
        clip_clears: Arc::new(ClipboardClears::default()),
        seen_offers: Mutex::new(HashSet::new()),
        known_devices: Mutex::new(None),
        request_notifier: Mutex::new(request_notifier::RequestNotifierState::default()),
        pending_prefill: Mutex::new(None),
        pending_pair: Mutex::new(None),
        pending_setup: Mutex::new(None),
        relay_notices: relay_notices::RelayNotices::default(),
        pinned: AtomicBool::new(false),
        suppress_blur: AtomicUsize::new(0),
        hidden_by_blur_at: Mutex::new(None),
        tray_anchor: Mutex::new(None),
    });

    tray::build(&handle)?;

    // Self-update: a check shortly after start and then daily, a download in the background, an
    // install only on a click (updater.rs).
    app.manage(updater::UpdaterState::new());
    tauri::async_runtime::spawn(updater::run(handle.clone()));

    // The pipe of the `tomi` command-line tool: opened only if the person turned it on (off by
    // default), closed at shutdown and when they turn it off (cli_server.rs).
    app.manage(cli_server::CliServer::new());
    if settings.cli_enabled {
        let h = handle.clone();
        tauri::async_runtime::spawn(async move {
            h.state::<cli_server::CliServer>().start(&h).await;
        });
    }
    // The PATH follows the setting at every start: an update from a version that did not ship
    // `tomi`, or a new install over an old one, makes the command available by itself.
    {
        let h = handle.clone();
        std::thread::spawn(move || sync_cli_path(&h));
    }

    // The Windows Hello window of hidden content does not survive a lock, a disconnect or a sleep,
    // and what a webview already shows of it (a revealed secret, a typed one) is masked at once:
    // closing the gate alone would leave it on screen for the rest of its 15 s.
    {
        let h = handle.clone();
        session_watch::start(move || {
            if let Some(state) = h.try_state::<AppState>() {
                state.secret_gate.close();
                // A code on screen, or a comparison, does not survive a lock: the exchange is
                // closed at the relay and the codes are dropped.
                state.contact_flow.abort();
            }
            let _ = h.emit(session_watch::HIDE_EVENT, ());
        });
    }

    // Popover: hide on focus loss (unless pinned).
    if let Some(w) = app.get_webview_window(popover::POPOVER) {
        let h = handle.clone();
        w.on_window_event(move |e| match e {
            WindowEvent::Focused(false) => popover::on_popover_blur(&h),
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                popover::hide_popover(&h);
            }
            _ => {}
        });
    }

    // Global shortcut. A conflict is not fatal: the user changes it in the settings.
    if let Err(e) = shortcut::rebind(&handle, None, &settings.shortcut) {
        eprintln!("tomi: global shortcut not registered ({})", e.code);
        let _ = shortcut::rebind(&handle, None, shortcut::DEFAULT_SHORTCUT);
    }

    // Deep links and command-line arguments of this very first launch.
    {
        let h = handle.clone();
        app.deep_link().on_open_url(move |event| {
            for url in event.urls() {
                ingest::handle_deeplink_url(&h, url.as_str());
            }
        });
        if let Ok(Some(urls)) = app.deep_link().get_current() {
            for url in urls {
                ingest::handle_deeplink_url(&handle, url.as_str());
            }
        }
        ingest::handle_args(&handle, std::env::args().collect(), true);
    }

    // System integration that must not touch a developer's machine in debug builds.
    if !cfg!(debug_assertions) {
        system_integration(&handle);
    }

    if !settings.onboarding_done {
        popover::open_history(&handle, Some("onboarding"));
    }

    // A departure that was waiting when the app last stopped is settled first (7.9.4, before
    // anything else uses the core: the settling of an interrupted pairing, `resume_pairing`, waits
    // for it); the back-off goes on from there if only the network or the server is missing.
    // Then, if a previous run erased the core and died before the app's own
    // cleanup ended (this PC is no longer paired, yet the persistent `belonged_to_space` proof
    // is still set), the cleanup is done now: it is idempotent (plan A6). A PC that was never
    // paired is left alone, and a pairing link that opened the app is never touched.
    let startup = handle.clone();
    tauri::async_runtime::spawn(async move {
        departure.resume_at_startup().await;
        startup_core.resume_pairing();
        let state = startup.state::<AppState>();
        departure_host::remember_membership(&state);
        if departure_host::needs_startup_cleanup(&state) {
            departure_host::finish_erasure(&startup, departure_host::Cleanup::AtStartup).await;
        }
    });
    tauri::async_runtime::spawn(events::run(handle.clone(), rx));
    tauri::async_runtime::spawn(events::purge_loop(handle.clone()));
    tauri::async_runtime::spawn(events::plaintext_janitor(handle.clone()));
    tauri::async_runtime::spawn(tray::watch_look(handle.clone()));
    let h = handle.clone();
    tauri::async_runtime::spawn(async move { actions::refresh_badge(&h).await });
    Ok(())
}

/// Opens the real core and starts its background work (change stream, doorbell, housekeeping),
/// which lives on Tauri's async runtime. The settling of an interrupted pairing is NOT started
/// here: it waits for the pending departure (`setup`, `TomiCore::resume_pairing`).
fn open_real_core(app: &tauri::App, data_dir: &std::path::Path) -> Arc<dyn TomiCore> {
    let real = RealCore::open(&RealCoreConfig {
        data_dir: data_dir.to_path_buf(),
        relay_url: relay_url(),
        app_version: app.package_info().version.to_string(),
    });
    real.start();
    real
}

/// The relay of a PC that has none yet: the default compiled into the build
/// (`TOMI_DEFAULT_RELAY_URL` at build time, the installer of the owner), else none. A release
/// build without it asks for the relay (link, QR code, creation link or the "Relais" field). A
/// debug build may point `TOMI_RELAY_URL` at a local one. A PC that belongs to a space keeps the
/// relay of its space, whatever this says.
fn relay_url() -> Option<String> {
    if cfg!(debug_assertions) {
        if let Ok(url) = std::env::var("TOMI_RELAY_URL") {
            return Some(url).filter(|u| !u.trim().is_empty());
        }
    }
    DEFAULT_RELAY_URL
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .map(str::to_owned)
}

/// Autostart (on by default, once) and the "Envoyer vers" shortcut.
fn system_integration(app: &tauri::AppHandle) {
    use tauri_plugin_autostart::ManagerExt;
    let state = app.state::<AppState>();

    let snapshot = state.settings_snapshot();
    if !snapshot.autostart_initialised {
        if snapshot.autostart {
            let _ = app.autolaunch().enable();
        }
        let _ = state.update_settings(|s| s.autostart_initialised = true);
    }

    if let (Ok(exe), Some(dir)) = (std::env::current_exe(), sendto::sendto_dir()) {
        let exe_str = exe.to_string_lossy().into_owned();
        // Written on first launch, when the app moved, or when the executable is a new file
        // (update, reinstall after an uninstall which removed the shortcut): NOT at every launch,
        // so that someone who deleted « Envoyer vers › Tomi » on purpose does not get it back.
        let stamp = sendto::exe_stamp(&exe);
        let remember = match sendto::decide(
            snapshot.sendto_exe.as_deref(),
            snapshot.sendto_stamp,
            &exe_str,
            stamp,
        ) {
            sendto::Action::Nothing => false,
            sendto::Action::Remember => true,
            sendto::Action::Write => sendto::write_shortcut(&exe, &dir).is_ok(),
        };
        if remember {
            let _ = state.update_settings(|s| {
                s.sendto_exe = Some(exe_str);
                s.sendto_stamp = stamp;
            });
        }
    }
}
