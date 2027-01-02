//! IPC commands exposed to the webviews. Thin wrappers: the logic lives in the modules
//! they call. Errors are [`AppError`] (a code the front end maps to French text).

use std::sync::atomic::Ordering;

use serde::Serialize;
use tauri::{AppHandle, Manager, State};
use zeroize::Zeroizing;

use crate::actions::{self, blocking, DeleteScope, RevealedSecret, SaveResult};
use crate::add_contact::AddContactView;
use crate::cli_server::CliServer;
use crate::contact_view::{self, ContactFilter, ContactListView, ContactSheet};
use crate::contacts::{
    self, Contact, ContactFailure, ExchangePrompt, ExchangeView, InboxReport, OutgoingOffer,
    Provenance, VerificationLevel,
};
use crate::core_api::{CoreStatus, PairingOptions, PairingView, RelayRevocation, SpaceState};
use crate::departure::{Cancelled, DepartureSnapshot};
use crate::detect::{self, ContentKind};
use crate::draft::{self, DraftInput};
use crate::error::{AppError, AppResult};
use crate::expiry::{self, AllExpiryRules};
use crate::files;
use crate::ingest::{self, FilesResult};
use crate::model::{
    now_ms, Attachment, AttachmentRemoval, Device, ReadPolicy, SourceFormat, Transfer,
};
#[cfg(any(test, debug_assertions))]
use crate::model::{Item, TextBody, UnreadableReason};
use crate::notify;
use crate::popover;
use crate::queue::JobView;
use crate::recipient::{self, FormShape, PickerModel, Recipient, RecipientState};
use crate::render::{self, RenderMode, Rendered};
use crate::request_view::{self, RequestsView};
use crate::sent_offers::{self, SentOffersView};
use crate::settings::Settings;
use crate::shortcut;
use crate::state::{AppState, PendingPair, PendingSetup, PrefillPayload};
use crate::unlock;
use crate::updater;
use crate::view::{self, ItemFilter, ItemView};

// ---------------------------------------------------------------- feed

#[tauri::command]
pub async fn list_items(
    state: State<'_, AppState>,
    filter: Option<ItemFilter>,
    query: Option<String>,
) -> AppResult<Vec<ItemView>> {
    let items = state.core.list_items().await?;
    let filter = filter.unwrap_or_default();
    let query = view::normalize_query(query.as_deref().unwrap_or_default());
    Ok(items
        .into_iter()
        .filter(|i| view::is_listed_normalized(i, filter, &query))
        .map(ItemView::into_view)
        .collect())
}

/// One item as the feed shows it (same redaction as `list_items`), for the detail screen:
/// the feed list may be filtered and not contain it.
#[tauri::command]
pub async fn item_view(state: State<'_, AppState>, id: String) -> AppResult<ItemView> {
    let item = state.core.get_item(&id).await?;
    Ok(ItemView::into_view(item))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderedItem {
    /// The mode actually shown: the one asked for if the item supports it, else "Aperçu".
    pub mode: RenderMode,
    /// The modes the item offers ("Markdown" only with a Markdown representation).
    pub modes: Vec<RenderMode>,
    pub rendered: Rendered,
}

/// Rendering of a text item. `mode` defaults to the remembered choice, then to the styled
/// preview. `dark` is the theme of the window, for the colours of the sandboxed document.
#[tauri::command]
pub async fn render_item(
    state: State<'_, AppState>,
    id: String,
    mode: Option<RenderMode>,
    dark: Option<bool>,
) -> AppResult<RenderedItem> {
    let item = state.core.get_item(&id).await?;
    if item.secret || item.unreadable {
        return Err(AppError::new("error.nothing_to_copy"));
    }
    let text = item
        .text
        .ok_or_else(|| AppError::new("error.nothing_to_copy"))?;
    let mode = render::resolve(
        &text,
        item.source_format,
        mode.or(state.settings().render_mode),
    );
    Ok(RenderedItem {
        mode,
        modes: render::available_modes(&text, item.source_format),
        rendered: render::render(&text, item.source_format, mode, dark.unwrap_or(false)),
    })
}

/// Longest text [`render_markdown`] lays out: the text of an offer fits in the 1 MiB of an item, as
/// the text of an item does.
const RENDER_TEXT_MAX_BYTES: usize = crate::limits::MAX_PAYLOAD_BYTES;

/// The Markdown text of a request or of a sent offer (`contacts-v1.md` §6.6), as the sanitised document of
/// the sandboxed frame: the "Aperçu" of an item, from a text that is not an item. Whatever the window
/// sends is sanitised in Rust and shown with no script and no network, like every rendered text.
#[tauri::command]
pub async fn render_markdown(markdown: String, dark: Option<bool>) -> AppResult<String> {
    if markdown.len() > RENDER_TEXT_MAX_BYTES {
        return Err(AppError::new("error.internal"));
    }
    Ok(render::wrap_document(
        &render::sanitize_html(&render::markdown_to_html(&markdown)),
        dark.unwrap_or(false),
    ))
}

/// Largest file read into the code screen (same limit as Android, `CodeLimits.MAX_BYTES`).
const CODE_MAX_BYTES: u64 = 2 * 1024 * 1024;
/// Largest image sent to the image viewer as a `data:` URL; a bigger one is opened with the
/// system viewer instead.
const IMAGE_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// The text of a code file, for the in-app code screen. Never for a hidden item: those are
/// opened with "Ouvrir" after "Afficher". Like "Ouvrir", it goes through a named decrypted copy
/// of the file (cleaned up with the others: `remove_open_copies`, `wipe_dir`), so the declared
/// size is checked BEFORE anything is downloaded or decrypted.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeText {
    pub name: String,
    pub text: String,
}

/// Fetches and reads one attachment of a non-secret, readable item, checking its MIME kind
/// (`expect_image`) and declared size BEFORE downloading or decrypting it, then runs `decode`
/// on the same blocking thread.
async fn read_non_secret_attachment<T: Send + 'static>(
    app: &AppHandle,
    id: &str,
    slot: usize,
    expect_image: bool,
    max_bytes: u64,
    too_large_code: &'static str,
    decode: impl FnOnce(&[u8]) -> AppResult<T> + Send + 'static,
) -> AppResult<(String, T)> {
    let item = app.state::<AppState>().core.get_item(id).await?;
    if item.secret || item.unreadable {
        return Err(AppError::new("error.nothing_to_open"));
    }
    let (_, attachment) = item
        .attachment_by_slot(slot)
        .ok_or_else(|| AppError::new("error.nothing_to_open"))?;
    if attachment.mime.starts_with("image/") != expect_image {
        return Err(AppError::new("error.nothing_to_open"));
    }
    if attachment.size > max_bytes {
        return Err(AppError::new(too_large_code));
    }
    let name = attachment.name.clone();
    let path = actions::attachment_path_of_slot(app, &item, slot).await?;
    let decoded = blocking(move || -> AppResult<T> {
        use std::io::Read;
        let file = std::fs::File::open(path)?;
        let mut buf = Vec::new();
        // One byte more than the limit tells that the file is too big without reading it all.
        file.take(max_bytes + 1).read_to_end(&mut buf)?;
        decode(&buf)
    })
    .await??;
    Ok((name, decoded))
}

#[tauri::command]
pub async fn read_code_file(app: AppHandle, id: String, slot: usize) -> AppResult<CodeText> {
    let (name, text) = read_non_secret_attachment(
        &app,
        &id,
        slot,
        false,
        CODE_MAX_BYTES,
        "error.code_too_large",
        decode_code,
    )
    .await?;
    Ok(CodeText { name, text })
}

/// Decodes the bytes of a code file: a UTF-8 BOM is dropped, an invalid sequence becomes
/// U+FFFD (a file in another encoding is shown, not refused). A file over the limit or with
/// a NUL byte in its first 8000 bytes is refused.
fn decode_code(bytes: &[u8]) -> AppResult<String> {
    if bytes.len() as u64 > CODE_MAX_BYTES {
        return Err(AppError::new("error.code_too_large"));
    }
    if bytes.iter().take(8000).any(|b| *b == 0) {
        return Err(AppError::new("error.code_binary"));
    }
    let body = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    Ok(String::from_utf8_lossy(body).into_owned())
}

/// One image of an item as a `data:` URL, for the in-app viewer. Never for a hidden item.
/// The type comes from the bytes, not from the declared MIME type, and only common rasters
/// are served (no SVG).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageData {
    pub name: String,
    pub data_url: String,
}

#[tauri::command]
pub async fn read_image(app: AppHandle, id: String, slot: usize) -> AppResult<ImageData> {
    let (name, data_url) = read_non_secret_attachment(
        &app,
        &id,
        slot,
        true,
        IMAGE_MAX_BYTES,
        "error.image_too_large",
        image_data_url,
    )
    .await?;
    Ok(ImageData { name, data_url })
}

fn image_data_url(bytes: &[u8]) -> AppResult<String> {
    if bytes.len() as u64 > IMAGE_MAX_BYTES {
        return Err(AppError::new("error.image_too_large"));
    }
    let mime = match image::guess_format(bytes) {
        Ok(image::ImageFormat::Png) => "image/png",
        Ok(image::ImageFormat::Jpeg) => "image/jpeg",
        Ok(image::ImageFormat::Gif) => "image/gif",
        Ok(image::ImageFormat::WebP) => "image/webp",
        Ok(image::ImageFormat::Bmp) => "image/bmp",
        _ => return Err(AppError::new("error.image")),
    };
    Ok(files::encode_data_url(mime, bytes))
}

#[tauri::command]
pub async fn copy_item(
    app: AppHandle,
    window: tauri::WebviewWindow,
    id: String,
    mode: Option<RenderMode>,
) -> AppResult<()> {
    actions::copy_item(&app, &id, mode, owner_of(&window)).await
}

#[tauri::command]
pub async fn copy_secret(
    app: AppHandle,
    window: tauri::WebviewWindow,
    id: String,
) -> AppResult<()> {
    actions::copy_secret(&app, &id, owner_of(&window)).await
}

#[tauri::command]
pub async fn copy_hidden_selection(app: AppHandle, id: String, text: String) -> AppResult<()> {
    actions::copy_hidden_selection(&app, &id, text).await
}

/// Content of a hidden item (title, text, link, file names). The window that is about to
/// show it is excluded from screen capture first (it already is, permanently: see
/// `tauri.conf.json` and `popover::open_history`; this is the explicit guarantee at the
/// point of use).
#[tauri::command]
pub async fn reveal_secret(
    app: AppHandle,
    window: tauri::WebviewWindow,
    id: String,
) -> AppResult<RevealedSecret> {
    window
        .set_content_protected(true)
        .map_err(|_| AppError::new("error.internal"))?;
    actions::reveal_secret(&app, &id, owner_of(&window)).await
}

/// Pins an item on all devices (`spec/pin-contract.md`). Named apart from
/// `set_pinned`, which keeps the popover open.
#[tauri::command]
pub async fn pin_item(state: State<'_, AppState>, id: String) -> AppResult<()> {
    Ok(state.core.pin(&id).await?)
}

#[tauri::command]
pub async fn unpin_item(state: State<'_, AppState>, id: String) -> AppResult<()> {
    Ok(state.core.unpin(&id).await?)
}

/// Archives an item on all devices (`spec/archive-contract.md`): it leaves "Récents" and
/// stays readable in "Archives" and in the search. Never marks the item read. The core
/// unpins an item it archives.
#[tauri::command]
pub async fn archive_item(state: State<'_, AppState>, id: String) -> AppResult<()> {
    Ok(state.core.archive(&id).await?)
}

/// Brings an archived item back to "Récents". The core makes the pin and the archive
/// exclusive: pinning an archived item unarchives it.
#[tauri::command]
pub async fn unarchive_item(state: State<'_, AppState>, id: String) -> AppResult<()> {
    Ok(state.core.unarchive(&id).await?)
}

#[tauri::command]
pub async fn open_item(app: AppHandle, window: tauri::WebviewWindow, id: String) -> AppResult<()> {
    actions::open_item(&app, &id, owner_of(&window)).await
}

/// A link written in a plain text, clicked in the page: http(s) only, in the browser of the PC.
#[tauri::command]
pub fn open_link(app: AppHandle, url: String) -> AppResult<()> {
    if crate::popover::open_external_link(&app, &url) {
        Ok(())
    } else {
        Err(AppError::new("error.invalid_url"))
    }
}

#[tauri::command]
pub async fn save_item(app: AppHandle, id: String) -> AppResult<SaveResult> {
    actions::save_item(&app, &id).await
}

#[tauri::command]
pub async fn reveal_in_folder(app: AppHandle, path: String) -> AppResult<()> {
    actions::reveal_in_folder(&app, &path)
}

#[tauri::command]
pub async fn delete_item(app: AppHandle, id: String, scope: DeleteScope) -> AppResult<()> {
    actions::delete_item(&app, &id, scope).await
}

/// Removes ONE attachment of an item (by `slot`) from this PC or everywhere. No Windows Hello: like
/// deleting an item. The core refuses while the item is still queued; the page does not offer it then.
#[tauri::command]
pub async fn delete_attachment(
    app: AppHandle,
    id: String,
    slot: usize,
    everywhere: bool,
) -> AppResult<AttachmentRemoval> {
    actions::delete_attachment(&app, &id, slot, everywhere).await
}

/// Whether the relay takes "remove this file everywhere" (otherwise only "from this PC" is offered).
#[tauri::command]
pub async fn attachment_removal_everywhere(app: AppHandle) -> bool {
    app.state::<AppState>()
        .core
        .supports_attachment_removal()
        .await
}

/// Marks an item read on every device (a tap on a card). The core never consumes an item
/// read once this way: that is `consume_revealed`, or an explicit copy / save.
#[tauri::command]
pub async fn mark_read(app: AppHandle, id: String) -> AppResult<()> {
    let state = app.state::<AppState>();
    state.core.mark_read(&id).await?;
    actions::refresh_badge(&app).await;
    Ok(())
}

/// The cards that stayed on screen together are read, in one decision; never an item the
/// user marked unread.
#[tauri::command]
pub async fn mark_seen(app: AppHandle, ids: Vec<String>) -> AppResult<()> {
    let state = app.state::<AppState>();
    state.core.mark_seen(&ids).await?;
    actions::refresh_badge(&app).await;
    Ok(())
}

/// "Mark as unread": the item is unread again on every device.
#[tauri::command]
pub async fn mark_unread(app: AppHandle, id: String) -> AppResult<()> {
    let state = app.state::<AppState>();
    state.core.mark_unread(&id).await?;
    actions::refresh_badge(&app).await;
    Ok(())
}

/// Consumes a hidden item read once, after the front has really displayed its value. Refused
/// unless the Windows Hello window is open.
#[tauri::command]
pub async fn consume_revealed(app: AppHandle, id: String) -> AppResult<()> {
    actions::consume_revealed(&app, &id).await
}

/// Drags the files of an item out of the popover (Explorer, mail...).
#[tauri::command]
pub async fn start_drag(app: AppHandle, window: tauri::WebviewWindow, id: String) -> AppResult<()> {
    let state = app.state::<AppState>();
    let item = state.core.get_item(&id).await?;
    if item.secret || item.unreadable || item.attachments.is_empty() {
        return Err(AppError::new("error.nothing_to_save"));
    }
    // Marks received files with the Mark-of-the-Web before they leave the app.
    let paths = actions::attachment_paths(&app, &item).await?;
    let guard = crate::state::BlurGuard::acquire(&app);
    let result = app.run_on_main_thread(move || {
        let _guard = guard;
        let icon = drag::Image::Raw(include_bytes!("../icons/tomi-32.png").to_vec());
        let _ = drag::start_drag(
            &window,
            drag::DragItem::Files(paths),
            icon,
            |_, _| {},
            drag::Options::default(),
        );
    });
    if result.is_err() {
        return Err(AppError::new("error.internal"));
    }
    Ok(())
}

// ---------------------------------------------------------------- compose

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Detected {
    pub kind: ContentKind,
    pub source_format: Option<SourceFormat>,
    pub url: Option<String>,
    pub title: Option<String>,
    pub looks_like_secret: bool,
}

/// Classifies pasted content (link, text, rich text...) and flags secret-looking text.
#[tauri::command]
pub async fn detect_content(
    plain: String,
    html: Option<String>,
    file_mimes: Option<Vec<String>>,
) -> AppResult<Detected> {
    let mimes = file_mimes.unwrap_or_default();
    let refs: Vec<&str> = mimes.iter().map(String::as_str).collect();
    let d = detect::detect(&plain, html.as_deref(), &refs);
    Ok(Detected {
        kind: d.kind,
        source_format: d.source_format,
        url: d.url,
        title: d.title,
        looks_like_secret: detect::looks_like_secret(&plain),
    })
}

/// Called by the composer's paste event only (an explicit gesture, `docs/DEV.md` invariant 2):
/// whether the program that filled the clipboard marked it as not to be kept (password managers).
/// The composer then hides the content and locks "Hide content" on, as Android does with
/// `EXTRA_IS_SENSITIVE`. The clipboard content is never read here (`clipboard::flagged_sensitive`).
#[tauri::command]
pub async fn clipboard_sensitive() -> AppResult<bool> {
    blocking(crate::clipboard::flagged_sensitive).await
}

#[tauri::command]
pub async fn expiry_rules() -> AppResult<AllExpiryRules> {
    Ok(expiry::all_rules())
}

/// Checks and describes files dropped on the window. Only paths Rust saw being dropped
/// (`WindowEvent::DragDrop`, see `lib.rs`) are accepted: the webview cannot name an
/// arbitrary file of the disk.
#[tauri::command]
pub async fn describe_files(
    state: State<'_, AppState>,
    paths: Vec<String>,
    existing_bytes: Option<u64>,
    existing_count: Option<usize>,
) -> AppResult<FilesResult> {
    let registry = state.paths.clone();
    blocking(move || {
        ingest::describe_known(
            &registry,
            &paths,
            existing_bytes.unwrap_or(0),
            existing_count.unwrap_or(0),
        )
    })
    .await
}

/// File picker. Losing focus to the dialog must not hide the popover.
#[tauri::command]
pub async fn pick_files(
    app: AppHandle,
    existing_bytes: Option<u64>,
    existing_count: Option<usize>,
) -> AppResult<FilesResult> {
    use tauri_plugin_dialog::DialogExt;
    let state = app.state::<AppState>();
    let picked = {
        let _guard = crate::state::BlurGuard::acquire(&app);
        let app2 = app.clone();
        blocking(move || app2.dialog().file().blocking_pick_files()).await
    };
    let picked = picked?.unwrap_or_default();
    let paths: Vec<String> = picked
        .into_iter()
        .filter_map(|p| p.into_path().ok())
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    if let Some(w) = app.get_webview_window(popover::POPOVER) {
        let _ = w.set_focus();
    }
    if paths.is_empty() {
        return Ok(FilesResult::default());
    }
    // The picker is Rust's own channel: what it returns is recorded as sendable.
    let registry = state.paths.clone();
    blocking(move || {
        ingest::designate_and_describe(
            &registry,
            &paths,
            existing_bytes.unwrap_or(0),
            existing_count.unwrap_or(0),
        )
    })
    .await
}

/// Stores pasted bytes (a screenshot) in the staging directory. The raw request body
/// is the file; the name travels in the `x-name` header (percent-encoded). When the clipboard holds
/// what Tomi copied from a hidden item, or what its program marked as not to be kept, the staged file is
/// marked hidden: it goes to a contact in a hidden offer only. The mark of the clipboard is read here,
/// not by the window.
/// The largest file of this space, in bytes: what the window refuses before staging it.
#[tauri::command]
pub fn max_file_bytes(state: tauri::State<'_, crate::state::AppState>) -> u64 {
    // The status brings the limit up to date.
    let _ = state.core.status();
    crate::limits::max_file_bytes()
}

#[tauri::command]
pub async fn stage_blob(
    state: State<'_, AppState>,
    request: tauri::ipc::Request<'_>,
) -> AppResult<Attachment> {
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err(AppError::new("error.internal"));
    };
    let name = request
        .headers()
        .get("x-name")
        .and_then(|v| v.to_str().ok())
        .map(percent_decode)
        .map(|n| files::sanitize_file_name(&n))
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "capture.png".to_string());
    let hidden = blocking(|| {
        crate::clipboard::holds_tagged_secret() || crate::clipboard::flagged_sensitive()
    })
    .await?;
    let registry = state.paths.clone();
    let bytes = bytes.clone();
    blocking(move || ingest::stage_bytes(&registry, &name, &bytes, hidden)).await?
}

fn percent_decode(s: &str) -> String {
    String::from_utf8_lossy(&crate::deeplink::percent_decode_bytes(s)).into_owned()
}

/// Removes a staged file the user took out of the composer. Only a file `stage_blob`
/// wrote is ever deleted: any other path, `..` tricks included, is ignored.
#[tauri::command]
pub async fn discard_staged(state: State<'_, AppState>, path: String) -> AppResult<()> {
    let registry = state.paths.clone();
    blocking(move || {
        registry.delete_staged(std::path::Path::new(&path));
    })
    .await
}

/// Said now, not after the cancellation window: this PC cannot send yet.
fn ensure_can_send(state: &AppState) -> AppResult<()> {
    let status = state.core.status();
    if let Some(code) = status.unavailable {
        return Err(AppError::with(
            "error.storage",
            serde_json::json!({ "code": code }),
        ));
    }
    if !status.paired {
        return Err(AppError::new("error.not_paired"));
    }
    if status.space != SpaceState::Active {
        return Err(AppError::new("error.blocked"));
    }
    Ok(())
}

/// Validates the composed item and queues it (sent after the cancellation window).
#[tauri::command]
pub async fn send_draft(state: State<'_, AppState>, input: DraftInput) -> AppResult<JobView> {
    ensure_can_send(&state)?;
    let mut input = input;
    // The front end is not trusted for paths, sizes, names or mime types: every path must
    // be one Rust vouches for (staged, dropped, picked, sent to), is re-read from the
    // disk, must still be a regular file and is checked against the limits.
    let with_thumbnails = !input.secret;
    let declared = std::mem::take(&mut input.attachments);
    let registry = state.paths.clone();
    input.attachments =
        blocking(move || ingest::validate_attachments_with(&registry, &declared, with_thumbnails))
            .await??;
    let draft = draft::build_draft(input, now_ms())?;
    Ok(state.queue.enqueue(draft))
}

#[tauri::command]
pub async fn cancel_job(state: State<'_, AppState>, id: String) -> AppResult<bool> {
    Ok(state.queue.cancel(&id))
}

#[tauri::command]
pub async fn retry_job(state: State<'_, AppState>, id: String) -> AppResult<bool> {
    Ok(state.queue.retry(&id))
}

#[tauri::command]
pub async fn dismiss_job(state: State<'_, AppState>, id: String) -> AppResult<()> {
    state.queue.dismiss(&id);
    Ok(())
}

#[tauri::command]
pub async fn active_jobs(state: State<'_, AppState>) -> AppResult<Vec<JobView>> {
    Ok(state.queue.active())
}

/// Content waiting to fill the composer (deep link, "Envoyer vers"). Consumed once.
#[tauri::command]
pub async fn take_prefill(state: State<'_, AppState>) -> AppResult<Option<PrefillPayload>> {
    Ok(crate::lock(&state.pending_prefill).take())
}

// ---------------------------------------------------------------- app / settings

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    /// The demo core is in use (debug builds only, the field does not exist in a release):
    /// nothing is encrypted or sent.
    #[cfg(debug_assertions)]
    pub demo: bool,
    /// Paired or not, blocked or not, store usable or not.
    pub status: CoreStatus,
    pub this_device: Device,
    pub settings: Settings,
    pub shortcut_registered: bool,
    pub unread: usize,
    pub download_dir: Option<String>,
    /// The demo space of the real core is the active space ("Quitter la démo" is offered). Not
    /// `demo`, which is the stand-in core of `TOMI_DEMO=1`.
    pub demo_entered: bool,
    /// The pairing screen may offer to enter the demo space.
    pub can_enter_demo: bool,
    /// The key rotation after a revocation keeps failing (`device_set_mismatch`) and is retried
    /// every hour: a removed device may still hold the current key. A stored flag, read with the
    /// status after a sync or a change, never polled.
    pub rotation_stalled: bool,
    /// The pipe of the `tomi` command-line tool is open now (`cli_server.rs`). False while the
    /// setting is off, and when it is on but the pipe could not be opened.
    pub cli_listening: bool,
    /// A new terminal finds the `tomi` of this installation (`cli_path.rs`). False while the setting
    /// is off, and when the PATH could not be changed or this build does not come with the tool.
    pub cli_on_path: bool,
}

#[tauri::command]
pub async fn app_info(app: AppHandle, state: State<'_, AppState>) -> AppResult<AppInfo> {
    use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};
    let settings = state.settings_snapshot();
    let registered = settings
        .shortcut
        .parse::<Shortcut>()
        .map(|s| app.global_shortcut().is_registered(s))
        .unwrap_or(false);
    let unread = state
        .core
        .list_items()
        .await
        .map(|i| view::unread_count(&i))
        .unwrap_or(0);
    Ok(AppInfo {
        version: app.package_info().version.to_string(),
        #[cfg(debug_assertions)]
        demo: state.fake.is_some(),
        status: state.core.status(),
        this_device: state.core.this_device(),
        shortcut_registered: registered,
        unread,
        download_dir: actions::download_dir(&app)
            .ok()
            .map(|p| p.to_string_lossy().into_owned()),
        demo_entered: state.core.is_demo(),
        can_enter_demo: state.core.can_enter_demo(),
        rotation_stalled: state.core.rotation_stalled(),
        cli_listening: app
            .try_state::<CliServer>()
            .is_some_and(|s| s.is_listening()),
        cli_on_path: crate::cli_path::is_on_path(),
        settings,
    })
}

/// Turns the `tomi` command-line channel on or off (`cli_server.rs`). On opens the pipe, off closes
/// it and drops the connections in flight. The PATH of the user follows (`cli_path.rs`), so that a
/// new terminal finds the command while this is on, and only then. The setting is the only switch.
#[tauri::command]
pub async fn set_cli_enabled(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> AppResult<Settings> {
    let settings = state.update_settings(|s| s.cli_enabled = enabled)?;
    let server = app.state::<CliServer>();
    if enabled {
        server.start(&app).await;
    } else {
        server.stop();
    }
    actions::blocking(move || crate::sync_cli_path(&app)).await?;
    Ok(settings)
}

/// The devices the relay removed on its own authority that the user was not told about yet,
/// once: a second call returns nothing, so only one window shows each notice. The webview calls
/// it only while it is visible.
#[tauri::command]
pub fn take_relay_notices(state: State<'_, AppState>) -> Vec<RelayRevocation> {
    crate::events::relay_notices_for_a_visible_window(state.core.as_ref(), &state.relay_notices)
}

/// "Essayer avec des données de démonstration": enters the demo space of the real core (fictitious
/// data, nothing is sent), then shows its feed.
#[tauri::command]
pub async fn enter_demo(app: AppHandle, state: State<'_, AppState>) -> AppResult<()> {
    // Only a PC that belongs to no space, with no pairing on screen, may enter the demo (the
    // button is hidden otherwise, and the core refuses a provisioned device too): checked here
    // as well, so that the webview cannot ask for it. The demo has a fixed verification code
    // (482913): a real PC must never be put in it.
    if !state.core.is_demo() && !state.core.can_enter_demo() {
        return Err(AppError::new("error.pairing_already_paired"));
    }
    state.core.enter_demo().await?;
    popover::open_history(&app, Some("history"));
    Ok(())
}

/// "Quitter la démo": the demo space is dropped with its files, then the same way back as after
/// "Se déconnecter" (the welcome screen).
#[tauri::command]
pub async fn leave_demo(app: AppHandle, state: State<'_, AppState>) -> AppResult<()> {
    if state.core.leave_demo().await {
        crate::departure_host::finish_erasure(&app, crate::departure_host::Cleanup::AfterErasure)
            .await;
    }
    Ok(())
}

#[tauri::command]
pub async fn devices(state: State<'_, AppState>) -> AppResult<Vec<Device>> {
    Ok(state.core.devices().await?)
}

/// Renames a device of the space, this PC included. The core checks the name (blanks trimmed,
/// 1 to 64 characters, no control character) and the relay too: a refusal comes back as
/// `error.device_name_invalid`. The windows learn of the new name through `space-changed`.
#[tauri::command]
pub async fn rename_device(state: State<'_, AppState>, id: String, name: String) -> AppResult<()> {
    Ok(state.core.rename_device(&id, &name).await?)
}

/// Removes a device from the space and renews the space key. Never this PC
/// (`error.revoke_self`). The confirmation is asked by the window; then Windows Hello, in Rust,
/// before the core is called (the webview cannot skip it, `error.auth_*` otherwise); the key
/// renewal itself is the core's. This PC is refused before anything is asked.
#[tauri::command]
pub async fn revoke_device(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    id: String,
) -> AppResult<()> {
    if state.core.this_device().id == id {
        return Err(AppError::new("error.revoke_self"));
    }
    unlock::confirm_revoke(&app, owner_of(&window)).await?;
    Ok(state.core.revoke_device(&id).await?)
}

// ---------------------------------------------------------------- departure

// Leaving the space, deleting it, erasing without proof. The rules (Windows Hello before the
// irreversible ones, the 2 s anti-tap, the back-off) are in `departure.rs`; these commands carry
// the clicks. The window reads `departure_state` and is told by the `departure-changed` event.

/// The raw handle of the window that asks, so that Windows Hello draws its prompt over it.
fn owner_of(window: &tauri::WebviewWindow) -> Option<isize> {
    #[cfg(windows)]
    {
        window.hwnd().ok().map(|h| h.0 as isize)
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

/// Everything the windows need to draw the banner and the dialogs.
#[tauri::command]
pub async fn departure_state(state: State<'_, AppState>) -> AppResult<DepartureSnapshot> {
    Ok(state.departure.snapshot())
}

/// Menu entry "Se déconnecter": opens its confirmation, in the window that asked.
#[tauri::command]
pub async fn departure_open_leave(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> AppResult<DepartureSnapshot> {
    state.departure.note_origin(window.label());
    state.departure.open_leave()
}

/// Confirms "Se déconnecter". One attempt: it ends within 520 s at worst on a bad network (a
/// retry after a lost answer included); "Annuler" (`departure_cancel_running`) does not wait for it.
#[tauri::command]
pub async fn departure_confirm_leave(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> AppResult<DepartureSnapshot> {
    let flow = state.departure.clone();
    flow.note_origin(window.label());
    flow.confirm_leave().await
}

/// Confirms "Supprimer l'espace": armed after 2 s, then Windows Hello, then the core (an attempt
/// of up to 1060 s on a bad network, which "Annuler" does not wait for either).
#[tauri::command]
pub async fn departure_confirm_delete(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> AppResult<DepartureSnapshot> {
    let flow = state.departure.clone();
    flow.note_origin(window.label());
    flow.confirm_delete(owner_of(&window)).await
}

/// Opens "Effacer quand même" (banner, or the refusal "relay too old").
#[tauri::command]
pub async fn departure_open_erase(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> AppResult<DepartureSnapshot> {
    let flow = state.departure.clone();
    flow.note_origin(window.label());
    flow.open_erase().await
}

#[tauri::command]
pub async fn departure_set_erase_checked(
    state: State<'_, AppState>,
    checked: bool,
) -> AppResult<DepartureSnapshot> {
    Ok(state.departure.set_erase_checked(checked))
}

/// Confirms "Effacer quand même": checkbox, 2 s, allowed by the core, Windows Hello.
#[tauri::command]
pub async fn departure_confirm_erase(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> AppResult<DepartureSnapshot> {
    let flow = state.departure.clone();
    flow.confirm_erase(owner_of(&window)).await
}

/// Closes the dialog (ignored while something is under way).
#[tauri::command]
pub async fn departure_dismiss(state: State<'_, AppState>) -> AppResult<DepartureSnapshot> {
    Ok(state.departure.dismiss())
}

/// "Réessayer" on the banner. For a pending deletion of the space, Windows Hello first, again.
#[tauri::command]
pub async fn departure_retry(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
) -> AppResult<DepartureSnapshot> {
    let flow = state.departure.clone();
    flow.note_origin(window.label());
    flow.retry(owner_of(&window)).await
}

/// "Annuler" on the banner: immediate, never erases, available while an attempt runs.
#[tauri::command]
pub async fn departure_cancel(state: State<'_, AppState>) -> AppResult<Cancelled> {
    let flow = state.departure.clone();
    flow.cancel().await
}

/// "Annuler" in a dialog whose attempt is running: the dialog closes at once and the departure
/// is cancelled in the core, which does not wait for the attempt.
#[tauri::command]
pub async fn departure_cancel_running(state: State<'_, AppState>) -> AppResult<Cancelled> {
    let flow = state.departure.clone();
    flow.cancel_running().await
}

/// A window came back (popover shown, full window focused): a pending departure is looked at
/// again, at most once a minute.
#[tauri::command]
pub async fn departure_poke(state: State<'_, AppState>) -> AppResult<()> {
    let flow = state.departure.clone();
    flow.poke().await;
    Ok(())
}

/// Demo only (debug builds: not compiled in a release): what the simulated relay answers to the
/// departure ("normal", "offline", "server", "reset", "oldRelay"), or "solo" to leave this PC as
/// the only device of the space.
#[cfg(debug_assertions)]
#[tauri::command]
pub async fn demo_departure(state: State<'_, AppState>, mode: String) -> AppResult<()> {
    let fake = state
        .fake
        .as_ref()
        .ok_or_else(|| AppError::new("error.not_demo"))?;
    if mode == "solo" {
        fake.simulate_last_device();
        return Ok(());
    }
    let mode = mode
        .parse::<crate::fake_core::RelayMode>()
        .map_err(|_| AppError::new("error.not_demo"))?;
    fake.simulate_relay(mode);
    Ok(())
}

/// Fetches what waits on the relay (the popover was just opened). Never an error for
/// being offline; a device that is not paired, or whose space is blocked, has nothing to
/// fetch and the status banner already explains the situation, so it is not surfaced here.
#[tauri::command]
pub async fn sync_now(state: State<'_, AppState>) -> AppResult<()> {
    use crate::core_api::CoreError;
    match state.core.sync().await {
        Ok(()) | Err(CoreError::NotPaired) | Err(CoreError::Blocked(_)) => Ok(()),
        Err(e) => Err(e.into()),
    }
}

// ---------------------------------------------------------------- history transfer

/// History transfers, oldest first. Not paired: none.
#[tauri::command]
pub async fn transfers(state: State<'_, AppState>) -> AppResult<Vec<Transfer>> {
    match state.core.transfers().await {
        Err(crate::core_api::CoreError::NotPaired) => Ok(Vec::new()),
        other => Ok(other?),
    }
}

/// Sends the whole history to a device of the space, sealed for that device only.
/// Secrets and files included: one yes or no, no choice per type (decision D2).
#[tauri::command]
pub async fn send_history(state: State<'_, AppState>, device_id: String) -> AppResult<()> {
    Ok(state.core.send_history(&device_id).await?)
}

/// The answer to a history another device offers: yes or no.
#[tauri::command]
pub async fn answer_history(
    state: State<'_, AppState>,
    transfer_id: String,
    accept: bool,
) -> AppResult<()> {
    Ok(state.core.answer_history(&transfer_id, accept).await?)
}

#[tauri::command]
pub async fn cancel_transfer(state: State<'_, AppState>, transfer_id: String) -> AppResult<()> {
    Ok(state.core.cancel_transfer(&transfer_id).await?)
}

// ---------------------------------------------------------------- metered connection

/// The setting of this PC: history transfers wait while the connection is metered (the cost is
/// read by `network_cost.rs`). Off by default.
#[tauri::command]
pub async fn defer_transfers_on_metered(state: State<'_, AppState>) -> AppResult<bool> {
    Ok(state.core.defer_transfers_on_metered().await?)
}

#[tauri::command]
pub async fn set_defer_transfers_on_metered(
    state: State<'_, AppState>,
    defer: bool,
) -> AppResult<()> {
    Ok(state.core.set_defer_transfers_on_metered(defer).await?)
}

/// "Continue on this connection": the transfer runs on the metered connection until it ends.
#[tauri::command]
pub async fn allow_transfer_on_metered(
    state: State<'_, AppState>,
    transfer_id: String,
) -> AppResult<()> {
    Ok(state.core.allow_transfer_on_metered(&transfer_id).await?)
}

// ---------------------------------------------------------------- diagnostic report

/// The diagnostic report: a text for whoever helps, with no content, title, file or device name,
/// key, token or identifier. The screen shows it and copies it.
#[tauri::command]
pub async fn diagnostic_report(state: State<'_, AppState>) -> AppResult<String> {
    Ok(state.core.diagnostic_report().await?)
}

/// "Save as…": the report is built again here (the webview never hands text to write) and written
/// where the user chooses. `false` when the dialog was closed without a file.
#[tauri::command]
pub async fn save_diagnostic_report(app: AppHandle, state: State<'_, AppState>) -> AppResult<bool> {
    use tauri_plugin_dialog::DialogExt;
    let report = state.core.diagnostic_report().await?;
    let app2 = app.clone();
    let picked = blocking(move || {
        app2.dialog()
            .file()
            .set_file_name("tomi-diagnostic-report.txt")
            .add_filter("Text", &["txt"])
            .blocking_save_file()
    })
    .await?;
    let Some(path) = picked.and_then(|p| p.into_path().ok()) else {
        return Ok(false);
    };
    blocking(move || std::fs::write(path, report)).await??;
    Ok(true)
}

// ---------------------------------------------------------------- pairing

// The pairing runs in the core (`spec/pairing-v1.md`); these commands start it, read the
// screen and carry the decisions of the user. The screen is read with `pairing_state` and
// announced by the `pairing-changed` event: no command waits on the other device.

/// What this PC can do: invite a device (paired), create the space or join one (not paired).
/// Asks the relay when this PC is not paired, so it can take a moment.
#[tauri::command]
pub async fn pairing_options(state: State<'_, AppState>) -> AppResult<PairingOptions> {
    Ok(state.core.pairing_options().await?)
}

/// The pairing screen as it is now. No network.
#[tauri::command]
pub async fn pairing_state(state: State<'_, AppState>) -> AppResult<PairingView> {
    Ok(state.core.pairing_view())
}

/// First device: creates the space. The install token is used once and kept nowhere.
#[tauri::command]
pub async fn pairing_create_space(
    state: State<'_, AppState>,
    install_token: String,
    device_name: Option<String>,
    relay_url: Option<String>,
) -> AppResult<()> {
    let token = Zeroizing::new(install_token);
    Ok(state
        .core
        .pairing_create_space_at(&token, device_name.as_deref(), relay_url.as_deref())
        .await?)
}

/// A member shows a code and a QR code for a new device.
#[tauri::command]
pub async fn pairing_invite(state: State<'_, AppState>) -> AppResult<PairingView> {
    Ok(state.core.pairing_invite().await?)
}

/// A new device joins with a typed code, a pasted link or a `tomi-share://pair#` link.
#[tauri::command]
pub async fn pairing_join(
    state: State<'_, AppState>,
    code_or_link: String,
    device_name: Option<String>,
    relay_url: Option<String>,
) -> AppResult<PairingView> {
    let input = Zeroizing::new(code_or_link);
    Ok(state
        .core
        .pairing_join_at(&input, device_name.as_deref(), relay_url.as_deref())
        .await?)
}

/// What a text typed or pasted in the pairing or the creation form is, and the relay it names
/// (https://host) with its authority. Local only; neither the code nor the token comes back.
#[tauri::command]
pub async fn pairing_read_input(text: String) -> AppResult<crate::pairing::InputRead> {
    let text = Zeroizing::new(text);
    Ok(crate::pairing::read_input(&text))
}

/// The user compared the verification codes and agrees. `import_history` answers the history
/// question of the new device (the inviter ignores it). The inviter hands the space key to the new
/// device, so a fresh Windows Hello check (Rust side, never remembered) comes first, like a
/// revocation. A PC that is joining a space is not asked: it gives nothing away.
#[tauri::command]
pub async fn pairing_confirm(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    import_history: bool,
) -> AppResult<()> {
    if matches!(state.core.pairing_view(), PairingView::Invite(_)) {
        unlock::confirm_add_device(&app, owner_of(&window)).await?;
    }
    Ok(state.core.pairing_confirm(import_history)?)
}

/// The user refuses, cancels or leaves the screen.
#[tauri::command]
pub async fn pairing_cancel(state: State<'_, AppState>) -> AppResult<()> {
    state.core.pairing_cancel();
    Ok(())
}

/// The pairing screen was left (another tab): a code on screen, or codes being compared, are
/// abandoned; a pairing that has moved on to adding the device goes on.
#[tauri::command]
pub async fn pairing_leave(state: State<'_, AppState>) -> AppResult<()> {
    state.core.pairing_leave();
    Ok(())
}

/// Forgets a finished pairing and the notice of an interrupted one that was settled.
#[tauri::command]
pub async fn pairing_dismiss(state: State<'_, AppState>) -> AppResult<()> {
    state.core.pairing_dismiss();
    Ok(())
}

/// The word of the code list that the first letters typed so far name (four are enough), to
/// complete a code while it is typed. The list is public; nothing is asked of the relay.
#[tauri::command]
pub async fn pairing_complete_word(prefix: String) -> AppResult<Option<String>> {
    Ok(crate::pairing::complete_word(&prefix))
}

/// What the core says about a pairing code being typed, to say so under the field. Pure and
/// local; the answer does not echo the text.
#[tauri::command]
pub async fn pairing_check_code(text: String) -> AppResult<crate::pairing::CodeCheck> {
    Ok(crate::pairing::check_code(&text))
}

/// The words of the code list that start with the letters typed so far (at least two).
#[tauri::command]
pub async fn pairing_suggest_words(prefix: String) -> AppResult<Vec<String>> {
    Ok(crate::pairing::suggest_words(&prefix))
}

/// The code of a `tomi-share://pair#` link that opened the app, once. It only fills the pairing
/// screen: joining is the user's click.
#[tauri::command]
pub async fn take_pair_link(state: State<'_, AppState>) -> AppResult<Option<PendingPair>> {
    Ok(crate::lock(&state.pending_pair).take())
}

/// The token and the relay of a creation link that opened the app, once. They only fill the
/// creation screen: creating the space is the user's click.
#[tauri::command]
pub async fn take_setup_link(state: State<'_, AppState>) -> AppResult<Option<PendingSetup>> {
    Ok(crate::lock(&state.pending_setup).take())
}

/// Rebinds the global shortcut. A conflict keeps the previous one.
#[tauri::command]
pub async fn set_shortcut(
    app: AppHandle,
    state: State<'_, AppState>,
    spec: String,
) -> AppResult<String> {
    let old = state.settings_snapshot().shortcut;
    let normalized = shortcut::rebind(&app, Some(&old), &spec)?;
    state.update_settings(|s| s.shortcut = normalized.clone())?;
    Ok(normalized)
}

#[tauri::command]
pub async fn set_notifications(state: State<'_, AppState>, enabled: bool) -> AppResult<Settings> {
    state.update_settings(|s| s.notifications = enabled)
}

#[tauri::command]
pub async fn set_autostart(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> AppResult<Settings> {
    use tauri_plugin_autostart::ManagerExt;
    let manager = app.autolaunch();
    let result = if enabled {
        manager.enable()
    } else {
        manager.disable()
    };
    result.map_err(|_| AppError::new("error.autostart"))?;
    state.update_settings(|s| {
        s.autostart = enabled;
        s.autostart_initialised = true;
    })
}

#[tauri::command]
pub async fn set_render_mode(
    state: State<'_, AppState>,
    mode: Option<RenderMode>,
) -> AppResult<Settings> {
    state.update_settings(|s| s.render_mode = mode)
}

/// Folder picker for "Enregistrer". `None` resets to Downloads\Tomi.
#[tauri::command]
pub async fn choose_download_dir(
    app: AppHandle,
    state: State<'_, AppState>,
    reset: Option<bool>,
) -> AppResult<Settings> {
    use tauri_plugin_dialog::DialogExt;
    if reset.unwrap_or(false) {
        return state.update_settings(|s| s.download_dir = None);
    }
    let app2 = app.clone();
    let picked = blocking(move || app2.dialog().file().blocking_pick_folder()).await?;
    match picked.and_then(|p| p.into_path().ok()) {
        Some(p) => {
            let dir = p.to_string_lossy().into_owned();
            state.update_settings(|s| s.download_dir = Some(dir))
        }
        None => Ok(state.settings_snapshot()),
    }
}

#[tauri::command]
pub async fn complete_onboarding(state: State<'_, AppState>) -> AppResult<Settings> {
    state.update_settings(|s| s.onboarding_done = true)
}

// ---------------------------------------------------------------- contacts

// Contacts and direct sharing (`crate::contacts`, `spec/contacts-v1.md`): thin wrappers over
// `TomiCore::contacts`, and the list and the page of the window (`crate::contact_view`). A name or a
// code is content: these commands never log one, and an error carries the name of the failure only.
// The window drives an exchange with the id it was given. The files of an offer are paths the app
// vouches for (`contacts::offer_files`), never ones the window names.
//
// **What the popover may read.** The names of the contacts (a recipient to choose) and nothing that is
// a code: the safety code and everything an exchange shows (the code, the QR code, the 6 digits) go to
// the big window only, which is excluded from screen capture (`popover::open_history`). So the
// `Contact` of every command here has no safety code (it is `[]`), and the commands that carry a code
// refuse any other window ([`history_only`]).

/// Refuses a window that is not the big one: the popover never shows a code of the contacts.
fn history_only(window: &tauri::WebviewWindow) -> AppResult<()> {
    if window.label() == popover::HISTORY {
        Ok(())
    } else {
        Err(AppError::new("error.internal"))
    }
}

/// Whether the relay offers contacts (and this PC can use them). No network: hide the contacts
/// when it is `false`.
#[tauri::command]
pub async fn contacts_available(state: State<'_, AppState>) -> AppResult<bool> {
    Ok(state.core.contacts().available())
}

/// The list of the window for a filter and a search: the recents, the letters, the counts, the
/// requests that wait (a count). No code, no device. Empty and `available: false` when the contacts
/// are not available.
#[tauri::command]
pub async fn contacts_list_view(
    state: State<'_, AppState>,
    filter: Option<ContactFilter>,
    query: Option<String>,
) -> AppResult<ContactListView> {
    let contacts = state.core.contacts();
    if !contacts.available() {
        return Ok(ContactListView::unavailable());
    }
    let (list, requests) = (contacts.list().await?, contacts.requests().await?);
    Ok(contact_view::build_list(
        &list,
        &requests,
        filter.unwrap_or_default(),
        &query.unwrap_or_default(),
    ))
}

/// The page of one contact: who they are, their devices, the offers sent to them. No code, no key.
/// `ContactNotFound` once the contact is gone.
#[tauri::command]
pub async fn contacts_sheet(state: State<'_, AppState>, peer: String) -> AppResult<ContactSheet> {
    let contacts = state.core.contacts();
    let contact = contacts.contact(&peer).await?;
    let offers = contacts.outgoing_offers().await?;
    Ok(contact_view::build_sheet(
        &contact,
        &offers,
        contacts.available(),
    ))
}

/// The safety code of a contact, in groups, for the "Show" of its page. Big window only: it is read
/// when the person asks, shown, and dropped by the page as soon as it is hidden again.
#[tauri::command]
pub async fn contacts_safety_code(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
    peer: String,
) -> AppResult<Vec<String>> {
    history_only(&window)?;
    window
        .set_content_protected(true)
        .map_err(|_| AppError::new("error.internal"))?;
    let contact = state.core.contacts().contact(&peer).await?;
    Ok(contact.safety_code.groups())
}

/// The contacts, without their safety codes.
#[tauri::command]
pub async fn contacts_list(state: State<'_, AppState>) -> AppResult<Vec<Contact>> {
    let list = state.core.contacts().list().await?;
    Ok(list.into_iter().map(Contact::without_code).collect())
}

/// The contacts last sent to, most recent first, without their safety codes.
#[tauri::command]
pub async fn contacts_recent(state: State<'_, AppState>, limit: usize) -> AppResult<Vec<Contact>> {
    let list = state.core.contacts().recent(limit).await?;
    Ok(list.into_iter().map(Contact::without_code).collect())
}

/// One contact, without its safety code.
#[tauri::command]
pub async fn contacts_get(state: State<'_, AppState>, peer: String) -> AppResult<Contact> {
    Ok(state.core.contacts().contact(&peer).await?.without_code())
}

/// The offers sent, newest first. Empty while the contacts are not available.
#[tauri::command]
pub async fn contacts_outgoing_offers(state: State<'_, AppState>) -> AppResult<Vec<OutgoingOffer>> {
    Ok(state.core.contacts().outgoing_offers().await?)
}

/// The name this person presents in an exchange, `null` until one is set.
#[tauri::command]
pub async fn contacts_presented_name(state: State<'_, AppState>) -> AppResult<Option<String>> {
    Ok(state.core.contacts().presented_name().await?)
}

#[tauri::command]
pub async fn contacts_set_presented_name(
    state: State<'_, AppState>,
    name: String,
) -> AppResult<()> {
    Ok(state.core.contacts().set_presented_name(&name).await?)
}

/// Starts an exchange as the inviter: the view holds the code and, in person, the QR code. Big
/// window only.
#[tauri::command]
pub async fn contacts_start_invite(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
    mode: VerificationLevel,
) -> AppResult<ExchangeView> {
    history_only(&window)?;
    Ok(state.core.contacts().start_invite(mode).await?)
}

/// Joins the exchange of the person who shows a typed code or a pasted link (never a link that
/// opened by itself: the user pressed "Ajouter"). The input is wiped once read. Big window only.
#[tauri::command]
pub async fn contacts_join(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
    code_or_link: String,
    mode: VerificationLevel,
) -> AppResult<ExchangeView> {
    let input = Zeroizing::new(code_or_link);
    history_only(&window)?;
    Ok(state.core.contacts().join(&input, mode).await?)
}

/// The exchange as it is now. No network. Big window only (it holds the code).
#[tauri::command]
pub async fn contacts_exchange_view(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
    id: String,
) -> AppResult<ExchangeView> {
    history_only(&window)?;
    Ok(state.core.contacts().exchange_view(&id)?)
}

/// Waits (minutes at most) until the codes can be compared. Big window only (it brings the codes).
#[tauri::command]
pub async fn contacts_exchange_await_peer(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
    id: String,
) -> AppResult<ExchangePrompt> {
    history_only(&window)?;
    Ok(state.core.contacts().exchange_await_peer(&id).await?)
}

/// The user compared the codes and confirmed.
#[tauri::command]
pub async fn contacts_exchange_confirm(
    state: State<'_, AppState>,
    id: String,
    petname: Option<String>,
    full_code_compared: Option<bool>,
) -> AppResult<()> {
    let petname = petname.as_deref().and_then(contact_view::petname_submitted);
    Ok(state
        .core
        .contacts()
        .exchange_confirm(&id, petname.as_deref(), full_code_compared.unwrap_or(false))
        .await?)
}

/// Waits until the link is stored, and returns the contact (without its safety code).
#[tauri::command]
pub async fn contacts_exchange_await_done(
    state: State<'_, AppState>,
    id: String,
) -> AppResult<Contact> {
    Ok(state
        .core
        .contacts()
        .exchange_await_done(&id)
        .await?
        .without_code())
}

/// The user refused or left the screen. Safe at any time, with an id that is not there.
#[tauri::command]
pub async fn contacts_exchange_cancel(state: State<'_, AppState>, id: String) -> AppResult<()> {
    state.core.contacts().exchange_cancel(&id).await;
    Ok(())
}

/// Renames a contact. The name is cleaned like the core wants it (no control character, at most 255
/// bytes, trimmed); a blank one is refused before anything is sent.
#[tauri::command]
pub async fn contacts_rename(
    state: State<'_, AppState>,
    peer: String,
    petname: String,
) -> AppResult<Contact> {
    let Some(petname) = contact_view::petname_submitted(&petname) else {
        return Err(ContactFailure::Unexpected.into());
    };
    Ok(state
        .core
        .contacts()
        .rename(&peer, &petname)
        .await?
        .without_code())
}

#[tauri::command]
pub async fn contacts_set_favourite(
    state: State<'_, AppState>,
    peer: String,
    favourite: bool,
) -> AppResult<Contact> {
    Ok(state
        .core
        .contacts()
        .set_favourite(&peer, favourite)
        .await?
        .without_code())
}

#[tauri::command]
pub async fn contacts_refresh_all(state: State<'_, AppState>) -> AppResult<()> {
    Ok(state.core.contacts().refresh_all().await?)
}

#[tauri::command]
pub async fn contacts_refresh_devices(
    state: State<'_, AppState>,
    peer: String,
) -> AppResult<Contact> {
    Ok(state
        .core
        .contacts()
        .refresh_devices(&peer)
        .await?
        .without_code())
}

#[tauri::command]
pub async fn contacts_remove(state: State<'_, AppState>, peer: String) -> AppResult<()> {
    Ok(state.core.contacts().remove(&peer).await?)
}

#[tauri::command]
pub async fn contacts_block(state: State<'_, AppState>, peer: String) -> AppResult<()> {
    Ok(state.core.contacts().block(&peer).await?)
}

#[tauri::command]
pub async fn contacts_unblock(state: State<'_, AppState>, peer: String) -> AppResult<()> {
    Ok(state.core.contacts().unblock(&peer).await?)
}

/// The contacts the composer and the item menu may offer, without their safety codes: none while the
/// relay does not offer contacts (never in the demo of the real core).
async fn selectable_contacts(state: &AppState) -> AppResult<Vec<Contact>> {
    let contacts = state.core.contacts();
    if !contacts.available() {
        return Ok(Vec::new());
    }
    Ok(contacts
        .list()
        .await?
        .into_iter()
        .map(Contact::without_code)
        .collect())
}

/// What the "Recipient" control of the composer shows (`recipient.rs`, the rules of Android's
/// `RecipientLogic`): whether it is there, who is chosen now (a contact that went away is back to "My
/// devices", `gone`), and what the rest of the form does for them. The popover may read it: names and
/// nothing else, no code, no device.
#[tauri::command]
pub async fn recipient_state(
    state: State<'_, AppState>,
    peer: Option<String>,
    form: FormShape,
) -> AppResult<RecipientState> {
    let contacts = selectable_contacts(&state).await?;
    Ok(recipient::state(&contacts, peer.as_deref(), form))
}

/// The lines of the picker of a recipient for a search (`my_devices`: the composer's picker has the
/// "My devices" row, the one of an item has not; `hidden`: what is sent is hidden, a contact who cannot
/// read it is shown disabled).
#[tauri::command]
pub async fn recipient_picker(
    state: State<'_, AppState>,
    query: Option<String>,
    my_devices: bool,
    hidden: bool,
) -> AppResult<PickerModel> {
    let contacts = selectable_contacts(&state).await?;
    Ok(recipient::picker_model(
        &contacts,
        &query.unwrap_or_default(),
        my_devices,
        hidden,
    ))
}

/// Offers what the composer holds to a contact, who has to accept: queued like an item (the same
/// "Envoi dans 3 s · Annuler" window, then handed to the core). The title, the text (plain or
/// Markdown, never HTML), the link and the files: the rules of the control are applied again here (the
/// size limit of an item included), because the window is not trusted, and the core refuses the same
/// things. The expiry becomes a SUGGESTED keep time. Every path must be one Rust vouches for; one that
/// cannot be read, or that was pasted from a hidden item into a draft that is not hidden, refuses the
/// whole offer.
///
/// **Hidden content** goes hidden, only to a contact who can read it, and only once Windows Hello (or the
/// password of the account) said yes, each time: the window has asked for a confirmation that names the
/// contact, and the authentication, which the window cannot skip, is here.
#[tauri::command]
pub async fn send_to_contact(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    peer: String,
    input: DraftInput,
) -> AppResult<JobView> {
    ensure_can_send(&state)?;
    let contacts = selectable_contacts(&state).await?;
    if contacts.is_empty() && !state.core.contacts().available() {
        return Err(ContactFailure::Unavailable.into());
    }
    let recipient = Recipient::Contact(peer.clone());
    // Gone, blocked, suspended, not ready or unable to read hidden content: nothing is sent, and the
    // window says why.
    if let Some(failure) = recipient::refusal(&contacts, &peer, input.secret) {
        return Err(failure.into());
    }
    // "After reading" means nothing for a contact: no screen offers it, and the core never sends it.
    if input.secret && input.expiry == expiry::ExpiryChoice::AfterFirstRead {
        return Err(ContactFailure::HiddenNotAllowed.into());
    }
    let message = contacts::offer_message(&input)?;
    // The limit of an item, refused at the click as for the person's own devices (`draft.rs`), so
    // that it never fails after the cancellation delay.
    if !message.fits_payload() {
        return Err(AppError::new("error.payload_too_large"));
    }
    let rules = recipient::rules(
        &recipient,
        input.secret,
        FormShape {
            has_text: !message.is_empty(),
            has_files: !input.attachments.is_empty(),
            secret: input.secret,
        },
    );
    if !rules.can_send {
        return Err(AppError::new("error.empty_draft"));
    }
    // The window is not trusted for the expiry either: one a contact is not offered is "Jamais".
    let expiry = if rules.expiry_options.contains(&input.expiry) {
        input.expiry
    } else {
        expiry::default_choice()
    };
    let keep_secs = recipient::keep_secs(&recipient, expiry);
    let registry = state.paths.clone();
    let declared = input.attachments;
    let secret = input.secret;
    let files = blocking(move || contacts::offer_files(&registry, &declared, secret)).await??;
    if secret {
        unlock::confirm_hidden_send(&app, owner_of(&window)).await?;
    }
    Ok(state
        .queue
        .enqueue_offer(peer, files, message, keep_secs, secret))
}

/// The "Sent to contacts" section of the feed for its filter and search: the offers sent, newest first,
/// each with the name this person gives the recipient now. Empty while the contacts are not available
/// and while the feed is filtered or searched (`sent_offers.rs`).
#[tauri::command]
pub async fn contacts_sent_view(
    state: State<'_, AppState>,
    filter: Option<ItemFilter>,
    query: Option<String>,
) -> AppResult<SentOffersView> {
    let filter = filter.unwrap_or_default();
    let query = query.unwrap_or_default();
    let contacts = state.core.contacts();
    if !contacts.available() || !sent_offers::accepts_feed(filter, &query) {
        return Ok(SentOffersView { rows: Vec::new() });
    }
    let (offers, list) = (contacts.outgoing_offers().await?, contacts.list().await?);
    Ok(sent_offers::view(true, &offers, &list, filter, &query))
}

/// Queues an item of the feed for a contact (its title, text, link and files), who has to accept: the same 3 s
/// undo window as every send (the job bar offers "Annuler", `cancel_job`), then the offer is handed to the core
/// (and can be withdrawn from "Sent to contacts" until the contact answers). Whether the item is hidden is read
/// from the core, never said by the window; a hidden one goes as [`send_to_contact`] says. Safe against a double
/// click: the same item to the same contact comes back as the job that is there.
#[tauri::command]
pub async fn contacts_send_item(
    app: AppHandle,
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    peer: String,
    item_id: String,
) -> AppResult<JobView> {
    let item = state.core.get_item(&item_id).await?;
    if item.read_policy != ReadPolicy::Normal {
        return Err(ContactFailure::HiddenNotAllowed.into());
    }
    if item.secret {
        let contacts = selectable_contacts(&state).await?;
        if let Some(failure) = recipient::refusal(&contacts, &peer, true) {
            return Err(failure.into());
        }
        unlock::confirm_hidden_send(&app, owner_of(&window)).await?;
    }
    Ok(state.queue.enqueue_forward(peer, item_id, item.secret))
}

#[tauri::command]
pub async fn contacts_withdraw_offer(
    state: State<'_, AppState>,
    offer_id: String,
) -> AppResult<()> {
    Ok(state.core.contacts().withdraw(&offer_id).await?)
}

#[tauri::command]
pub async fn contacts_dismiss_offer(state: State<'_, AppState>, offer_id: String) -> AppResult<()> {
    Ok(state.core.contacts().dismiss_offer(&offer_id).await?)
}

/// Reads the inbox (a "refresh" gesture). No file is downloaded.
#[tauri::command]
pub async fn contacts_sync_inbox(state: State<'_, AppState>) -> AppResult<InboxReport> {
    Ok(state.core.contacts().sync_inbox().await?)
}

// The requests (`crate::request_view`): the Requests screen and its answers. What a request holds (who asks,
// the names and sizes of the files) is content: every command that carries it is for the big window only. The
// popover may know a count, nothing else. An answer fails with the recipient's sentence, not the sender's.

/// How many requests wait for an answer: a count, nothing else (for the popover and the banner). Zero while
/// the contacts are not available.
#[tauri::command]
pub async fn contacts_pending_count(state: State<'_, AppState>) -> AppResult<usize> {
    let contacts = state.core.contacts();
    if !contacts.available() {
        return Ok(0);
    }
    Ok(request_view::pending_count(
        &contacts
            .requests()
            .await
            .map_err(request_view::request_error)?,
    ))
}

/// The Requests screen: the open requests newest first (the first pending one expanded, or `chosen`), the
/// answered ones, the counts. Big window only.
#[tauri::command]
pub async fn contacts_requests_view(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
    chosen: Option<String>,
) -> AppResult<RequestsView> {
    history_only(&window)?;
    request_view::view(state.core.contacts(), chosen.as_deref())
        .await
        .map_err(request_view::request_error)
}

/// The person looks at the Requests screen: the toast that announced a request goes.
#[tauri::command]
pub async fn contacts_requests_seen(window: tauri::WebviewWindow) -> AppResult<()> {
    history_only(&window)?;
    blocking(|| notify::remove(notify::REQUESTS_TAG)).await?;
    Ok(())
}

/// Accepts a request: its files become an item (its id comes back). `keep` is the box "Keep them for ...
/// only": it counts only if the sender suggested a keep time. Nothing the card would not allow is sent.
#[tauri::command]
pub async fn contacts_request_accept(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
    offer_id: String,
    keep: bool,
) -> AppResult<String> {
    history_only(&window)?;
    request_view::accept(state.core.contacts(), &offer_id, keep)
        .await
        .map_err(request_view::request_error)
}

/// Refuses a request: the sender reads "not accepted" and nothing else.
#[tauri::command]
pub async fn contacts_request_refuse(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
    offer_id: String,
) -> AppResult<()> {
    history_only(&window)?;
    request_view::refuse(state.core.contacts(), &offer_id)
        .await
        .map_err(request_view::request_error)
}

/// Refuses the request, then blocks its sender. The window asks first.
#[tauri::command]
pub async fn contacts_request_block(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
    offer_id: String,
) -> AppResult<()> {
    history_only(&window)?;
    request_view::block(state.core.contacts(), &offer_id)
        .await
        .map_err(request_view::request_error)
}

/// Forgets an answered request.
#[tauri::command]
pub async fn contacts_request_dismiss(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
    offer_id: String,
) -> AppResult<()> {
    history_only(&window)?;
    request_view::dismiss(state.core.contacts(), &offer_id)
        .await
        .map_err(request_view::request_error)
}

/// Where an item came from, `null` for an item that came from no contact.
#[tauri::command]
pub async fn contacts_item_provenance(
    state: State<'_, AppState>,
    item_id: String,
) -> AppResult<Option<Provenance>> {
    Ok(state.core.contacts().item_provenance(&item_id).await?)
}

// "Add a contact" and "Verify again" (`crate::add_contact`): the course lives in Rust, the window
// sends its clicks and reads the view. Every one of these commands is for the big window only: the
// view holds the codes (the code to show, the QR code, the 6 digits, the 20 digits).

/// Starts a fresh flow, from the first step (ending any that was going). `reverify_peer`: the contact
/// to verify again.
#[tauri::command]
pub async fn contacts_add_open(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
    reverify_peer: Option<String>,
) -> AppResult<()> {
    history_only(&window)?;
    window
        .set_content_protected(true)
        .map_err(|_| AppError::new("error.internal"))?;
    state.contact_flow.open(reverify_peer);
    Ok(())
}

/// Where the flow is, with the codes it shows.
#[tauri::command]
pub async fn contacts_add_state(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
) -> AppResult<AddContactView> {
    history_only(&window)?;
    Ok(state.contact_flow.view())
}

#[tauri::command]
pub async fn contacts_add_select_mode(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
    mode: VerificationLevel,
) -> AppResult<()> {
    history_only(&window)?;
    state.contact_flow.select_mode(mode);
    Ok(())
}

#[tauri::command]
pub async fn contacts_add_continue(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
) -> AppResult<()> {
    history_only(&window)?;
    state.contact_flow.continue_from_mode();
    Ok(())
}

#[tauri::command]
pub async fn contacts_add_save_name(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
    name: String,
) -> AppResult<()> {
    history_only(&window)?;
    state.contact_flow.save_presented_name(&name);
    Ok(())
}

#[tauri::command]
pub async fn contacts_add_live_call(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
) -> AppResult<()> {
    history_only(&window)?;
    state.contact_flow.confirm_live_call();
    Ok(())
}

#[tauri::command]
pub async fn contacts_add_show_code(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
) -> AppResult<()> {
    history_only(&window)?;
    state.contact_flow.show_my_code();
    Ok(())
}

#[tauri::command]
pub async fn contacts_add_enter_code(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
) -> AppResult<()> {
    history_only(&window)?;
    state.contact_flow.enter_code();
    Ok(())
}

/// The code typed or pasted by the person, once they pressed "Connect". Wiped once read.
#[tauri::command]
pub async fn contacts_add_submit_code(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
    code: String,
) -> AppResult<()> {
    let code = Zeroizing::new(code);
    history_only(&window)?;
    state.contact_flow.submit_code(code);
    Ok(())
}

/// "Identical": the name this person gives the contact, and their tick on "I compared all 20 digits".
#[tauri::command]
pub async fn contacts_add_confirm(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
    petname: String,
    full_code_compared: Option<bool>,
) -> AppResult<()> {
    history_only(&window)?;
    state
        .contact_flow
        .confirm(&petname, full_code_compared.unwrap_or(false));
    Ok(())
}

/// "Different": the codes do not match.
#[tauri::command]
pub async fn contacts_add_different(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
) -> AppResult<()> {
    history_only(&window)?;
    state.contact_flow.different();
    Ok(())
}

/// One step back, closing an open exchange. `false`: nowhere to go back to, the window leaves.
#[tauri::command]
pub async fn contacts_add_back(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
) -> AppResult<bool> {
    history_only(&window)?;
    Ok(state.contact_flow.back())
}

#[tauri::command]
pub async fn contacts_add_retry(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
) -> AppResult<()> {
    history_only(&window)?;
    state.contact_flow.retry();
    Ok(())
}

/// The screen is left (the tab changed, "Cancel", "Close"): the exchange is closed at the relay and
/// what the flow held is dropped. Safe at any time.
#[tauri::command]
pub async fn contacts_add_close(
    state: State<'_, AppState>,
    window: tauri::WebviewWindow,
) -> AppResult<()> {
    history_only(&window)?;
    state.contact_flow.abort();
    Ok(())
}

// ---------------------------------------------------------------- windows

#[tauri::command]
pub async fn set_pinned(state: State<'_, AppState>, pinned: bool) -> AppResult<()> {
    state.pinned.store(pinned, Ordering::Relaxed);
    Ok(())
}

#[tauri::command]
pub async fn hide_popover(app: AppHandle) -> AppResult<()> {
    popover::hide_popover(&app);
    Ok(())
}

#[tauri::command]
pub async fn open_window(app: AppHandle, tab: Option<String>) -> AppResult<()> {
    popover::open_history(&app, tab.as_deref());
    Ok(())
}

#[tauri::command]
pub async fn quit_app(app: AppHandle) -> AppResult<()> {
    app.exit(0);
    Ok(())
}

// ---------------------------------------------------------------- updates (updater.rs)

/// Where the self-update is (also pushed by the `update-changed` event).
#[tauri::command]
pub fn update_state(app: AppHandle) -> updater::UpdateView {
    updater::view(&app)
}

/// "Rechercher des mises à jour": looks now, whatever the setting says, and downloads what it
/// finds. Answers when that is over; the windows follow it through `update-changed`.
#[tauri::command]
pub async fn update_check_now(app: AppHandle) -> updater::UpdateView {
    updater::check(&app).await;
    updater::view(&app)
}

/// "Installer et redémarrer": the only way an update is installed.
#[tauri::command]
pub async fn update_install(app: AppHandle) -> AppResult<()> {
    updater::install(&app).await
}

/// "Plus tard" on the banner.
#[tauri::command]
pub fn update_dismiss(app: AppHandle) {
    updater::dismiss(&app);
}

#[tauri::command]
pub async fn set_update_check(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> AppResult<Settings> {
    // A choice made in the settings answers the suggestion too: it must not come back later.
    let settings = state.update_settings(|s| {
        s.update_check = enabled;
        s.update_prompt_answered = true;
    })?;
    use tauri::Emitter;
    let _ = app.emit(updater::CHANGED_EVENT, updater::view(&app));
    Ok(settings)
}

/// The one-time suggestion "Garder Tomi à jour ?": « Activer » (`enable`) turns the automatic check
/// on and looks right away, « Pas maintenant » leaves it off. Either way the question is answered and
/// never comes back by itself (the Settings group stays).
#[tauri::command]
pub async fn update_prompt_answer(
    app: AppHandle,
    state: State<'_, AppState>,
    enable: bool,
) -> AppResult<Settings> {
    let settings = state.update_settings(|s| {
        s.update_prompt_answered = true;
        if enable {
            s.update_check = true;
        }
    })?;
    use tauri::Emitter;
    let _ = app.emit(updater::CHANGED_EVENT, updater::view(&app));
    if enable {
        let app = app.clone();
        tauri::async_runtime::spawn(async move { updater::check(&app).await });
    }
    Ok(settings)
}

// ---------------------------------------------------------------- demo (fake core only)

/// Simulates an item arriving from another device. Only meaningful with the fake core; debug
/// builds only (not compiled in a release).
#[cfg(debug_assertions)]
#[tauri::command]
pub async fn demo_receive(state: State<'_, AppState>, kind: String) -> AppResult<()> {
    let fake = state
        .fake
        .as_ref()
        .ok_or_else(|| AppError::new("error.not_demo"))?;
    let item = demo_item(fake.other_device(), &kind)?;
    fake.inject_incoming(item);
    Ok(())
}

#[cfg(any(test, debug_assertions))]
pub fn demo_item(source: crate::model::DeviceRef, kind: &str) -> AppResult<Item> {
    let now = now_ms();
    let mut item = Item {
        id: uuid::Uuid::new_v4().to_string(),
        title: None,
        text: None,
        url: None,
        attachments: vec![],
        secret: false,
        source_device: source,
        created_at: now,
        // Nothing expires by default (owner decision). Some demo items below show an
        // explicit choice.
        expires_at: None,
        read_policy: ReadPolicy::Normal,
        read: false,
        outgoing: false,
        imported: false,
        delivery: vec![],
        source_format: None,
        unreadable: false,
        unreadable_reason: None,
        pinned: false,
        pinned_at: None,
        archived: false,
        archived_at: None,
        provenance: None,
    };
    let text = |plain: &str, md: Option<&str>| TextBody {
        plain: plain.to_string(),
        html: None,
        markdown: md.map(str::to_string),
    };
    match kind {
        "link" => {
            item.url = Some("https://tauri.app/fr/".into());
            item.title = Some("Tauri 2".into());
        }
        "text" => item.text = Some(text("42 rue des Lilas, 12000 Rodez", None)),
        "markdown" => {
            let md = "# Courses\n\n- **Pain**\n- Lait\n- `Café`\n\n> Penser au *ticket* de caisse.";
            item.text = Some(text(md, Some(md)));
            item.source_format = Some(SourceFormat::Markdown);
            // An explicit duration, to show what the countdown looks like.
            item.expires_at = Some(now + 7 * 24 * 3_600_000);
        }
        "secret" => {
            // Hidden: the title is part of the secret, like the text.
            item.secret = true;
            item.title = Some("Wi-Fi invités".into());
            item.text = Some(text("correct-horse-battery", None));
        }
        // An item that cannot be read (kept, never deleted): nothing of it is known but its
        // sender and the reason, which picks the sentence of the card and of the toast.
        "unreadable_update" => {
            item.unreadable = true;
            item.unreadable_reason = Some(UnreadableReason::UpdateRequired);
        }
        "unreadable_other" => {
            item.unreadable = true;
            item.unreadable_reason = Some(UnreadableReason::Other);
        }
        _ => return Err(AppError::new("error.not_demo")),
    }
    Ok(item)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::DeviceRef;

    #[test]
    fn percent_decode_handles_utf8_and_stray_percent() {
        assert_eq!(percent_decode("caf%C3%A9.png"), "café.png");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("a%zzb"), "a%zzb");
    }

    #[test]
    fn code_files_are_decoded_with_the_limits_of_the_code_screen() {
        assert_eq!(decode_code(b"fn main() {}").unwrap(), "fn main() {}");
        // A UTF-8 byte order mark is dropped, a bad sequence is replaced, not refused.
        assert_eq!(decode_code(b"\xEF\xBB\xBFabc").unwrap(), "abc");
        assert_eq!(decode_code(b"a\xFFb").unwrap(), "a\u{FFFD}b");
        assert_eq!(decode_code(b"a\0b").unwrap_err().code, "error.code_binary");
        let big = vec![b'a'; CODE_MAX_BYTES as usize + 1];
        assert_eq!(decode_code(&big).unwrap_err().code, "error.code_too_large");
        assert!(decode_code(&big[..CODE_MAX_BYTES as usize]).is_ok());
    }

    #[test]
    fn the_image_type_comes_from_the_bytes_and_svg_is_refused() {
        let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0];
        let url = image_data_url(&png).unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
        let svg = b"<svg xmlns='http://www.w3.org/2000/svg'></svg>";
        assert_eq!(image_data_url(svg).unwrap_err().code, "error.image");
        assert_eq!(
            image_data_url(b"not an image").unwrap_err().code,
            "error.image"
        );
    }

    #[test]
    fn demo_items_cover_each_kind_and_reject_unknown() {
        let src = DeviceRef {
            id: "d".into(),
            name: "Pixel".into(),
        };
        for k in [
            "link",
            "text",
            "markdown",
            "secret",
            "unreadable_update",
            "unreadable_other",
        ] {
            assert!(demo_item(src.clone(), k).is_ok(), "{k}");
        }
        assert!(demo_item(src, "bogus").is_err());
    }

    #[test]
    fn the_demo_offers_both_unreadable_reasons() {
        let src = DeviceRef {
            id: "d".into(),
            name: "Pixel".into(),
        };
        let update = demo_item(src.clone(), "unreadable_update").unwrap();
        assert!(update.unreadable && update.text.is_none() && update.url.is_none());
        assert_eq!(
            update.unreadable_reason,
            Some(UnreadableReason::UpdateRequired)
        );
        let other = demo_item(src, "unreadable_other").unwrap();
        assert!(other.unreadable);
        assert_eq!(other.unreadable_reason, Some(UnreadableReason::Other));
    }

    #[test]
    fn demo_items_do_not_expire_by_default_secrets_included() {
        let src = DeviceRef {
            id: "d".into(),
            name: "Pixel".into(),
        };
        for k in ["link", "text", "secret"] {
            let item = demo_item(src.clone(), k).unwrap();
            assert_eq!(item.expires_at, None, "{k}");
            assert_eq!(item.read_policy, ReadPolicy::Normal, "{k}");
        }
        // One example shows an explicit duration.
        assert!(demo_item(src, "markdown").unwrap().expires_at.is_some());
    }
}
