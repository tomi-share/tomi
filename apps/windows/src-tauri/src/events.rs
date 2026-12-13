//! Reacts to the core's item stream: refreshes the unread dot and shows toasts.
//! Items arriving close together are grouped into one toast (no previews).

use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::broadcast::{
    error::{RecvError, TryRecvError},
    Receiver,
};

use crate::core_api::{CoreEvent, TomiCore};
use crate::model::{Item, TransferPhase};
use crate::queue::{JobSink, JobState, JobView};
use crate::relay_notices::{self, RelayNotices};
use crate::state::AppState;
use crate::{actions, notify, popover};

/// Items received within this window share one toast.
const BURST_WINDOW: Duration = Duration::from_millis(700);
/// Expired items vanish from the feed without waiting for the user to act.
const PURGE_EVERY: Duration = Duration::from_secs(60);
/// How often the janitor looks at whether the user is still around.
const JANITOR_EVERY: Duration = Duration::from_secs(15);
/// Nobody looked at Tomi for this long: the decrypted copies of attachments go. Long
/// enough for a program that was just asked to open one to have read it.
const PLAINTEXT_GRACE: Duration = Duration::from_secs(60);

/// Forwards queue changes to the windows and keeps the tray tooltip in sync.
pub struct TauriSink {
    pub app: AppHandle,
}

impl JobSink for TauriSink {
    fn job_changed(&self, job: &JobView) {
        let _ = self.app.emit("job-changed", job);
        // Progress ticks do not change the tooltip.
        let tick = matches!(job.state, JobState::Sending { sent_bytes, .. } if sent_bytes > 0);
        if !tick {
            let app = self.app.clone();
            tauri::async_runtime::spawn(async move { actions::refresh_badge(&app).await });
        }
    }
}

/// The toast of an item that is gone (deleted, expired) or archived goes too, on screen or in the
/// notification centre: it must not keep announcing it.
async fn toast_withdrawn(id: &str) {
    let id = id.to_string();
    let _ = actions::blocking(move || notify::remove(&id)).await;
}

/// An item is gone (tombstone from another device, deletion here, expiry): the clipboard
/// must not keep the value of a secret that no longer exists, nor its toast stay.
async fn item_removed(app: &AppHandle, id: &str) {
    toast_withdrawn(id).await;
    let pending = app.state::<AppState>().clip_clears.take_for_item(id);
    if let Some(pending) = pending {
        let _ = actions::blocking(move || actions::wipe(&pending)).await;
    }
}

/// An item changed: once archived it is "done with", and a toast still announcing it goes.
async fn item_updated(item: &Item) {
    if item.archived {
        toast_withdrawn(&item.id).await;
    }
}

/// The event channel lagged (more changes than the buffer held): some `ItemRemoved` were
/// dropped. Reconcile the pending clipboard clear against the current feed, so a secret
/// whose item vanished in the flood is still wiped.
async fn reconcile_after_lag(app: &AppHandle) {
    let state = app.state::<AppState>();
    let Ok(items) = state.core.list_items().await else {
        return;
    };
    let present: std::collections::HashSet<String> = items.into_iter().map(|i| i.id).collect();
    let pending = state
        .clip_clears
        .take_if_item_absent(|id| present.contains(id));
    if let Some(pending) = pending {
        let _ = actions::blocking(move || actions::wipe(&pending)).await;
    }
}

/// A new arrival worth a toast: received from another device, not part of a history
/// transfer (hundreds of old items are not news).
fn is_news(item: &Item) -> bool {
    !item.outgoing && !item.imported
}

/// Runs `notify::show` off the async worker threads (WinRT COM/UI calls may block).
async fn show_toast(
    content: notify::ToastContent,
    tag: Option<String>,
    on_action: impl Fn(Option<String>) + Send + 'static,
) {
    let _ = actions::blocking(move || notify::show(content, tag.as_deref(), on_action)).await;
}

#[derive(Default)]
struct EventBatch {
    news: Vec<Item>,
    space_changed: bool,
    pairing_changed: bool,
    departure_changed: bool,
    lagged: bool,
}

enum EventFlow {
    Continue,
    Closed,
}

async fn handle_event(
    app: &AppHandle,
    event: Result<CoreEvent, RecvError>,
    batch: &mut EventBatch,
) -> EventFlow {
    match event {
        Ok(CoreEvent::ItemAdded(item)) => {
            if is_news(&item) {
                batch.news.push(item);
            }
        }
        // A removal inside a burst cancels any pending toast for that item and wipes its clipboard.
        Ok(CoreEvent::ItemRemoved(id)) => {
            batch.news.retain(|i| i.id != id);
            item_removed(app, &id).await;
        }
        Ok(CoreEvent::ItemUpdated(item)) => item_updated(&item).await,
        Ok(CoreEvent::Changed) => batch.space_changed = true,
        Ok(CoreEvent::PairingChanged) => batch.pairing_changed = true,
        Ok(CoreEvent::DepartureChanged) => batch.departure_changed = true,
        // Dropped events may include an `ItemRemoved`: reconcile the clipboard clear. A
        // pairing screen that missed its change reads the pairing again.
        Err(RecvError::Lagged(_)) => {
            batch.lagged = true;
            batch.pairing_changed = true;
            batch.departure_changed = true;
        }
        Err(RecvError::Closed) => return EventFlow::Closed,
    }
    EventFlow::Continue
}

pub async fn run(app: AppHandle, mut rx: Receiver<CoreEvent>) {
    remember_devices(&app).await;
    loop {
        let first = rx.recv().await;
        let mut batch = EventBatch::default();
        if matches!(
            handle_event(&app, first, &mut batch).await,
            EventFlow::Closed
        ) {
            return;
        }
        // Coalesce consecutive already-queued events so one bridge pass becomes one refresh.
        loop {
            match rx.try_recv() {
                Ok(ev) => {
                    if matches!(
                        handle_event(&app, Ok(ev), &mut batch).await,
                        EventFlow::Closed
                    ) {
                        return;
                    }
                }
                Err(TryRecvError::Lagged(n)) => {
                    let _ = handle_event(&app, Err(RecvError::Lagged(n)), &mut batch).await;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Closed) => return,
            }
        }
        if !batch.news.is_empty()
            && matches!(
                collect_burst(&app, &mut rx, &mut batch).await,
                EventFlow::Closed
            )
        {
            return;
        }
        if batch.pairing_changed {
            pairing_changed(&app);
        }
        if batch.departure_changed {
            departure_changed(&app);
        }
        if batch.lagged {
            reconcile_after_lag(&app).await;
        }
        if batch.space_changed {
            space_changed(&app).await;
        }
        actions::refresh_badge(&app).await;
        if !batch.news.is_empty() {
            toast(&app, batch.news).await;
        }
    }
}

async fn collect_burst(
    app: &AppHandle,
    rx: &mut Receiver<CoreEvent>,
    batch: &mut EventBatch,
) -> EventFlow {
    while let Ok(next) = tokio::time::timeout(BURST_WINDOW, rx.recv()).await {
        if matches!(handle_event(app, next, batch).await, EventFlow::Closed) {
            return EventFlow::Closed;
        }
    }
    EventFlow::Continue
}

/// The pairing screen has something new: the windows read the pairing again. The view itself
/// is not in the event (it holds the code and the verification code): the window asks for it.
fn pairing_changed(app: &AppHandle) {
    // A PC that was just provisioned (joined, or created the space) remembers that it belongs to
    // a space: the proof the start-up cleanup of a departure that died half-way relies on.
    crate::departure_host::remember_membership(&app.state::<AppState>());
    let _ = app.emit("pairing-changed", ());
}

/// The departure marker appeared (or went) outside the departure flow's own calls: the banner
/// reads the departure again.
fn departure_changed(app: &AppHandle) {
    let _ = app.emit("departure-changed", ());
}

/// The devices, a history transfer or the state of the space changed: the windows refetch
/// them, and a history offered by another device is announced once.
async fn space_changed(app: &AppHandle) {
    let _ = app.emit("space-changed", ());
    let state = app.state::<AppState>();
    // The contacts, the requests received and the offers sent travel with the state of the space
    // (a sync reads the inbox, an acceptance or a rename here ends in a change): the windows that
    // show them read them again. Nothing to tell when the relay offers none.
    if state.core.contacts().available() {
        let _ = app.emit("contacts-changed", ());
    }
    follow_requests(app, &state).await;
    announce_new_devices(app, state.core.as_ref()).await;
    ring_for_relay_revocations(app, state.core.as_ref());
    if !may_notify(state.core.as_ref()) {
        return;
    }
    let Ok(transfers) = state.core.transfers().await else {
        return;
    };
    let fresh: Vec<_> = {
        let mut seen = crate::lock(&state.seen_offers);
        transfers
            .iter()
            .filter(|t| t.phase == TransferPhase::Offered)
            .filter(|t| seen.insert(t.id.clone()))
            .map(|t| t.peer.name.clone())
            .collect()
    };
    for peer in fresh {
        let handle = app.clone();
        show_toast(notify::offer_toast(&peer), None, move |_| {
            popover::open_history(&handle, Some("devices"));
        })
        .await;
    }
}

/// A sync may have brought a request (a contact offers files): one generic toast, taken down when none waits
/// for an answer any more. The decision is `request_notifier.rs` (the Android `RequestNotifier`); this is
/// where it is shown: the same pattern as the other toasts (a fixed tag so that it is replaced and can be
/// taken back, the person's switch for notifications, nothing for a PC that is in no space, nothing in the
/// demo, nothing while the person is looking at Tomi).
async fn follow_requests(app: &AppHandle, state: &AppState) {
    let contacts = state.core.contacts();
    let available = contacts.available();
    let requests = if available {
        // A look that failed is no look at all: what the last one saw stays.
        let Ok(list) = contacts.requests().await else {
            return;
        };
        list
    } else {
        Vec::new()
    };
    let notice = crate::lock(&state.request_notifier).observe(available, &requests);
    // Never kept longer than something waits for an answer.
    if notice.take_down {
        let _ = actions::blocking(|| notify::remove(notify::REQUESTS_TAG)).await;
    }
    if notice.announce {
        announce_request(app).await;
    }
}

async fn announce_request(app: &AppHandle) {
    let state = app.state::<AppState>();
    if !may_notify(state.core.as_ref()) || state.core.is_demo() || !state.settings().notifications {
        return;
    }
    // The person is looking at Tomi: the banner and the screen say it better.
    if popover::is_user_active(app) {
        return;
    }
    let handle = app.clone();
    // One fixed toast for all the requests, replaced by the next. A click opens the Requests screen through
    // the internal route of the window (never read from a link); no button: the answer is given there.
    show_toast(
        notify::request_toast(),
        Some(notify::REQUESTS_TAG.to_string()),
        move |_| {
            popover::open_history(&handle, Some("requests"));
        },
    )
    .await;
}

/// A change of the space may have brought a device the relay removed on its own authority: the
/// webviews are told to look, and only one that is visible does (`take_relay_notices`). Nothing is
/// taken from the core here: the core hands each notice over once and keeps it until then, so a
/// notice that no window shows (all hidden in the tray) is not lost when the process stops.
/// Nothing in the demo space nor on a PC that has no space.
fn ring_for_relay_revocations(app: &AppHandle, core: &dyn TomiCore) {
    if may_notify(core) && !core.is_demo() {
        let _ = app.emit("relay-revocations", ());
    }
}

/// What a visible window is told about devices the relay removed on its own authority: takes
/// from the core (which clears its list) and hands over what is pending, once. Only called by a
/// webview that is visible, so the core keeps the notice until somebody can read it. Nothing in
/// the demo space nor on a PC that has no space; a failed read leaves the core's list as it was,
/// so the next look tries again.
pub fn relay_notices_for_a_visible_window(
    core: &dyn TomiCore,
    notices: &RelayNotices,
) -> Vec<crate::core_api::RelayRevocation> {
    if may_notify(core) && !core.is_demo() {
        let _ = relay_notices::collect(core, notices);
    }
    notices.take()
}

/// The devices of the space as last seen, to tell a newcomer from a device that was already
/// there. `None` until a first look: that first look only records (a PC that has just joined
/// finds the whole space "new"). Lost with the process: a device that joined while Tomi was
/// closed is not announced.
static KNOWN_DEVICES: std::sync::Mutex<Option<std::collections::HashSet<String>>> =
    std::sync::Mutex::new(None);

/// Names of the other devices that are not in `known`, which is then brought up to date. The
/// first call (`known` is `None`) only records.
fn arrivals(
    known: &mut Option<std::collections::HashSet<String>>,
    devices: &[crate::model::Device],
) -> Vec<String> {
    // Only a device whose certificate the space accepted counts: the relay alone can list one
    // that nobody added, and a toast about it would be a false alarm. It is announced if it
    // becomes verified later.
    let verified = || {
        devices
            .iter()
            .filter(|d| d.state == crate::model::DeviceState::Verified)
    };
    let mut ids: std::collections::HashSet<String> = verified().map(|d| d.id.clone()).collect();
    // A device already known that is listed unverified for a moment (the relay can send a
    // certificate that proves nothing) stays known: it does not come back as a newcomer when it
    // is verified again.
    if let Some(seen) = known.as_ref() {
        ids.extend(
            devices
                .iter()
                .filter(|d| seen.contains(&d.id))
                .map(|d| d.id.clone()),
        );
    }
    let fresh = match known.as_ref() {
        None => Vec::new(),
        Some(seen) => verified()
            .filter(|d| !d.this_device && !seen.contains(&d.id))
            .map(|d| d.name.clone())
            .collect(),
    };
    *known = Some(ids);
    fresh
}

/// Another device joined the space: a toast with its name (no content), so that a device the
/// user did not add shows up at once. Nothing in the demo space nor on a PC that has no space.
async fn announce_new_devices(app: &AppHandle, core: &dyn TomiCore) {
    if !may_notify(core) || core.is_demo() {
        *crate::lock(&KNOWN_DEVICES) = None;
        return;
    }
    let Ok(devices) = core.devices().await else {
        return;
    };
    let fresh = arrivals(&mut crate::lock(&KNOWN_DEVICES), &devices);
    for name in fresh {
        let handle = app.clone();
        show_toast(notify::new_device_toast(&name), None, move |_| {
            popover::open_history(&handle, Some("devices"));
        })
        .await;
    }
}

/// Records the devices of the space at start-up, without announcing anything.
async fn remember_devices(app: &AppHandle) {
    let core = app.state::<AppState>().core.clone();
    if may_notify(core.as_ref()) && !core.is_demo() {
        if let Ok(devices) = core.devices().await {
            *crate::lock(&KNOWN_DEVICES) = Some(
                devices
                    .into_iter()
                    .filter(|d| d.state == crate::model::DeviceState::Verified)
                    .map(|d| d.id)
                    .collect(),
            );
        }
    }
}

/// Periodic expiry sweep for the debug-only in-memory `FakeCore` (`TOMI_DEMO=1`), which has no
/// housekeeping task of its own: calling `list_items` purges expired items and emits `ItemRemoved`
/// only when something actually expired (which `events::run` handles with clipboard wipe and
/// `refresh_badge`). `RealCore` runs its own housekeeping and emits `ItemRemoved` directly, so
/// idling never triggers a 60 s decryption pass or a spurious `"items-changed"`.
pub async fn purge_loop(app: AppHandle) {
    #[cfg(debug_assertions)]
    {
        let Some(fake) = app.state::<AppState>().fake.clone() else {
            return;
        };
        let mut tick = tokio::time::interval(PURGE_EVERY);
        // The first tick fires immediately; `setup` already refreshes the badge at launch.
        tick.tick().await;
        loop {
            tick.tick().await;
            let _ = fake.list_items().await;
        }
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = (app, PURGE_EVERY);
    }
}

/// When a decrypted copy was last handed out to be opened, dragged out or copied as a file.
static LAST_PLAINTEXT_USE: std::sync::Mutex<Option<Instant>> = std::sync::Mutex::new(None);

/// Records that a decrypted copy was just handed out: the minute of grace of
/// [`plaintext_janitor`] counts from now, not from the last time a window was seen in use.
pub fn note_plaintext_use() {
    *crate::lock(&LAST_PLAINTEXT_USE) = Some(Instant::now());
}

fn last_plaintext_use() -> Option<Instant> {
    *crate::lock(&LAST_PLAINTEXT_USE)
}

/// The decrypted copies of attachments (opened, dragged out, copied as files) are kept
/// on disk only while someone is around: once no Tomi window has been in use for a
/// minute, the core erases them. Files a program still holds open stay until the next
/// round; everything goes when Tomi quits. Does nothing when no copy was made.
pub async fn plaintext_janitor(app: AppHandle) {
    let mut tick = tokio::time::interval(JANITOR_EVERY);
    let mut idle_since = Instant::now();
    loop {
        tick.tick().await;
        if popover::is_user_active(&app) {
            idle_since = Instant::now();
            continue;
        }
        // The windows are only looked at every 15 s: a visit that fits between two looks (the
        // popover opened, "Open" clicked, the popover hidden on blur) is never seen, and the
        // copy it asked for would go at the next look, before the viewer has read it. A copy
        // handed out is a use, at the time it was handed out.
        if let Some(used) = last_plaintext_use() {
            idle_since = idle_since.max(used);
        }
        if idle_since.elapsed() >= PLAINTEXT_GRACE {
            let core = app.state::<AppState>().core.clone();
            let _ = core.purge_plaintext_cache().await;
        }
    }
}

/// Nothing is announced by a device that is no longer in a space: a burst that was still being
/// collected (700 ms) or a bridge pass that was still running when the erasure happened would
/// otherwise show up to 80 characters of an item after the clean-up.
fn may_notify(core: &dyn TomiCore) -> bool {
    core.status().paired
}

async fn toast(app: &AppHandle, batch: Vec<Item>) {
    let state = app.state::<AppState>();
    if !may_notify(state.core.as_ref()) || !state.settings().notifications {
        return;
    }
    // The user is looking at the popover: the item shows up there.
    let looking = popover::is_popover_visible(app)
        && app
            .get_webview_window(popover::POPOVER)
            .and_then(|w| w.is_focused().ok())
            .unwrap_or(false);
    if looking {
        return;
    }
    let handle = app.clone();
    if let [item] = batch.as_slice() {
        let id = item.id.clone();
        let tag = item.id.clone();
        // Tagged with the id of the item: taken back when the item is deleted, expired or archived.
        show_toast(notify::single_toast(item), Some(tag), move |action| {
            let (app, id) = (handle.clone(), id.clone());
            tauri::async_runtime::spawn(async move {
                actions::run_toast_action(&app, &id, action.as_deref()).await;
            });
        })
        .await;
    } else {
        show_toast(notify::group_toast(batch.len()), None, move |_| {
            popover::show_popover(&handle);
        })
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake_core::{FakeCore, Reply, Step};
    use crate::model::{Device, DeviceState};

    fn device(id: &str, name: &str, this: bool) -> Device {
        Device {
            id: id.into(),
            name: name.into(),
            platform: "android".into(),
            last_seen: None,
            this_device: this,
            state: DeviceState::Verified,
            inactive_days: None,
        }
    }

    #[test]
    fn a_newcomer_is_announced_once_and_the_first_look_only_records() {
        let mut known = None;
        let space = vec![device("a", "PC", true), device("b", "Pixel", false)];
        assert!(arrivals(&mut known, &space).is_empty(), "first look");
        assert!(arrivals(&mut known, &space).is_empty(), "nothing new");

        let mut grown = space.clone();
        grown.push(device("c", "iPhone", false));
        assert_eq!(arrivals(&mut known, &grown), vec!["iPhone".to_string()]);
        assert!(arrivals(&mut known, &grown).is_empty(), "only once");

        // A revoked device leaves the list; it is not an arrival when it goes, nor is this PC.
        assert!(arrivals(&mut known, &space).is_empty());
        let mut again = space.clone();
        again.push(device("c", "iPhone", false));
        assert_eq!(arrivals(&mut known, &again), vec!["iPhone".to_string()]);
    }

    #[test]
    fn a_device_the_space_did_not_verify_is_not_announced_until_it_is() {
        let mut known = None;
        let space = vec![device("a", "PC", true), device("b", "Pixel", false)];
        arrivals(&mut known, &space);
        let mut forged = device("c", "Ghost", false);
        forged.state = DeviceState::Unverified;
        let mut with_forged = space.clone();
        with_forged.push(forged);
        assert!(arrivals(&mut known, &with_forged).is_empty());
        assert!(arrivals(&mut known, &with_forged).is_empty());
        let mut verified = space.clone();
        verified.push(device("c", "Ghost", false));
        assert_eq!(arrivals(&mut known, &verified), vec!["Ghost".to_string()]);
    }

    #[test]
    fn a_known_device_that_looks_unverified_for_a_moment_is_not_announced_when_verified_again() {
        let mut known = None;
        let space = vec![device("a", "PC", true), device("b", "Pixel", false)];
        arrivals(&mut known, &space);
        let mut shaky = space.clone();
        shaky[1].state = DeviceState::Unverified;
        assert!(arrivals(&mut known, &shaky).is_empty());
        assert!(arrivals(&mut known, &space).is_empty());
    }

    #[test]
    fn this_pc_is_never_an_arrival() {
        let mut known = Some(std::collections::HashSet::new());
        let space = vec![device("a", "PC", true)];
        assert!(arrivals(&mut known, &space).is_empty());
    }

    #[tokio::test]
    async fn nothing_is_announced_once_the_device_is_erased() {
        let dir = tempfile::tempdir().unwrap();
        let core = FakeCore::new(dir.path().join("store")).without_delay();
        assert!(may_notify(&core), "a paired device announces");
        core.script(Step::LeaveMe, Reply::Ok);
        core.leave_space().await.unwrap();
        assert!(!core.status().paired);
        assert!(
            !may_notify(&core),
            "a toast that was still on its way after the erasure is dropped"
        );
    }
}
