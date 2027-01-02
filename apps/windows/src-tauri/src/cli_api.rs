//! What a request of the `tomi` command-line tool asks, and what the app answers.
//!
//! Pure: no pipe, no window. [`handle_line`] takes the bytes of one request and a [`CliHost`], the
//! few things of the app it needs, and returns the response. `cli_server.rs` carries the bytes over
//! the named pipe; the tests here use a stand-in host.
//!
//! The channel is write-only (`tomi-cli-protocol`): a request can only queue an item or ask for
//! the status, and a response never carries any content. An item goes through exactly the path of
//! the composer: the same checks (`ingest::validate_attachments`, `draft::build_draft`), the same
//! queue with its cancellation window.

use std::path::{Component, Path};

use async_trait::async_trait;
use tomi_cli_protocol::{
    parse_request, Command, ErrorCode, ErrorInfo, Request, Response, SentInfo, StatusInfo,
};

use crate::core_api::{CoreStatus, SpaceState};
use crate::detect::{self, ContentKind};
use crate::draft::{self, DraftInput, TextInput};
use crate::error::AppError;
use crate::expiry;
use crate::ingest;
use crate::limits::{RejectReason, Rejection};
use crate::model::{Attachment, ItemDraft, SourceFormat};
use crate::paths::PathRegistry;
use crate::queue::{JobView, SEND_DELAY};

/// What the dispatch needs of the app.
#[async_trait]
pub trait CliHost: Send + Sync {
    /// The command line is turned on in the settings.
    fn enabled(&self) -> bool;
    fn app_version(&self) -> String;
    fn core_status(&self) -> CoreStatus;
    /// Designates the files like "Envoyer vers" does, then describes them from the disk exactly as
    /// `send_draft` does for a draft. Refuses the lot if one is not acceptable.
    async fn prepare_files(
        &self,
        paths: Vec<String>,
        with_thumbnails: bool,
    ) -> Result<Vec<Attachment>, ErrorInfo>;
    fn enqueue(&self, draft: ItemDraft) -> JobView;
    fn now_ms(&self) -> i64;
}

/// One request, as the bytes of its line, to its response.
pub async fn handle_line(host: &dyn CliHost, line: &[u8]) -> Response {
    // Off means off, whatever the request is: it is not even read.
    if !host.enabled() {
        return disabled();
    }
    match parse_request(line) {
        Ok(request) => handle(host, request).await,
        Err(e) => Response::failure(e),
    }
}

fn disabled() -> Response {
    Response::failure(ErrorInfo::new(
        ErrorCode::Disabled,
        "The command line is turned off in Tomi's settings.",
    ))
}

pub async fn handle(host: &dyn CliHost, request: Request) -> Response {
    if !host.enabled() {
        return disabled();
    }
    match request.cmd {
        Command::Status => status(host),
        Command::Send => send(host, request).await,
    }
}

fn status(host: &dyn CliHost) -> Response {
    let status = host.core_status();
    Response::status(StatusInfo {
        app_version: host.app_version(),
        paired: status.paired,
        can_send: cannot_send(&status).is_none(),
    })
}

/// Why this PC cannot send now: the same three checks as `send_draft`.
fn cannot_send(status: &CoreStatus) -> Option<ErrorInfo> {
    if status.unavailable.is_some() {
        return Some(ErrorInfo::new(
            ErrorCode::StorageUnavailable,
            "Tomi cannot open its local store on this PC.",
        ));
    }
    if !status.paired {
        return Some(ErrorInfo::new(
            ErrorCode::NotPaired,
            "This PC does not belong to a space yet.",
        ));
    }
    if status.space != SpaceState::Active {
        return Some(ErrorInfo::new(
            ErrorCode::Blocked,
            "Your space cannot be used from this PC for now (open Tomi to see why).",
        ));
    }
    None
}

async fn send(host: &dyn CliHost, request: Request) -> Response {
    if let Some(e) = cannot_send(&host.core_status()) {
        return Response::failure(e);
    }
    if let Err(e) = request.check_shape() {
        return Response::failure(e);
    }
    if let Err(e) = check_paths(&request.files) {
        return Response::failure(e);
    }
    let attachments = if request.files.is_empty() {
        Vec::new()
    } else {
        match host
            .prepare_files(request.files.clone(), !request.secret)
            .await
        {
            Ok(a) => a,
            Err(e) => return Response::failure(e),
        }
    };
    let input = draft_input(&request, attachments);
    let draft = match draft::build_draft(input, host.now_ms()) {
        Ok(d) => d,
        Err(e) => return Response::failure(app_error_info(&e)),
    };
    let job = host.enqueue(draft);
    Response::sent(SentInfo {
        id: job.id,
        secret: job.secret,
        has_text: job.has_text,
        has_url: job.has_url,
        files: job.file_count,
        send_in_secs: SEND_DELAY.as_secs() as u32,
    })
}

/// A path the tool names must be absolute and free of `..`: the app does not guess a working
/// directory, and (like `PathRegistry`) it never follows a path that climbs.
fn check_paths(files: &[String]) -> Result<(), ErrorInfo> {
    for file in files {
        let path = Path::new(file);
        if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(ErrorInfo::new(
                ErrorCode::BadFile,
                "File paths must be absolute, without `..`.",
            ));
        }
    }
    Ok(())
}

/// What the composer would have built for this text and these files. The expiry is the default
/// ("Never", secrets included). A hidden item is its text alone: no link split off, no rich flavour.
/// The title asked for wins over the one a "Title link" text carries, as in the composer.
fn draft_input(request: &Request, attachments: Vec<Attachment>) -> DraftInput {
    let plain = request.text.clone().filter(|t| !t.trim().is_empty());
    let mut title = request.title.as_deref().map(|t| t.trim().to_string());
    let (mut url, mut text, mut source_format) = (None, None, None);
    if let Some(plain) = plain {
        if request.secret {
            text = Some(plain);
        } else {
            let found = detect::detect(&plain, None, &[]);
            match found.kind {
                // A lone link (or "Title link") is a link item when it travels without files.
                ContentKind::Link if attachments.is_empty() => {
                    url = found.url;
                    title = title.or(found.title);
                }
                _ => {
                    text = Some(plain);
                    source_format = Some(found.source_format.unwrap_or(SourceFormat::Plain));
                }
            }
        }
    }
    DraftInput {
        title,
        url,
        text: text.map(|plain| TextInput {
            plain,
            html: None,
            markdown: None,
        }),
        attachments,
        secret: request.secret,
        expiry: expiry::default_choice(),
        source_format,
    }
}

/// A refusal of the app as one the tool can show. Nothing of the item's content in it.
pub fn app_error_info(e: &AppError) -> ErrorInfo {
    let (code, message) = match e.code.as_str() {
        "error.empty_draft" => (ErrorCode::Empty, "There is nothing to send."),
        "error.title_too_long" | "error.payload_too_large" | "error.item_too_large" => (
            ErrorCode::TooLarge,
            "The item is too large (the text and the details of an item hold 1 MB at most, an item 100 MB).",
        ),
        "error.file_too_large" => (
            ErrorCode::TooLarge,
            "A file is larger than the limit of one file.",
        ),
        "error.too_large_for_relay" => (
            ErrorCode::TooLarge,
            "The files are too large or too many for your relay, which takes less than Tomi.",
        ),
        "error.attachment_missing" => (
            ErrorCode::BadFile,
            "A file is missing, is not a regular file, or cannot be sent.",
        ),
        "error.invalid_url" => (ErrorCode::Rejected, "The link is not a valid web address."),
        "error.after_read_with_files" => (
            ErrorCode::Rejected,
            "A hidden item with files cannot disappear after reading.",
        ),
        "error.storage" => (
            ErrorCode::StorageUnavailable,
            "Tomi cannot open its local store on this PC.",
        ),
        "error.not_paired" => (
            ErrorCode::NotPaired,
            "This PC does not belong to a space yet.",
        ),
        "error.blocked" => (
            ErrorCode::Blocked,
            "Your space cannot be used from this PC for now (open Tomi to see why).",
        ),
        _ => (ErrorCode::Rejected, "Tomi refused the item."),
    };
    ErrorInfo::new(code, message)
}

/// A file the limits refuse, with its name (the person gave it: it is theirs to read back).
pub fn refusal_info(r: &Rejection) -> ErrorInfo {
    match r.reason {
        RejectReason::TooLarge => ErrorInfo::new(
            ErrorCode::TooLarge,
            format!(
                "`{}` is larger than {} MB, the limit of one file.",
                r.name,
                crate::limits::max_file_mb()
            ),
        ),
        RejectReason::ItemTotalExceeded => ErrorInfo::new(
            ErrorCode::TooLarge,
            format!("`{}` would take the item over 100 MB.", r.name),
        ),
        RejectReason::TooMany => ErrorInfo::new(ErrorCode::TooLarge, "Too many files in one item."),
        RejectReason::NotAFile => ErrorInfo::new(
            ErrorCode::BadFile,
            format!("`{}` is not a file Tomi can send.", r.name),
        ),
    }
}

/// The files of a `send`, designated, checked against the limits and described in a single pass.
/// Blocking (reads metadata and, when `with_thumbnails` is `true`, thumbnails). Any file refused
/// refuses the whole item.
pub fn prepare_files_blocking(
    registry: &PathRegistry,
    paths: &[String],
    with_thumbnails: bool,
) -> Result<Vec<Attachment>, ErrorInfo> {
    for p in paths {
        registry.register_user_file(Path::new(p));
    }
    let check = ingest::check_paths(paths, 0, 0);
    if let Some(r) = check.rejected.first() {
        return Err(refusal_info(r));
    }
    paths
        .iter()
        .map(|p| {
            let path = Path::new(p);
            if !registry.is_sendable(path) {
                return Err(app_error_info(&AppError::new("error.attachment_missing")));
            }
            crate::files::describe_with(path, with_thumbnails)
                .map_err(|_| app_error_info(&AppError::new("error.attachment_missing")))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    use crate::limits::DEFAULT_MAX_FILE_BYTES;
    use crate::queue::JobState;

    struct Host {
        enabled: bool,
        status: CoreStatus,
        registry: PathRegistry,
        queued: Mutex<Vec<ItemDraft>>,
        _dir: tempfile::TempDir,
    }

    impl Host {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let staging = dir.path().join("staging");
            std::fs::create_dir_all(&staging).unwrap();
            Self {
                enabled: true,
                status: CoreStatus {
                    paired: true,
                    space: SpaceState::Active,
                    unavailable: None,
                },
                registry: PathRegistry::new(&staging),
                queued: Mutex::new(Vec::new()),
                _dir: dir,
            }
        }

        fn file(&self, name: &str, bytes: &[u8]) -> String {
            let p = self._dir.path().join(name);
            std::fs::write(&p, bytes).unwrap();
            p.to_string_lossy().into_owned()
        }

        fn drafts(&self) -> Vec<ItemDraft> {
            self.queued.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl CliHost for Host {
        fn enabled(&self) -> bool {
            self.enabled
        }
        fn app_version(&self) -> String {
            "9.9.9".into()
        }
        fn core_status(&self) -> CoreStatus {
            self.status.clone()
        }
        async fn prepare_files(
            &self,
            paths: Vec<String>,
            with_thumbnails: bool,
        ) -> Result<Vec<Attachment>, ErrorInfo> {
            prepare_files_blocking(&self.registry, &paths, with_thumbnails)
        }
        fn enqueue(&self, draft: ItemDraft) -> JobView {
            let view = JobView {
                id: "job-1".into(),
                secret: draft.secret,
                has_text: draft.text.is_some(),
                has_url: draft.url.is_some(),
                file_count: draft.attachments.len(),
                kind: crate::queue::JobKind::Item,
                state: JobState::Pending { send_at: 0 },
            };
            self.queued.lock().unwrap().push(draft);
            view
        }
        fn now_ms(&self) -> i64 {
            1_700_000_000_000
        }
    }

    async fn ask(host: &Host, request: Request) -> Response {
        handle_line(host, &request.to_line()).await
    }

    fn code(r: &Response) -> ErrorCode {
        assert!(!r.ok, "expected a refusal: {r:?}");
        r.error.as_ref().unwrap().code
    }

    #[tokio::test]
    async fn status_tells_if_the_app_can_send() {
        let host = Host::new();
        let r = ask(&host, Request::status()).await;
        let s = r.status.unwrap();
        assert!(s.paired && s.can_send);
        assert_eq!(s.app_version, "9.9.9");

        let mut host = Host::new();
        host.status.space = SpaceState::Revoked;
        let s = ask(&host, Request::status()).await.status.unwrap();
        assert!(s.paired && !s.can_send);
        host.status.paired = false;
        let s = ask(&host, Request::status()).await.status.unwrap();
        assert!(!s.paired && !s.can_send);
    }

    #[tokio::test]
    async fn off_means_off_for_everything_even_garbage() {
        let mut host = Host::new();
        host.enabled = false;
        for line in [
            Request::status().to_line(),
            Request::send(false, Some("x".into()), vec![]).to_line(),
            b"garbage\n".to_vec(),
        ] {
            assert_eq!(code(&handle_line(&host, &line).await), ErrorCode::Disabled);
        }
        assert!(host.drafts().is_empty());
    }

    #[tokio::test]
    async fn garbage_is_a_bad_request_and_queues_nothing() {
        let host = Host::new();
        for line in [
            &b""[..],
            b"{",
            b"[1]",
            b"\xff\x00",
            b"{\"v\":1,\"cmd\":\"read\"}",
        ] {
            assert_eq!(code(&handle_line(&host, line).await), ErrorCode::BadRequest);
        }
        let r = handle_line(&host, b"{\"v\":7,\"cmd\":\"status\"}").await;
        assert_eq!(code(&r), ErrorCode::UnsupportedVersion);
        assert!(host.drafts().is_empty());
    }

    #[tokio::test]
    async fn a_text_is_queued_as_the_composer_would() {
        let host = Host::new();
        let r = ask(
            &host,
            Request::send(false, Some("just a note".into()), vec![]),
        )
        .await;
        let sent = r.sent.unwrap();
        assert_eq!(sent.id, "job-1");
        assert!(sent.has_text && !sent.has_url && !sent.secret);
        assert_eq!(sent.send_in_secs, 3);
        let d = &host.drafts()[0];
        assert_eq!(d.text.as_ref().unwrap().plain, "just a note");
        assert_eq!(d.source_format, Some(SourceFormat::Plain));
        assert_eq!(d.expires_at, None);
    }

    #[tokio::test]
    async fn markdown_and_links_are_recognised_like_in_the_composer() {
        let host = Host::new();
        ask(
            &host,
            Request::send(false, Some("# Title\n\n- one\n- two".into()), vec![]),
        )
        .await;
        ask(
            &host,
            Request::send(false, Some("Docs https://example.org/a".into()), vec![]),
        )
        .await;
        let drafts = host.drafts();
        assert_eq!(drafts[0].source_format, Some(SourceFormat::Markdown));
        assert!(drafts[0].html_free());
        assert_eq!(drafts[1].url.as_deref(), Some("https://example.org/a"));
        assert_eq!(drafts[1].title.as_deref(), Some("Docs"));
        assert!(drafts[1].text.is_none());
    }

    #[tokio::test]
    async fn a_secret_is_its_text_alone() {
        let host = Host::new();
        // A lone link, as a secret, stays text: the value to hide is the text.
        let r = ask(
            &host,
            Request::send(true, Some("https://example.org/reset?t=abc".into()), vec![]),
        )
        .await;
        assert!(r.sent.unwrap().secret);
        let d = &host.drafts()[0];
        assert!(d.secret && d.url.is_none() && d.title.is_none());
        let t = d.text.as_ref().unwrap();
        assert_eq!(t.plain, "https://example.org/reset?t=abc");
        assert!(t.html.is_none() && t.markdown.is_none());
        assert_eq!(d.source_format, None);
    }

    #[tokio::test]
    async fn the_title_asked_for_is_kept_on_every_kind_of_item() {
        let host = Host::new();
        let file = host.file("a.txt", b"x");
        let sends = [
            Request::send(true, Some("p4ss".into()), vec![]),
            Request::send(false, Some("just a note".into()), vec![]),
            Request::send(false, Some("Docs https://example.org/a".into()), vec![]),
            Request::send(false, Some("https://example.org/a".into()), vec![]),
            Request::send(true, None, vec![file]),
        ];
        for request in sends {
            let r = ask(&host, request.with_title(Some(" Mine ".into()))).await;
            assert!(r.sent.is_some(), "{r:?}");
        }
        let drafts = host.drafts();
        assert!(drafts.iter().all(|d| d.title.as_deref() == Some("Mine")));
        assert!(drafts[0].secret && drafts[0].url.is_none());
        assert_eq!(drafts[0].text.as_ref().unwrap().plain, "p4ss");
        assert_eq!(drafts[2].url.as_deref(), Some("https://example.org/a"));
        assert!(drafts[4].secret && drafts[4].attachments.len() == 1);
    }

    #[tokio::test]
    async fn a_title_the_tool_should_have_refused_is_refused_by_the_app_too() {
        let host = Host::new();
        let request =
            Request::send(false, Some("x".into()), vec![]).with_title(Some("a\nb".into()));
        assert_eq!(code(&ask(&host, request).await), ErrorCode::Rejected);
        assert!(host.drafts().is_empty());
        assert_eq!(
            tomi_cli_protocol::MAX_TITLE_CHARS,
            crate::draft::MAX_TITLE_CHARS
        );
    }

    #[tokio::test]
    async fn files_are_designated_described_and_queued() {
        let host = Host::new();
        let a = host.file("a.txt", b"hello");
        let b = host.file("b.bin", &[0u8; 2048]);
        let r = ask(
            &host,
            Request::send(false, Some("caption".into()), vec![a, b]),
        )
        .await;
        let sent = r.sent.unwrap();
        assert_eq!(sent.files, 2);
        assert!(sent.has_text);
        let d = &host.drafts()[0];
        assert_eq!(d.attachments.len(), 2);
        assert_eq!(d.attachments[0].name, "a.txt");
        assert_eq!(d.attachments[0].size, 5);
        assert_eq!(d.attachments[1].size, 2048);
        // The files were designated, so the queue may read them, and they are never deleted.
        assert!(host.registry.is_sendable(std::path::Path::new(
            d.attachments[0].path.as_ref().unwrap()
        )));
    }

    #[tokio::test]
    async fn only_a_hidden_item_loses_the_thumbnail_of_its_picture() {
        let host = Host::new();
        let png = host._dir.path().join("p.png");
        image::RgbImage::new(8, 8).save(&png).unwrap();
        let path = png.to_string_lossy().into_owned();
        ask(&host, Request::send(false, None, vec![path.clone()])).await;
        ask(&host, Request::send(true, None, vec![path])).await;
        let drafts = host.drafts();
        assert!(drafts[0].attachments[0].thumbnail.is_some());
        assert!(drafts[1].secret);
        assert!(drafts[1].attachments[0].thumbnail.is_none());
    }

    #[tokio::test]
    async fn bad_files_refuse_the_whole_item() {
        let host = Host::new();
        let good = host.file("ok.txt", b"x");
        let folder = host._dir.path().to_string_lossy().into_owned();
        let missing = host
            ._dir
            .path()
            .join("nope.txt")
            .to_string_lossy()
            .into_owned();
        for bad in [folder, missing] {
            let r = ask(
                &host,
                Request::send(false, None, vec![good.clone(), bad.clone()]),
            )
            .await;
            assert_eq!(code(&r), ErrorCode::BadFile, "{bad}");
        }
        assert!(host.drafts().is_empty());
    }

    #[tokio::test]
    async fn relative_and_climbing_paths_are_refused_before_touching_the_disk() {
        let host = Host::new();
        let f = host.file("c.txt", b"x");
        let climbing = format!(
            "{}{}..{}c.txt",
            host._dir.path().display(),
            std::path::MAIN_SEPARATOR,
            std::path::MAIN_SEPARATOR
        );
        for bad in ["c.txt".to_string(), r"..\c.txt".to_string(), climbing] {
            let r = ask(&host, Request::send(false, None, vec![bad.clone()])).await;
            assert_eq!(code(&r), ErrorCode::BadFile, "{bad}");
        }
        // The file itself was fine.
        assert!(ask(&host, Request::send(false, None, vec![f]))
            .await
            .sent
            .is_some());
    }

    #[tokio::test]
    async fn an_oversized_file_is_refused_by_the_same_limit_as_the_composer() {
        let host = Host::new();
        let p = host._dir.path().join("big.bin");
        let f = std::fs::File::create(&p).unwrap();
        f.set_len(DEFAULT_MAX_FILE_BYTES + 1).unwrap();
        let r = ask(
            &host,
            Request::send(false, None, vec![p.to_string_lossy().into_owned()]),
        )
        .await;
        assert_eq!(code(&r), ErrorCode::TooLarge);
        assert!(r.error.unwrap().message.contains("big.bin"));
    }

    #[tokio::test]
    async fn an_item_over_the_payload_budget_is_refused_not_cut() {
        let host = Host::new();
        let r = ask(
            &host,
            // Passes the shape check of the protocol (1 MB of text) but not the payload budget.
            Request::send(
                false,
                Some("a".repeat(tomi_cli_protocol::MAX_TEXT_BYTES)),
                vec![],
            ),
        )
        .await;
        assert_eq!(code(&r), ErrorCode::TooLarge);
        assert!(host.drafts().is_empty());
    }

    #[tokio::test]
    async fn nothing_is_queued_when_the_space_cannot_send() {
        let mut host = Host::new();
        let req = Request::send(false, Some("x".into()), vec![]);
        host.status.paired = false;
        assert_eq!(code(&ask(&host, req.clone()).await), ErrorCode::NotPaired);
        host.status.paired = true;
        host.status.space = SpaceState::Blocked;
        assert_eq!(code(&ask(&host, req.clone()).await), ErrorCode::Blocked);
        host.status.space = SpaceState::Active;
        host.status.unavailable = Some("db_locked".into());
        assert_eq!(code(&ask(&host, req).await), ErrorCode::StorageUnavailable);
        assert!(host.drafts().is_empty());
    }

    #[tokio::test]
    async fn an_empty_send_is_refused() {
        let host = Host::new();
        let r = handle(&host, Request::send(false, Some("  ".into()), vec![])).await;
        assert_eq!(code(&r), ErrorCode::Empty);
    }

    #[test]
    fn no_response_ever_carries_the_text() {
        // The error messages are fixed sentences: none can repeat what was sent.
        for code in [
            "error.empty_draft",
            "error.payload_too_large",
            "error.invalid_url",
            "error.something_else",
        ] {
            let e = app_error_info(&AppError::new(code));
            assert!(!e.message.is_empty());
        }
    }

    trait HtmlFree {
        fn html_free(&self) -> bool;
    }
    impl HtmlFree for ItemDraft {
        fn html_free(&self) -> bool {
            self.text.as_ref().is_some_and(|t| t.html.is_none())
        }
    }
}
