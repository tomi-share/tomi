//! Background send queue.
//!
//! The popover closes on focus loss, so an upload cannot belong to it (D19). A job
//! waits [`SEND_DELAY`] (the "Envoyé · Annuler" window, F16) before anything is sent;
//! cancelling during that window means the item never leaves the device.
//!
//! A job is an item for the person's own devices, or an OFFER of files to a contact (who has to accept).
//! Both wait the same delay, can be cancelled in it, and clean the same copies afterwards: a staged
//! copy (a pasted image, `stage_blob`) is the only file the app deletes, once the core has read it or
//! refused it, and on cancel; a file the user owns is only forgotten. **Nothing clear is left on any
//! failure**: an offer that the core refused is not kept for a retry (the person sends again), so its
//! staged copies go at once.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use tokio::sync::oneshot;

use crate::contacts::{OfferFile, OfferMessage};
use crate::core_api::{ProgressFn, TomiCore};
use crate::model::{now_ms, ItemDraft};
use crate::paths::PathRegistry;

pub const SEND_DELAY: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum JobState {
    /// Waiting out the cancellation window; `sendAt` is a Unix ms timestamp.
    #[serde(rename_all = "camelCase")]
    Pending {
        send_at: i64,
    },
    #[serde(rename_all = "camelCase")]
    Sending {
        sent_bytes: u64,
        total_bytes: u64,
    },
    #[serde(rename_all = "camelCase")]
    Done {
        item_id: String,
    },
    /// Kept by the core but not accepted by the relay yet (offline): the item is in the
    /// feed as "En attente" and goes out with the next synchronisation, no retry needed.
    #[serde(rename_all = "camelCase")]
    Queued {
        item_id: String,
    },
    #[serde(rename_all = "camelCase")]
    Failed {
        error: String,
    },
    /// An offer to a contact was handed to the core: it waits for their answer (the card of "Sent to
    /// contacts" says where it stands). Final.
    #[serde(rename_all = "camelCase")]
    Offered {
        offer_id: String,
    },
    Cancelled,
}

impl JobState {
    pub fn is_final(&self) -> bool {
        matches!(
            self,
            Self::Done { .. } | Self::Queued { .. } | Self::Offered { .. } | Self::Cancelled
        )
    }
}

/// What a job sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum JobKind {
    /// An item for the person's own devices.
    Item,
    /// A message, files or both offered to a contact.
    Offer,
    /// An item of the feed, offered to a contact (the item is already in the space: nothing is staged).
    Forward,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct JobView {
    pub id: String,
    pub secret: bool,
    pub has_text: bool,
    pub has_url: bool,
    pub file_count: usize,
    pub kind: JobKind,
    #[serde(flatten)]
    pub state: JobState,
}

pub trait JobSink: Send + Sync + 'static {
    fn job_changed(&self, job: &JobView);
}

/// The files of an offer, as [`crate::contacts::offer_files`] vouched for them, and its message.
#[derive(Clone)]
struct OfferPayload {
    peer: String,
    files: Vec<OfferFile>,
    message: OfferMessage,
    keep_secs: Option<u64>,
    /// The content is hidden: the core sends it hidden (the command has asked for the authentication).
    secret: bool,
}

/// "Send to a contact" of an item of the feed: the core reads the item's own files.
#[derive(Clone)]
struct ForwardPayload {
    peer: String,
    item_id: String,
    /// The item is hidden: as for an offer.
    hidden: bool,
}

#[derive(Clone)]
enum Payload {
    Item(ItemDraft),
    Offer(OfferPayload),
    Forward(ForwardPayload),
}

/// The paths of the files of a draft: the ones that may be a staged copy.
fn item_paths(d: &ItemDraft) -> Vec<String> {
    d.attachments
        .iter()
        .filter_map(|a| a.path.clone())
        .collect()
}

/// The paths of the files of an offer.
fn offer_paths(o: &OfferPayload) -> Vec<String> {
    o.files.iter().map(|f| f.path.clone()).collect()
}

impl Payload {
    /// The paths of the files the job holds: the ones that may be a staged copy.
    fn paths(&self) -> Vec<String> {
        match self {
            Self::Item(d) => item_paths(d),
            Self::Offer(o) => offer_paths(o),
            // The files are the item's own, in the core: there is no copy of ours to delete.
            Self::Forward(_) => Vec::new(),
        }
    }
}

struct Job {
    view: JobView,
    payload: Payload,
    cancel: Option<oneshot::Sender<()>>,
}

struct Inner {
    core: Arc<dyn TomiCore>,
    sink: Arc<dyn JobSink>,
    delay: Duration,
    /// Knows which files are temporary copies staged by the app: those, and only those,
    /// are deleted once the job ends (sent or cancelled).
    paths: Arc<PathRegistry>,
    jobs: Mutex<HashMap<String, Job>>,
}

#[derive(Clone)]
pub struct SendQueue {
    inner: Arc<Inner>,
}

impl SendQueue {
    pub fn new(
        core: Arc<dyn TomiCore>,
        sink: Arc<dyn JobSink>,
        delay: Duration,
        paths: Arc<PathRegistry>,
    ) -> Self {
        Self {
            inner: Arc::new(Inner {
                core,
                sink,
                delay,
                paths,
                jobs: Mutex::new(HashMap::new()),
            }),
        }
    }

    /// Queues "Send to a contact" for an item of the feed. Nothing is handed to the core before the delay has
    /// elapsed (the same undo window as every send). **Safe against a double click**: the same item to the same
    /// contact, still waiting or being sent, is not queued twice, the job that is there comes back. `hidden`: the
    /// item is hidden, and the person confirmed it goes to this contact.
    pub fn enqueue_forward(&self, peer: String, item_id: String, hidden: bool) -> JobView {
        let payload = ForwardPayload {
            peer,
            item_id,
            hidden,
        };
        let id = uuid::Uuid::new_v4().to_string();
        let view = {
            let mut jobs = self.jobs();
            if let Some(same) = jobs.values().find(|j| {
                matches!(
                    j.view.state,
                    JobState::Pending { .. } | JobState::Sending { .. }
                ) && matches!(&j.payload, Payload::Forward(f)
                    if f.peer == payload.peer && f.item_id == payload.item_id)
            }) {
                return same.view.clone();
            }
            let view = JobView {
                id: id.clone(),
                secret: hidden,
                has_text: false,
                has_url: false,
                // The core counts the files of the item when it reads it.
                file_count: 0,
                kind: JobKind::Forward,
                state: JobState::Pending {
                    send_at: now_ms() + self.inner.delay.as_millis() as i64,
                },
            };
            jobs.insert(
                id.clone(),
                Job {
                    view: view.clone(),
                    payload: Payload::Forward(payload),
                    cancel: None,
                },
            );
            view
        };
        self.inner.sink.job_changed(&view);
        self.spawn(id);
        view
    }

    fn jobs(&self) -> std::sync::MutexGuard<'_, HashMap<String, Job>> {
        crate::lock(&self.inner.jobs)
    }

    fn set_state(&self, id: &str, state: JobState) {
        let view = {
            let mut jobs = self.jobs();
            let Some(job) = jobs.get_mut(id) else { return };
            job.view.state = state;
            let view = job.view.clone();
            if view.state.is_final() {
                jobs.remove(id);
            }
            view
        };
        self.inner.sink.job_changed(&view);
    }

    /// Queues a draft. Nothing is sent before the delay has elapsed.
    pub fn enqueue(&self, mut draft: ItemDraft) -> JobView {
        let id = uuid::Uuid::new_v4().to_string();
        // The item takes the id of the job: what the core stores can be told from it.
        draft.id = Some(id.clone());
        let view = JobView {
            id: id.clone(),
            secret: draft.secret,
            has_text: draft.text.is_some(),
            has_url: draft.url.is_some(),
            file_count: draft.attachments.len(),
            kind: JobKind::Item,
            state: JobState::Pending {
                send_at: now_ms() + self.inner.delay.as_millis() as i64,
            },
        };
        self.jobs().insert(
            id.clone(),
            Job {
                view: view.clone(),
                payload: Payload::Item(draft),
                cancel: None,
            },
        );
        self.inner.sink.job_changed(&view);
        self.spawn(id);
        view
    }

    /// Queues an offer to a contact: files, a message or both. Nothing is handed to the core before the
    /// delay has elapsed. **Safe against a double click**: an offer to the same contact of the same files
    /// and message that is still waiting or being sent is not queued twice, the one that is there comes
    /// back. `secret` goes as it is to the core, which sends hidden content hidden.
    pub fn enqueue_offer(
        &self,
        peer: String,
        files: Vec<OfferFile>,
        message: OfferMessage,
        keep_secs: Option<u64>,
        secret: bool,
    ) -> JobView {
        let payload = OfferPayload {
            peer,
            files,
            message,
            keep_secs,
            secret,
        };
        let id = uuid::Uuid::new_v4().to_string();
        let view = {
            let mut jobs = self.jobs();
            if let Some(same) = jobs.values().find(|j| {
                matches!(
                    j.view.state,
                    JobState::Pending { .. } | JobState::Sending { .. }
                ) && matches!(&j.payload, Payload::Offer(o) if same_offer(o, &payload))
            }) {
                return same.view.clone();
            }
            let view = JobView {
                id: id.clone(),
                secret: payload.secret,
                has_text: payload.message.title.is_some() || payload.message.text.is_some(),
                has_url: payload.message.url.is_some(),
                file_count: payload.files.len(),
                kind: JobKind::Offer,
                state: JobState::Pending {
                    send_at: now_ms() + self.inner.delay.as_millis() as i64,
                },
            };
            jobs.insert(
                id.clone(),
                Job {
                    view: view.clone(),
                    payload: Payload::Offer(payload),
                    cancel: None,
                },
            );
            view
        };
        self.inner.sink.job_changed(&view);
        self.spawn(id);
        view
    }

    fn spawn(&self, id: String) {
        let (tx, rx) = oneshot::channel();
        let payload = {
            let mut jobs = self.jobs();
            let Some(job) = jobs.get_mut(&id) else { return };
            job.cancel = Some(tx);
            job.payload.clone()
        };
        let queue = self.clone();
        tauri::async_runtime::spawn(async move {
            tokio::select! {
                // The cancellation first: when it and the timer are ready at the same poll,
                // "Annuler" already answered "cancelled", so the item must not go.
                biased;
                _ = rx => {
                    queue.cleanup(&payload.paths());
                    queue.set_state(&id, JobState::Cancelled);
                    return;
                }
                _ = tokio::time::sleep(queue.inner.delay) => {}
            }
            // Past this point the job can no longer be cancelled.
            if let Some(job) = queue.jobs().get_mut(&id) {
                job.cancel = None;
            }
            match payload {
                Payload::Item(draft) => queue.send_item(&id, draft).await,
                Payload::Offer(offer) => queue.send_offer(&id, offer).await,
                Payload::Forward(forward) => queue.send_forward(&id, forward).await,
            }
        });
    }

    async fn send_item(&self, id: &str, draft: ItemDraft) {
        let total = draft.total_attachment_bytes();
        self.set_state(
            id,
            JobState::Sending {
                sent_bytes: 0,
                total_bytes: total,
            },
        );
        let progress: ProgressFn = {
            let q = self.clone();
            let id = id.to_owned();
            Arc::new(move |p| {
                q.set_state(
                    &id,
                    JobState::Sending {
                        sent_bytes: p.sent_bytes,
                        total_bytes: p.total_bytes,
                    },
                )
            })
        };
        let paths = item_paths(&draft);
        match self.inner.core.send_item(draft, progress).await {
            Ok(out) => {
                // The core has read and encrypted the files: the staged copies go.
                self.cleanup(&paths);
                let item_id = out.item_id;
                let state = if out.queued {
                    JobState::Queued { item_id }
                } else {
                    JobState::Done { item_id }
                };
                self.set_state(id, state);
            }
            Err(e) => {
                // Keep the job (and the staged files) so that it can be retried.
                let error = crate::error::AppError::from(e).code;
                self.set_state(id, JobState::Failed { error });
            }
        }
    }

    async fn send_offer(&self, id: &str, offer: OfferPayload) {
        // No byte count: the core reads the files before it answers, then uploads them on its own.
        self.set_state(
            id,
            JobState::Sending {
                sent_bytes: 0,
                total_bytes: 0,
            },
        );
        let paths = offer_paths(&offer);
        let result = self
            .inner
            .core
            .contacts()
            .send_offer(
                &offer.peer,
                offer.files,
                offer.message,
                offer.keep_secs,
                offer.secret,
            )
            .await;
        // The core has read the files, or refused them: either way the staged copies go, a failure
        // included. A refused offer is not kept for a retry (the person sends again), so nothing clear is
        // left behind.
        self.cleanup(&paths);
        match result {
            Ok(offer_id) => self.set_state(id, JobState::Offered { offer_id }),
            Err(failure) => {
                let error = crate::error::AppError::from(failure).code;
                self.set_state(id, JobState::Failed { error });
            }
        }
    }

    async fn send_forward(&self, id: &str, forward: ForwardPayload) {
        self.set_state(
            id,
            JobState::Sending {
                sent_bytes: 0,
                total_bytes: 0,
            },
        );
        let result = self
            .inner
            .core
            .contacts()
            .forward_item(&forward.peer, &forward.item_id, forward.hidden)
            .await;
        // A refused forward is not kept for a retry: the person sends again.
        match result {
            Ok(offer_id) => self.set_state(id, JobState::Offered { offer_id }),
            Err(failure) => {
                let error = crate::error::AppError::from(failure).code;
                self.set_state(id, JobState::Failed { error });
            }
        }
    }

    /// Cancels a job still inside its delay window. Returns false when it is too late.
    pub fn cancel(&self, id: &str) -> bool {
        let tx = {
            let mut jobs = self.jobs();
            jobs.get_mut(id).and_then(|j| j.cancel.take())
        };
        match tx {
            Some(tx) => tx.send(()).is_ok(),
            None => false,
        }
    }

    /// Re-queues a failed job (the cancellation window is applied again).
    pub fn retry(&self, id: &str) -> bool {
        {
            let mut jobs = self.jobs();
            match jobs.get_mut(id) {
                // An offer is never retried: its copies went with the failure (the person sends again).
                Some(job)
                    if matches!(job.view.state, JobState::Failed { .. })
                        && matches!(job.payload, Payload::Item(_)) =>
                {
                    // A failed attempt leaves nothing in the core and remembers its item id
                    // as erased: the new attempt gets a new one.
                    if let Payload::Item(draft) = &mut job.payload {
                        draft.id = Some(uuid::Uuid::new_v4().to_string());
                    }
                    job.view.state = JobState::Pending {
                        send_at: now_ms() + self.inner.delay.as_millis() as i64,
                    };
                    let view = job.view.clone();
                    drop(jobs);
                    self.inner.sink.job_changed(&view);
                }
                _ => return false,
            }
        }
        self.spawn(id.to_string());
        true
    }

    /// Drops a failed job and its staged files.
    pub fn dismiss(&self, id: &str) {
        let job = self.jobs().remove(id);
        if let Some(job) = job {
            self.cleanup(&job.payload.paths());
            let mut view = job.view;
            view.state = JobState::Cancelled;
            self.inner.sink.job_changed(&view);
        }
    }

    pub fn active(&self) -> Vec<JobView> {
        let mut v: Vec<_> = self.jobs().values().map(|j| j.view.clone()).collect();
        v.sort_by(|a, b| a.id.cmp(&b.id));
        v
    }

    /// Removes the staged copies of a finished job. The paths come from the draft, but
    /// whether one may be deleted is decided by the registry (files the app staged
    /// itself, canonical path inside the staging directory, no `..`), never by a
    /// lexical `starts_with` on what the front end sent. Files the user owns are not
    /// forgotten but are never deleted.
    fn cleanup(&self, paths: &[String]) {
        for p in paths {
            let p = std::path::Path::new(p);
            if !self.inner.paths.delete_staged(p) {
                self.inner.paths.forget_user_file(p);
            }
        }
    }
}

/// The same files (the order does not matter) and the same message for the same contact, hidden or not
/// alike.
fn same_offer(a: &OfferPayload, b: &OfferPayload) -> bool {
    let (mut pa, mut pb) = (offer_paths(a), offer_paths(b));
    pa.sort_unstable();
    pb.sort_unstable();
    a.peer == b.peer && pa == pb && a.message == b.message && a.secret == b.secret
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core_api::{CoreError, SendOutcome};
    use crate::fake_core::FakeCore;
    use crate::model::{Attachment, ReadPolicy, TextBody};

    #[derive(Default)]
    struct Collect(Mutex<Vec<JobView>>);
    impl JobSink for Collect {
        fn job_changed(&self, job: &JobView) {
            self.0.lock().unwrap().push(job.clone());
        }
    }

    fn draft(staged: Option<&std::path::Path>) -> ItemDraft {
        ItemDraft {
            id: None,
            title: None,
            text: Some(TextBody {
                plain: "salut".into(),
                html: None,
                markdown: None,
            }),
            url: None,
            attachments: staged
                .map(|p| {
                    vec![Attachment {
                        name: "s.bin".into(),
                        mime: "application/octet-stream".into(),
                        size: 4,
                        path: Some(p.to_string_lossy().into_owned()),
                        thumbnail: None,
                        available: true,
                        slot: None,
                    }]
                })
                .unwrap_or_default(),
            secret: false,
            expires_at: None,
            read_policy: ReadPolicy::Normal,
            source_format: None,
        }
    }

    struct Env {
        dir: tempfile::TempDir,
        core: Arc<FakeCore>,
        sink: Arc<Collect>,
        q: SendQueue,
        paths: Arc<PathRegistry>,
    }

    fn setup(delay_ms: u64) -> Env {
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        let paths = Arc::new(PathRegistry::new(&staging));
        let core = Arc::new(FakeCore::new(dir.path().join("store")).without_delay());
        let sink = Arc::new(Collect::default());
        let q = SendQueue::new(
            core.clone(),
            sink.clone(),
            Duration::from_millis(delay_ms),
            paths.clone(),
        );
        Env {
            dir,
            core,
            sink,
            q,
            paths,
        }
    }

    /// A core whose `send_item` follows a script (what the real core answers offline, or
    /// when the relay refuses); everything else is the in-memory fake.
    struct Scripted {
        inner: FakeCore,
        script: Mutex<Vec<Result<SendOutcome, CoreError>>>,
        /// The item id each attempt was given.
        ids: Mutex<Vec<Option<String>>>,
    }

    impl Scripted {
        fn new(dir: &std::path::Path, script: Vec<Result<SendOutcome, CoreError>>) -> Arc<Self> {
            Arc::new(Self {
                inner: FakeCore::new(dir.join("store")).without_delay(),
                script: Mutex::new(script),
                ids: Mutex::new(Vec::new()),
            })
        }
    }

    #[async_trait::async_trait]
    impl TomiCore for Scripted {
        fn status(&self) -> crate::core_api::CoreStatus {
            self.inner.status()
        }
        fn this_device(&self) -> crate::model::Device {
            self.inner.this_device()
        }
        async fn send_item(
            &self,
            draft: ItemDraft,
            _progress: ProgressFn,
        ) -> Result<SendOutcome, CoreError> {
            self.ids.lock().unwrap().push(draft.id.clone());
            self.script.lock().unwrap().remove(0)
        }
        async fn list_items(&self) -> Result<Vec<crate::model::Item>, CoreError> {
            self.inner.list_items().await
        }
        async fn get_item(&self, id: &str) -> Result<crate::model::Item, CoreError> {
            self.inner.get_item(id).await
        }
        fn subscribe(&self) -> tokio::sync::broadcast::Receiver<crate::core_api::CoreEvent> {
            self.inner.subscribe()
        }
        async fn delete_local(&self, id: &str) -> Result<(), CoreError> {
            self.inner.delete_local(id).await
        }
        async fn delete_everywhere(&self, id: &str) -> Result<(), CoreError> {
            self.inner.delete_everywhere(id).await
        }
        async fn mark_read(&self, id: &str) -> Result<(), CoreError> {
            self.inner.mark_read(id).await
        }
        async fn mark_seen(&self, ids: &[String]) -> Result<(), CoreError> {
            self.inner.mark_seen(ids).await
        }
        async fn mark_unread(&self, id: &str) -> Result<(), CoreError> {
            self.inner.mark_unread(id).await
        }
        async fn consume(&self, id: &str) -> Result<(), CoreError> {
            self.inner.consume(id).await
        }
        async fn pin(&self, id: &str) -> Result<(), CoreError> {
            self.inner.pin(id).await
        }
        async fn unpin(&self, id: &str) -> Result<(), CoreError> {
            self.inner.unpin(id).await
        }
        async fn archive(&self, id: &str) -> Result<(), CoreError> {
            self.inner.archive(id).await
        }
        async fn unarchive(&self, id: &str) -> Result<(), CoreError> {
            self.inner.unarchive(id).await
        }
        fn rotation_stalled(&self) -> bool {
            self.inner.rotation_stalled()
        }
        fn take_relay_revocations(
            &self,
        ) -> Result<Vec<crate::core_api::RelayRevocation>, CoreError> {
            self.inner.take_relay_revocations()
        }
        async fn devices(&self) -> Result<Vec<crate::model::Device>, CoreError> {
            self.inner.devices().await
        }
        async fn rename_device(&self, id: &str, name: &str) -> Result<(), CoreError> {
            self.inner.rename_device(id, name).await
        }
        async fn revoke_device(&self, id: &str) -> Result<(), CoreError> {
            self.inner.revoke_device(id).await
        }
        async fn attachment_path(
            &self,
            id: &str,
            slot: usize,
        ) -> Result<std::path::PathBuf, CoreError> {
            self.inner.attachment_path(id, slot).await
        }
        async fn delete_attachment(
            &self,
            id: &str,
            slot: usize,
            everywhere: bool,
        ) -> Result<crate::model::AttachmentRemoval, CoreError> {
            self.inner.delete_attachment(id, slot, everywhere).await
        }
        async fn supports_attachment_removal(&self) -> bool {
            self.inner.supports_attachment_removal().await
        }
        async fn transfers(&self) -> Result<Vec<crate::model::Transfer>, CoreError> {
            self.inner.transfers().await
        }
        async fn send_history(&self, device_id: &str) -> Result<(), CoreError> {
            self.inner.send_history(device_id).await
        }
        async fn answer_history(&self, transfer_id: &str, accept: bool) -> Result<(), CoreError> {
            self.inner.answer_history(transfer_id, accept).await
        }
        async fn cancel_transfer(&self, transfer_id: &str) -> Result<(), CoreError> {
            self.inner.cancel_transfer(transfer_id).await
        }
        async fn pairing_options(&self) -> Result<crate::core_api::PairingOptions, CoreError> {
            self.inner.pairing_options().await
        }
        fn pairing_view(&self) -> crate::core_api::PairingView {
            self.inner.pairing_view()
        }
        async fn pairing_create_space_at(
            &self,
            install_token: &str,
            device_name: Option<&str>,
            relay_url: Option<&str>,
        ) -> Result<(), CoreError> {
            self.inner
                .pairing_create_space_at(install_token, device_name, relay_url)
                .await
        }
        async fn pairing_invite(&self) -> Result<crate::core_api::PairingView, CoreError> {
            self.inner.pairing_invite().await
        }
        async fn pairing_join_at(
            &self,
            code_or_link: &str,
            device_name: Option<&str>,
            relay_url: Option<&str>,
        ) -> Result<crate::core_api::PairingView, CoreError> {
            self.inner
                .pairing_join_at(code_or_link, device_name, relay_url)
                .await
        }
        fn pairing_confirm(&self, import_history: bool) -> Result<(), CoreError> {
            self.inner.pairing_confirm(import_history)
        }
        fn pairing_cancel(&self) {
            self.inner.pairing_cancel();
        }
        fn pairing_leave(&self) {
            self.inner.pairing_leave();
        }
        fn pairing_dismiss(&self) {
            self.inner.pairing_dismiss();
        }
        async fn sync(&self) -> Result<(), CoreError> {
            self.inner.sync().await
        }
        async fn purge_plaintext_cache(&self) -> Result<(), CoreError> {
            self.inner.purge_plaintext_cache().await
        }
        fn departure_available(&self) -> bool {
            self.inner.departure_available()
        }
        async fn leave_space(&self) -> Result<crate::core_api::DepartureOutcome, CoreError> {
            self.inner.leave_space().await
        }
        async fn delete_space(&self) -> Result<crate::core_api::DepartureOutcome, CoreError> {
            self.inner.delete_space().await
        }
        async fn retry_departure(&self) -> Result<crate::core_api::DepartureOutcome, CoreError> {
            self.inner.retry_departure().await
        }
        async fn continue_departure(&self) -> Result<crate::core_api::DepartureOutcome, CoreError> {
            self.inner.continue_departure().await
        }
        async fn cancel_departure(&self) -> Result<bool, CoreError> {
            self.inner.cancel_departure().await
        }
        fn departure(&self) -> Option<crate::core_api::DepartureView> {
            self.inner.departure()
        }
        fn can_erase_without_proof(&self) -> bool {
            self.inner.can_erase_without_proof()
        }
        async fn erase_without_proof(&self) -> Result<(), CoreError> {
            self.inner.erase_without_proof().await
        }
        fn shutdown(&self) {}
    }

    fn scripted_queue(
        dir: &std::path::Path,
        script: Vec<Result<SendOutcome, CoreError>>,
    ) -> (Arc<Scripted>, Arc<Collect>, SendQueue) {
        let staging = dir.join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        let core = Scripted::new(dir, script);
        let sink = Arc::new(Collect::default());
        let q = SendQueue::new(
            core.clone(),
            sink.clone(),
            Duration::from_millis(20),
            Arc::new(PathRegistry::new(&staging)),
        );
        (core, sink, q)
    }

    fn outcome(id: &str, queued: bool) -> Result<SendOutcome, CoreError> {
        Ok(SendOutcome {
            item_id: id.into(),
            queued,
        })
    }

    #[tokio::test]
    async fn the_item_takes_the_id_of_the_job() {
        let dir = tempfile::tempdir().unwrap();
        let (core, sink, q) = scripted_queue(dir.path(), vec![outcome("i1", false)]);
        let job = q.enqueue(draft(None));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(*core.ids.lock().unwrap(), vec![Some(job.id.clone())]);
        let last = sink.0.lock().unwrap().last().unwrap().state.clone();
        assert_eq!(
            last,
            JobState::Done {
                item_id: "i1".into()
            }
        );
    }

    #[tokio::test]
    async fn an_item_kept_in_the_outbox_ends_as_queued_not_as_failed() {
        let dir = tempfile::tempdir().unwrap();
        let (_core, sink, q) = scripted_queue(dir.path(), vec![outcome("i1", true)]);
        q.enqueue(draft(None));
        tokio::time::sleep(Duration::from_millis(300)).await;
        let last = sink.0.lock().unwrap().last().unwrap().state.clone();
        assert_eq!(
            last,
            JobState::Queued {
                item_id: "i1".into()
            }
        );
        assert!(last.is_final());
        assert!(q.active().is_empty(), "nothing to retry: the core has it");
    }

    #[tokio::test]
    async fn a_retry_gets_a_new_item_id() {
        // A failed attempt leaves nothing in the core and remembers its id as erased: the
        // same id would find nothing to send.
        let dir = tempfile::tempdir().unwrap();
        let (core, sink, q) = scripted_queue(
            dir.path(),
            vec![
                Err(CoreError::Rejected("send_failed".into())),
                outcome("i2", false),
            ],
        );
        let job = q.enqueue(draft(None));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(matches!(
            sink.0.lock().unwrap().last().unwrap().state,
            JobState::Failed { .. }
        ));
        assert!(q.retry(&job.id));
        tokio::time::sleep(Duration::from_millis(300)).await;
        let ids = core.ids.lock().unwrap().clone();
        assert_eq!(ids.len(), 2);
        assert_eq!(ids[0], Some(job.id.clone()));
        assert!(ids[1].is_some() && ids[1] != ids[0], "{ids:?}");
        assert!(matches!(
            sink.0.lock().unwrap().last().unwrap().state,
            JobState::Done { .. }
        ));
    }
    /// A real staged file, as `stage_blob` would leave it.
    fn stage(env: &Env, name: &str) -> std::path::PathBuf {
        let dir = env.paths.staging_dir().join("job1");
        std::fs::create_dir_all(&dir).unwrap();
        let staged = dir.join(name);
        std::fs::write(&staged, b"data").unwrap();
        assert!(env.paths.register_staged(&staged));
        staged
    }

    #[tokio::test]
    async fn cancel_inside_the_window_sends_nothing() {
        let env = setup(300);
        let staged = stage(&env, "s.bin");

        let job = env.q.enqueue(draft(Some(&staged)));
        assert!(matches!(job.state, JobState::Pending { .. }));
        assert!(env.q.cancel(&job.id));
        tokio::time::sleep(Duration::from_millis(500)).await;

        assert!(env.core.list_items().await.unwrap().is_empty());
        assert_eq!(
            env.sink.0.lock().unwrap().last().unwrap().state,
            JobState::Cancelled
        );
        assert!(!staged.exists(), "staged copy must be removed on cancel");
        assert!(env.q.active().is_empty());
    }

    #[tokio::test]
    async fn nothing_is_sent_before_the_delay() {
        let env = setup(400);
        env.q.enqueue(draft(None));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(env.core.list_items().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn job_is_sent_after_the_delay_and_cannot_be_cancelled_then() {
        let env = setup(50);
        let job = env.q.enqueue(draft(None));
        tokio::time::sleep(Duration::from_millis(400)).await;

        assert_eq!(env.core.list_items().await.unwrap().len(), 1);
        let states = env.sink.0.lock().unwrap().clone();
        assert!(matches!(
            states.first().unwrap().state,
            JobState::Pending { .. }
        ));
        assert!(states
            .iter()
            .any(|v| matches!(v.state, JobState::Sending { .. })));
        assert!(matches!(
            states.last().unwrap().state,
            JobState::Done { .. }
        ));
        assert!(!env.q.cancel(&job.id));
    }

    #[tokio::test]
    async fn staged_files_are_removed_after_a_successful_send() {
        let env = setup(20);
        let staged = stage(&env, "s.bin");
        env.q.enqueue(draft(Some(&staged)));
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(!staged.exists());
        assert!(!staged.parent().unwrap().exists(), "per-file folder too");
        assert!(env.paths.staging_dir().exists());
    }

    #[tokio::test]
    async fn user_files_outside_staging_are_never_deleted() {
        let env = setup(20);
        let user_file = env.dir.path().join("mine.bin");
        std::fs::write(&user_file, b"data").unwrap();
        env.paths.register_user_file(&user_file);
        env.q.enqueue(draft(Some(&user_file)));

        // Same file named through `staging\..\mine.bin`: lexically under staging.
        let via_dotdot = env.paths.staging_dir().join("..").join("mine.bin");
        assert!(via_dotdot.starts_with(env.paths.staging_dir()));
        env.q.enqueue(draft(Some(&via_dotdot)));

        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(user_file.exists());
    }

    /// `staging\..\..\X` starts with `staging` lexically but is outside it.
    #[tokio::test]
    async fn dotdot_paths_out_of_staging_are_never_deleted() {
        let env = setup(20);
        // The victim is two levels above the staging directory's child: reachable by
        // `staging/job1/../../victim.txt` (= dir/victim.txt) and `staging/../victim.txt`.
        let victim = env.dir.path().join("victim.txt");
        std::fs::write(&victim, b"precious").unwrap();
        let real_staged = stage(&env, "ok.bin");
        let sneaky_a = env
            .paths
            .staging_dir()
            .join("job1")
            .join("..")
            .join("..")
            .join("victim.txt");
        let sneaky_b = env.paths.staging_dir().join("..").join("victim.txt");
        assert!(
            sneaky_a.starts_with(env.paths.staging_dir()),
            "lexical trap"
        );

        let mut d = draft(Some(&sneaky_a));
        d.attachments
            .push(draft(Some(&sneaky_b)).attachments.remove(0));
        d.attachments
            .push(draft(Some(&real_staged)).attachments.remove(0));
        // FakeCore cannot copy a `..` path? It can (the OS resolves it): the point is
        // only that cleanup must not delete it afterwards.
        env.q.enqueue(d);
        tokio::time::sleep(Duration::from_millis(500)).await;

        assert!(victim.exists(), "a `..` path must never be deleted");
        assert!(!real_staged.exists(), "the genuine staged file is cleaned");
    }

    #[tokio::test]
    async fn cancelling_with_dotdot_paths_keeps_the_target_too() {
        let env = setup(300);
        let victim = env.dir.path().join("victim.txt");
        std::fs::write(&victim, b"precious").unwrap();
        let sneaky = env.paths.staging_dir().join("..").join("victim.txt");
        let job = env.q.enqueue(draft(Some(&sneaky)));
        assert!(env.q.cancel(&job.id));
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(victim.exists());
    }

    #[tokio::test]
    async fn a_file_in_staging_the_app_did_not_stage_is_kept() {
        let env = setup(20);
        let planted = env.paths.staging_dir().join("planted.txt");
        std::fs::write(&planted, b"x").unwrap();
        env.q.enqueue(draft(Some(&planted)));
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(planted.exists(), "only registered staged files are deleted");
    }

    // ---- offers to a contact ----

    /// The contact of the demo address book who can receive, and the one whose link is suspended.
    const LEA: &str = "00000000-0000-4000-8000-000000000001";
    const MARC: &str = "00000000-0000-4000-8000-000000000002";
    /// A contact of the demo whose Tomi does not read hidden content.
    const BASTIEN: &str = "00000000-0000-4000-8000-000000000006";

    fn none() -> OfferMessage {
        OfferMessage::default()
    }

    #[tokio::test]
    async fn a_message_alone_is_an_offer_and_the_job_says_what_it_carries() {
        let env = setup(20);
        let before = offers_of(&env).await.len();
        let message = OfferMessage {
            title: Some("Rendez-vous".into()),
            text: Some("Demain **10 h**".into()),
            markdown: true,
            url: Some("https://example.org/plan".into()),
        };
        let job = env
            .q
            .enqueue_offer(LEA.into(), Vec::new(), message.clone(), None, false);
        assert_eq!(job.kind, JobKind::Offer);
        assert_eq!(job.file_count, 0);
        assert!(job.has_text && job.has_url && !job.secret);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(matches!(last_state(&env), JobState::Offered { .. }));
        let offers = offers_of(&env).await;
        assert_eq!(offers.len(), before + 1);
        // The message reached the core as it was.
        assert_eq!(offers[0].message, message);
        assert_eq!(offers[0].file_count, 0);
    }

    fn offer_of(path: &std::path::Path) -> Vec<OfferFile> {
        vec![OfferFile {
            path: path.to_string_lossy().into_owned(),
            name: "s.bin".into(),
        }]
    }

    async fn offers_of(env: &Env) -> Vec<crate::contacts::OutgoingOffer> {
        env.core.contacts().outgoing_offers().await.unwrap()
    }

    fn last_state(env: &Env) -> JobState {
        env.sink.0.lock().unwrap().last().unwrap().state.clone()
    }

    #[tokio::test]
    async fn an_offer_is_handed_to_the_core_after_the_delay_and_its_staged_copy_goes() {
        let env = setup(60);
        let before = offers_of(&env).await.len();
        let staged = stage(&env, "s.bin");
        let job = env.q.enqueue_offer(
            LEA.into(),
            offer_of(&staged),
            OfferMessage::default(),
            Some(86_400),
            false,
        );
        assert_eq!(job.kind, JobKind::Offer);
        assert_eq!(job.file_count, 1);
        assert!(!job.has_text && !job.has_url && !job.secret);
        assert!(matches!(job.state, JobState::Pending { .. }));

        // Nothing is handed over inside the window.
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(offers_of(&env).await.len(), before);
        assert!(staged.exists());

        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(offers_of(&env).await.len(), before + 1);
        assert!(matches!(last_state(&env), JobState::Offered { .. }));
        assert!(
            !staged.exists(),
            "the staged copy goes once the core has the files"
        );
        assert!(env.q.active().is_empty());
        assert!(!env.q.cancel(&job.id), "too late once the core has it");
    }

    #[tokio::test]
    async fn a_hidden_offer_goes_hidden_and_its_staged_copy_goes_whatever_the_answer() {
        let env = setup(10);
        let staged = stage(&env, "s.bin");
        let job = env
            .q
            .enqueue_offer(LEA.into(), offer_of(&staged), none(), None, true);
        assert!(job.secret);
        tokio::time::sleep(Duration::from_millis(400)).await;
        let offers = offers_of(&env).await;
        assert!(offers[0].hidden && offers[0].names.is_empty());
        assert!(!staged.exists());

        // A contact whose Tomi cannot read it: refused, never sent unhidden, and nothing clear stays.
        let before = offers.len();
        let staged = stage(&env, "s.bin");
        let job = env
            .q
            .enqueue_offer(BASTIEN.into(), offer_of(&staged), none(), None, true);
        assert!(job.secret);
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(offers_of(&env).await.len(), before);
        assert_eq!(
            last_state(&env),
            JobState::Failed {
                error: "error.contact_hidden_not_supported".into()
            }
        );
        assert!(!staged.exists());
    }

    #[tokio::test]
    async fn cancelling_an_offer_in_the_window_hands_nothing_over_and_deletes_the_staged_copy() {
        let env = setup(300);
        let before = offers_of(&env).await.len();
        let staged = stage(&env, "s.bin");
        let job = env
            .q
            .enqueue_offer(LEA.into(), offer_of(&staged), none(), None, false);
        assert!(env.q.cancel(&job.id));
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(offers_of(&env).await.len(), before);
        assert_eq!(last_state(&env), JobState::Cancelled);
        assert!(!staged.exists());
        assert!(env.q.active().is_empty());
    }

    #[tokio::test]
    async fn a_refused_offer_fails_with_nothing_clear_left_and_is_not_retried() {
        let env = setup(20);
        let before = offers_of(&env).await.len();
        let staged = stage(&env, "s.bin");
        // The link of this contact is suspended: the core refuses.
        let job = env
            .q
            .enqueue_offer(MARC.into(), offer_of(&staged), none(), None, false);
        tokio::time::sleep(Duration::from_millis(300)).await;
        let JobState::Failed { error } = last_state(&env) else {
            panic!("{:?}", last_state(&env));
        };
        assert_eq!(error, "error.contact_suspended");
        assert_eq!(offers_of(&env).await.len(), before);
        // The copy goes with the failure, not at the "Discard" of the person.
        assert!(!staged.exists());
        // Nothing to retry: the person sends again.
        assert!(!env.q.retry(&job.id));
        assert_eq!(env.q.active().len(), 1);
        env.q.dismiss(&job.id);
        assert!(env.q.active().is_empty());
    }

    #[tokio::test]
    async fn an_unknown_contact_is_a_failure_too() {
        let env = setup(20);
        let staged = stage(&env, "s.bin");
        env.q
            .enqueue_offer("no-one".into(), offer_of(&staged), none(), None, false);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(matches!(last_state(&env), JobState::Failed { .. }));
        assert!(!staged.exists());
    }

    #[tokio::test]
    async fn an_offer_of_a_file_the_user_owns_never_deletes_it() {
        let env = setup(20);
        let mine = env.dir.path().join("mine.bin");
        std::fs::write(&mine, b"data").unwrap();
        assert!(env.paths.register_user_file(&mine));
        env.q
            .enqueue_offer(LEA.into(), offer_of(&mine), none(), None, false);
        // And the same file named through `staging\..`, which only looks like a staged one.
        let sneaky = env.paths.staging_dir().join("..").join("mine.bin");
        env.q
            .enqueue_offer(MARC.into(), offer_of(&sneaky), none(), None, false);
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(mine.exists());
    }

    #[tokio::test]
    async fn a_double_click_queues_one_offer() {
        let env = setup(100);
        let before = offers_of(&env).await.len();
        let a = env.dir.path().join("a.bin");
        let b = env.dir.path().join("b.bin");
        std::fs::write(&a, b"a").unwrap();
        std::fs::write(&b, b"b").unwrap();
        let files = |first: &std::path::Path, second: &std::path::Path| {
            let mut v = offer_of(first);
            v.extend(offer_of(second));
            v
        };
        let one = env
            .q
            .enqueue_offer(LEA.into(), files(&a, &b), none(), None, false);
        // The same files in another order, the same contact: the job that is there comes back.
        let two = env
            .q
            .enqueue_offer(LEA.into(), files(&b, &a), none(), None, false);
        assert_eq!(one.id, two.id);
        assert_eq!(env.q.active().len(), 1);
        // Another contact, or other files, is another offer.
        let other = env
            .q
            .enqueue_offer(MARC.into(), files(&a, &b), none(), None, false);
        assert_ne!(one.id, other.id);
        assert_eq!(env.q.active().len(), 2);
        // So is the same files with a message.
        let titled = OfferMessage {
            title: Some("Devis".into()),
            ..none()
        };
        let three = env
            .q
            .enqueue_offer(LEA.into(), files(&a, &b), titled, None, false);
        assert_ne!(one.id, three.id);
        assert_eq!(env.q.active().len(), 3);
        env.q.cancel(&three.id);

        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(
            offers_of(&env).await.len(),
            before + 1,
            "only the first one was accepted"
        );

        // Once it is over, the same files can be offered again.
        let again = env
            .q
            .enqueue_offer(LEA.into(), files(&a, &b), none(), None, false);
        assert_ne!(again.id, one.id);
    }

    #[tokio::test]
    async fn an_item_still_retries_and_an_offer_job_has_a_kind() {
        let dir = tempfile::tempdir().unwrap();
        let (_core, sink, q) = scripted_queue(
            dir.path(),
            vec![
                Err(CoreError::Rejected("send_failed".into())),
                outcome("i2", false),
            ],
        );
        let job = q.enqueue(draft(None));
        assert_eq!(job.kind, JobKind::Item);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(q.retry(&job.id));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(matches!(
            sink.0.lock().unwrap().last().unwrap().state,
            JobState::Done { .. }
        ));
    }

    #[test]
    fn the_shape_that_reaches_the_window_names_the_kind_and_the_offer() {
        let view = JobView {
            id: "j".into(),
            secret: false,
            has_text: false,
            has_url: false,
            file_count: 2,
            kind: JobKind::Offer,
            state: JobState::Offered {
                offer_id: "o".into(),
            },
        };
        let json = serde_json::to_value(&view).unwrap();
        assert_eq!(json["kind"], "offer");
        assert_eq!(json["state"], "offered");
        assert_eq!(json["offerId"], "o");
        assert!(view.state.is_final());
    }

    #[tokio::test]
    async fn sending_an_item_to_a_contact_waits_out_the_window_and_can_be_undone() {
        let env = setup(60);
        let before = offers_of(&env).await.len();
        let job = env.q.enqueue_forward(LEA.into(), "item-1".into(), false);
        assert_eq!(job.kind, JobKind::Forward);
        assert!(matches!(job.state, JobState::Pending { .. }));
        // Nothing leaves inside the window, and Undo stops it.
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(offers_of(&env).await.len(), before);
        assert!(env.q.cancel(&job.id));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(
            offers_of(&env).await.len(),
            before,
            "undone: nothing was offered"
        );
        assert!(matches!(last_state(&env), JobState::Cancelled));

        // Not undone: handed to the core when the window is over, and Undo is then too late.
        let job = env.q.enqueue_forward(LEA.into(), "item-1".into(), false);
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(offers_of(&env).await.len(), before + 1);
        assert!(matches!(last_state(&env), JobState::Offered { .. }));
        assert!(!env.q.cancel(&job.id));
    }

    #[tokio::test]
    async fn a_double_click_on_send_to_a_contact_queues_one_forward_per_item_and_contact() {
        let env = setup(100);
        let to_lea = |offers: &[crate::contacts::OutgoingOffer]| {
            offers.iter().filter(|o| o.peer_space_id == LEA).count()
        };
        let before = to_lea(&offers_of(&env).await);
        let first = env.q.enqueue_forward(LEA.into(), "item-1".into(), false);
        let again = env.q.enqueue_forward(LEA.into(), "item-1".into(), false);
        assert_eq!(first.id, again.id, "the job that is there comes back");
        // Another contact, or another item, is another job.
        let other = env.q.enqueue_forward(MARC.into(), "item-1".into(), false);
        assert_ne!(first.id, other.id);
        let other_item = env.q.enqueue_forward(LEA.into(), "item-2".into(), false);
        assert_ne!(first.id, other_item.id);
        tokio::time::sleep(Duration::from_millis(500)).await;
        // Two items to Léa: the double click did not make a third offer.
        assert_eq!(to_lea(&offers_of(&env).await), before + 2);
    }
}
