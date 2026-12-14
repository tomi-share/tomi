//! The local door of the `tomi` command-line tool: a Windows named pipe.
//!
//! Open ONLY while the person has turned "Command line" on in the settings (off by default). The
//! pipe is built so that nothing but the current user can reach it:
//!
//! - an explicit access list (`D:P(A;;GA;;;<SID of the user>)`): no one else is let in, not even
//!   "Everyone" or "Authenticated Users", and it does not inherit anything;
//! - remote clients are rejected (`PIPE_REJECT_REMOTE_CLIENTS`): the pipe is not reachable over SMB;
//! - the first instance is created with `FILE_FLAG_FIRST_PIPE_INSTANCE`: if the name is already
//!   taken by someone else, the app does not listen at all (it never joins a pipe it did not create);
//! - the name carries the user's SID (`tomi-cli-protocol`), so two users of one PC do not collide.
//!
//! One connection = one request line, one response line (`tomi-cli-protocol`, `cli_api.rs`). The
//! number of connections served at once, the size of a line and every wait are bounded, so a
//! program that connects and says nothing, or too much, costs a few seconds of one slot at most.
//!
//! The channel is write-only: nothing the space holds can be read through it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use tauri::{AppHandle, Manager};
use tomi_cli_protocol::ErrorInfo;

use crate::actions::blocking;
use crate::cli_api::{self, CliHost};
use crate::core_api::CoreStatus;
use crate::model::{now_ms, Attachment, ItemDraft};
use crate::queue::JobView;
use crate::state::AppState;

/// The app, as far as the command line needs it.
pub struct AppCliHost {
    pub app: AppHandle,
}

#[async_trait]
impl CliHost for AppCliHost {
    fn enabled(&self) -> bool {
        self.app
            .try_state::<AppState>()
            .is_some_and(|s| s.settings().cli_enabled)
    }

    fn app_version(&self) -> String {
        self.app.package_info().version.to_string()
    }

    fn core_status(&self) -> CoreStatus {
        match self.app.try_state::<AppState>() {
            Some(state) => state.core.status(),
            None => CoreStatus {
                paired: false,
                space: crate::core_api::SpaceState::Active,
                unavailable: Some("starting".to_string()),
            },
        }
    }

    async fn prepare_files(
        &self,
        paths: Vec<String>,
        with_thumbnails: bool,
    ) -> Result<Vec<Attachment>, ErrorInfo> {
        let internal = || {
            ErrorInfo::new(
                tomi_cli_protocol::ErrorCode::Internal,
                "Tomi could not read the files.",
            )
        };
        let registry = self
            .app
            .try_state::<AppState>()
            .ok_or_else(internal)?
            .paths
            .clone();
        blocking(move || cli_api::prepare_files_blocking(&registry, &paths, with_thumbnails))
            .await
            .map_err(|_| internal())?
    }

    fn enqueue(&self, draft: ItemDraft) -> JobView {
        self.app.state::<AppState>().queue.enqueue(draft)
    }

    fn now_ms(&self) -> i64 {
        now_ms()
    }
}

/// Starts and stops the listening. Managed by Tauri.
pub struct CliServer {
    imp: Arc<Mutex<Running>>,
    listening: Arc<AtomicBool>,
}

#[derive(Default)]
struct Running {
    task: Option<tauri::async_runtime::JoinHandle<()>>,
    wanted: bool,
    generation: u64,
}

impl CliServer {
    pub fn new() -> Self {
        Self {
            imp: Arc::new(Mutex::new(Running::default())),
            listening: Arc::new(AtomicBool::new(false)),
        }
    }

    /// The pipe is open now.
    pub fn is_listening(&self) -> bool {
        self.listening.load(Ordering::SeqCst)
    }

    /// Opens the pipe (once: a second call while it listens does nothing). Returns whether the app
    /// listens afterwards. A failure leaves the command line unavailable, nothing else.
    pub async fn start(&self, app: &AppHandle) -> bool {
        let host: Arc<dyn CliHost> = Arc::new(AppCliHost { app: app.clone() });
        self.start_with(|on_exit| imp::open(host, on_exit)).await
    }

    async fn start_with<F, Fut>(&self, open: F) -> bool
    where
        F: FnOnce(Box<dyn FnOnce() + Send + 'static>) -> Fut,
        Fut: std::future::Future<Output = Option<tauri::async_runtime::JoinHandle<()>>>,
    {
        let generation = {
            let mut state = self.lock();
            if state.wanted && self.is_listening() {
                return true;
            }
            if let Some(old) = state.task.take() {
                old.abort();
            }
            state.wanted = true;
            state.generation = state.generation.wrapping_add(1);
            state.generation
        };
        let imp = self.imp.clone();
        let listening = self.listening.clone();
        let exited = Arc::new(AtomicBool::new(false));
        let exited_cb = exited.clone();
        let on_exit: Box<dyn FnOnce() + Send + 'static> = Box::new(move || {
            let mut state = crate::lock(&imp);
            exited_cb.store(true, Ordering::SeqCst);
            if state.generation == generation {
                state.task = None;
                listening.store(false, Ordering::SeqCst);
            }
        });
        let opened = open(on_exit).await;
        let mut state = self.lock();
        match opened {
            Some(task) => {
                // `stop()` or a newer `start()` ran while `open` was awaiting: abort the stale
                // task immediately instead of leaving an untracked pipe open.
                if !state.wanted || state.generation != generation {
                    task.abort();
                    if state.task.is_none() {
                        self.listening.store(false, Ordering::SeqCst);
                    }
                    return false;
                }
                if exited.load(Ordering::SeqCst) {
                    self.listening.store(false, Ordering::SeqCst);
                    return false;
                }
                state.task = Some(task);
                self.listening.store(true, Ordering::SeqCst);
                true
            }
            None => {
                if state.generation == generation {
                    state.wanted = false;
                    self.listening.store(false, Ordering::SeqCst);
                }
                false
            }
        }
    }

    /// Closes the pipe and drops every connection in flight. Safe to call at any time, twice.
    pub fn stop(&self) {
        let mut state = self.lock();
        state.wanted = false;
        state.generation = state.generation.wrapping_add(1);
        if let Some(task) = state.task.take() {
            task.abort();
        }
        self.listening.store(false, Ordering::SeqCst);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Running> {
        crate::lock(&self.imp)
    }
}

impl Default for CliServer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    /// The command line is Windows only.
    pub async fn open(
        _host: Arc<dyn CliHost>,
        _on_exit: Box<dyn FnOnce() + Send + 'static>,
    ) -> Option<tauri::async_runtime::JoinHandle<()>> {
        None
    }
}

#[cfg(windows)]
mod imp {
    use std::io;
    use std::time::Duration;

    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::windows::named_pipe::{NamedPipeServer, PipeMode, ServerOptions};
    use tokio::sync::Semaphore;
    use tokio::task::JoinSet;
    use tokio::time::timeout;
    use tomi_cli_protocol::{ErrorCode, Response, MAX_LINE_BYTES};

    use super::*;

    /// Requests handled at the same time; the next ones are told "busy".
    const MAX_CONNECTIONS: usize = 4;
    /// A client has this long to send its line.
    const READ_WITHIN: Duration = Duration::from_secs(10);
    /// The whole handling of one request, files included.
    const HANDLE_WITHIN: Duration = Duration::from_secs(60);
    /// A client has this long to take its response.
    const WRITE_WITHIN: Duration = Duration::from_secs(5);

    /// Opens the pipe and serves it on Tauri's runtime until aborted.
    pub async fn open(
        host: Arc<dyn CliHost>,
        on_exit: Box<dyn FnOnce() + Send + 'static>,
    ) -> Option<tauri::async_runtime::JoinHandle<()>> {
        let name = tomi_cli_protocol::pipe_name().ok()?;
        // First instance: never join a pipe somebody else created under this name.
        let first = match create(&name, true) {
            Ok(pipe) => pipe,
            Err(e) => {
                eprintln!(
                    "tomi: the command-line channel is not open ({:?})",
                    e.kind()
                );
                return None;
            }
        };
        Some(tauri::async_runtime::spawn(async move {
            accept_loop(name, first, host).await;
            on_exit();
        }))
    }

    /// One instance of the pipe, reserved to the current user.
    fn create(name: &str, first: bool) -> io::Result<NamedPipeServer> {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::Security::Authorization::{
            ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
        };
        use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;

        // Protected DACL (no inheritance), one entry: all access to this user's SID.
        let sddl = format!("D:P(A;;GA;;;{})", tomi_cli_protocol::current_user_sid()?);
        let wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
        let mut descriptor = std::ptr::null_mut();
        // SAFETY: `wide` is a NUL-terminated UTF-16 string; on success `descriptor` is a
        // LocalAlloc'd block that is freed below once the pipe has copied it.
        let ok = unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                wide.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let mut options = ServerOptions::new();
        options
            .first_pipe_instance(first)
            .reject_remote_clients(true)
            .pipe_mode(PipeMode::Byte)
            .max_instances(32);
        // SAFETY: `attributes` is a valid SECURITY_ATTRIBUTES that outlives the call, and
        // `descriptor` is the valid descriptor it points to.
        let pipe = unsafe {
            options.create_with_security_attributes_raw(
                name,
                std::ptr::addr_of_mut!(attributes).cast(),
            )
        };
        // SAFETY: allocated by the conversion above, not used any more (the pipe copied it).
        unsafe { LocalFree(descriptor.cast()) };
        pipe
    }

    async fn accept_loop(name: String, first: NamedPipeServer, host: Arc<dyn CliHost>) {
        let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        // Dropping the set when this task is aborted aborts every connection in flight.
        let mut connections = JoinSet::new();
        // Two instances are always created: the one waited on, and a spare that a client may
        // already reach, so that there is no instant without a pipe between two clients.
        let mut waiting = first;
        let mut spare = match create(&name, false) {
            Ok(pipe) => pipe,
            Err(_) => return,
        };
        let mut failures = 0u32;
        loop {
            if waiting.connect().await.is_err() {
                failures += 1;
                if failures > 20 {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
                match create(&name, false) {
                    Ok(pipe) => waiting = pipe,
                    Err(_) => return,
                }
                continue;
            }
            failures = 0;
            let connected = waiting;
            waiting = spare;
            spare = loop {
                match create(&name, false) {
                    Ok(pipe) => break pipe,
                    // Too many instances for a moment: wait for the busy ones to finish.
                    Err(_) if failures < 20 => {
                        failures += 1;
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                    Err(_) => return,
                }
            };
            failures = 0;
            // Reap the finished ones.
            while connections.try_join_next().is_some() {}
            match slots.clone().try_acquire_owned() {
                Ok(slot) => {
                    let host = host.clone();
                    connections.spawn(async move {
                        let _slot = slot;
                        serve(connected, &*host).await;
                    });
                }
                Err(_) => {
                    connections.spawn(refuse_busy(connected));
                }
            }
        }
    }

    /// Reads one line of at most [`MAX_LINE_BYTES`]; `None` when there is none (a client that
    /// leaves, says nothing for too long, or sends too much).
    async fn read_line(pipe: &mut NamedPipeServer) -> Option<Vec<u8>> {
        let mut line = Vec::new();
        let mut reader = BufReader::new(pipe.take(MAX_LINE_BYTES as u64 + 2));
        match timeout(READ_WITHIN, reader.read_until(b'\n', &mut line)).await {
            Ok(Ok(n)) if n > 0 => Some(line),
            _ => None,
        }
    }

    /// Writes the response; the caller then drops the pipe. Dropping closes the server end and
    /// leaves what was written readable by the client (`DisconnectNamedPipe` would throw away what
    /// the client has not read yet, and tokio's `flush` does not wait for the client to read).
    async fn respond(pipe: &mut NamedPipeServer, response: &Response) {
        let line = response.to_line();
        let _ = timeout(WRITE_WITHIN, pipe.write_all(&line)).await;
    }

    async fn serve(mut pipe: NamedPipeServer, host: &dyn CliHost) {
        let Some(line) = read_line(&mut pipe).await else {
            return;
        };
        let response = match timeout(HANDLE_WITHIN, cli_api::handle_line(host, &line)).await {
            Ok(response) => response,
            Err(_) => Response::failure(ErrorInfo::new(
                ErrorCode::Internal,
                "Tomi took too long. Nothing was confirmed: check the app before sending again.",
            )),
        };
        respond(&mut pipe, &response).await;
    }

    async fn refuse_busy(mut pipe: NamedPipeServer) {
        let response = Response::failure(ErrorInfo::new(
            ErrorCode::Busy,
            "Tomi is busy with other requests.",
        ));
        respond(&mut pipe, &response).await;
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::io::{Read, Write};
        use std::sync::atomic::AtomicUsize;

        use tomi_cli_protocol::{Request, StatusInfo};

        use crate::core_api::SpaceState;

        /// A host that only answers `status`.
        struct Stub {
            on: AtomicBool,
            asked: AtomicUsize,
        }

        #[async_trait]
        impl CliHost for Stub {
            fn enabled(&self) -> bool {
                self.on.load(Ordering::SeqCst)
            }
            fn app_version(&self) -> String {
                "test".into()
            }
            fn core_status(&self) -> CoreStatus {
                self.asked.fetch_add(1, Ordering::SeqCst);
                CoreStatus {
                    paired: true,
                    space: SpaceState::Active,
                    unavailable: None,
                }
            }
            async fn prepare_files(
                &self,
                _paths: Vec<String>,
                _with_thumbnails: bool,
            ) -> Result<Vec<Attachment>, ErrorInfo> {
                Ok(Vec::new())
            }
            fn enqueue(&self, _draft: ItemDraft) -> JobView {
                unreachable!("these tests only ask for the status")
            }
            fn now_ms(&self) -> i64 {
                0
            }
        }

        fn unique_name(tag: &str) -> String {
            format!(
                r"\\.\pipe\tomi-share-cli-test-{}-{}-{}",
                std::process::id(),
                tag,
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            )
        }

        /// What the `tomi` tool does: open the pipe as a file, write a line, read a line.
        fn client(name: &str, bytes: &[u8]) -> std::io::Result<Vec<u8>> {
            let mut file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(name)?;
            file.write_all(bytes)?;
            file.flush()?;
            let mut answer = Vec::new();
            let mut byte = [0u8; 1];
            while file.read(&mut byte)? == 1 {
                answer.push(byte[0]);
                if byte[0] == b'\n' {
                    break;
                }
            }
            Ok(answer)
        }

        async fn spawn_server(name: &str, host: Arc<Stub>) -> tokio::task::JoinHandle<()> {
            let first = create(name, true).expect("the first instance");
            let name = name.to_string();
            tokio::spawn(async move { accept_loop(name, first, host).await })
        }

        async fn ask(name: &str, bytes: Vec<u8>) -> std::io::Result<Vec<u8>> {
            let name = name.to_string();
            tokio::task::spawn_blocking(move || client(&name, &bytes))
                .await
                .unwrap()
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_status_round_trips_over_a_real_pipe_several_times() {
            let name = unique_name("rt");
            let host = Arc::new(Stub {
                on: AtomicBool::new(true),
                asked: AtomicUsize::new(0),
            });
            let server = spawn_server(&name, host.clone()).await;
            for _ in 0..3 {
                let answer = ask(&name, Request::status().to_line()).await.unwrap();
                let r = Response::parse(&answer).unwrap();
                assert_eq!(
                    r.status,
                    Some(StatusInfo {
                        app_version: "test".into(),
                        paired: true,
                        can_send: true
                    })
                );
            }
            assert_eq!(host.asked.load(Ordering::SeqCst), 3);
            server.abort();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn garbage_and_a_disabled_app_get_an_answer_and_the_pipe_survives() {
            let name = unique_name("junk");
            let host = Arc::new(Stub {
                on: AtomicBool::new(true),
                asked: AtomicUsize::new(0),
            });
            let server = spawn_server(&name, host.clone()).await;
            let answer = ask(&name, b"not json at all\n".to_vec()).await.unwrap();
            let r = Response::parse(&answer).unwrap();
            assert_eq!(r.error.unwrap().code, ErrorCode::BadRequest);
            // A line with no newline, then the client closes: the server must not hang or die.
            let _ = tokio::task::spawn_blocking({
                let name = name.clone();
                move || {
                    let mut f = std::fs::OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(&name)
                        .unwrap();
                    f.write_all(b"{\"v\":1").unwrap();
                }
            })
            .await;
            host.on.store(false, Ordering::SeqCst);
            let answer = ask(&name, Request::status().to_line()).await.unwrap();
            let r = Response::parse(&answer).unwrap();
            assert_eq!(r.error.unwrap().code, ErrorCode::Disabled);
            host.on.store(true, Ordering::SeqCst);
            let answer = ask(&name, Request::status().to_line()).await.unwrap();
            assert!(Response::parse(&answer).unwrap().ok);
            server.abort();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn a_second_server_cannot_take_a_name_that_is_in_use() {
            let name = unique_name("first");
            let host = Arc::new(Stub {
                on: AtomicBool::new(true),
                asked: AtomicUsize::new(0),
            });
            let server = spawn_server(&name, host).await;
            assert!(
                create(&name, true).is_err(),
                "the first instance of a name already used must be refused"
            );
            server.abort();
        }

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        async fn stopping_closes_the_pipe() {
            let name = unique_name("stop");
            let host = Arc::new(Stub {
                on: AtomicBool::new(true),
                asked: AtomicUsize::new(0),
            });
            let server = spawn_server(&name, host).await;
            assert!(ask(&name, Request::status().to_line()).await.is_ok());
            server.abort();
            let _ = server.await;
            // Give the OS a moment to release the instances.
            tokio::time::sleep(Duration::from_millis(200)).await;
            let err = ask(&name, Request::status().to_line()).await.unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
        }

        #[test]
        fn the_security_descriptor_admits_only_the_current_user() {
            // The access list we build, read back from the pipe itself.
            use std::os::windows::io::AsRawHandle;
            use windows_sys::Win32::Foundation::LocalFree;
            use windows_sys::Win32::Security::Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
                SDDL_REVISION_1, SE_KERNEL_OBJECT,
            };
            use windows_sys::Win32::Security::DACL_SECURITY_INFORMATION;

            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let sddl = rt.block_on(async {
                let name = unique_name("acl");
                let pipe = create(&name, true).unwrap();
                let mut descriptor = std::ptr::null_mut();
                // SAFETY: the handle is the open pipe; the descriptor it returns is freed below.
                let status = unsafe {
                    GetSecurityInfo(
                        pipe.as_raw_handle().cast(),
                        SE_KERNEL_OBJECT,
                        DACL_SECURITY_INFORMATION,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        &mut descriptor,
                    )
                };
                assert_eq!(status, 0, "GetSecurityInfo");
                let sddl = sddl_text(descriptor);
                // SAFETY: allocated by the call above and no longer used.
                unsafe { LocalFree(descriptor.cast()) };
                sddl
            });
            // The expected list goes through the same conversion: Windows prints a well-known SID
            // by its alias (the built-in administrator of a CI runner reads `LA`, not `S-1-5-21-...-500`).
            let sid = tomi_cli_protocol::current_user_sid().unwrap();
            let mut expected = std::ptr::null_mut();
            let wide: Vec<u16> = format!("D:P(A;;FA;;;{sid})")
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            // SAFETY: NUL-terminated UTF-16 string; the descriptor is freed below.
            let ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    wide.as_ptr(),
                    SDDL_REVISION_1,
                    &mut expected,
                    std::ptr::null_mut(),
                )
            };
            assert_ne!(ok, 0);
            let expected_text = sddl_text(expected);
            // SAFETY: allocated by the call above and no longer used.
            unsafe { LocalFree(expected.cast()) };
            assert_eq!(sddl, expected_text);
        }

        /// The DACL of a security descriptor, as SDDL text.
        fn sddl_text(descriptor: *mut std::ffi::c_void) -> String {
            use windows_sys::Win32::Foundation::LocalFree;
            use windows_sys::Win32::Security::Authorization::{
                ConvertSecurityDescriptorToStringSecurityDescriptorW, SDDL_REVISION_1,
            };
            use windows_sys::Win32::Security::DACL_SECURITY_INFORMATION;

            let mut text = std::ptr::null_mut();
            // SAFETY: a valid descriptor, owned by the caller.
            let ok = unsafe {
                ConvertSecurityDescriptorToStringSecurityDescriptorW(
                    descriptor,
                    SDDL_REVISION_1,
                    DACL_SECURITY_INFORMATION,
                    &mut text,
                    std::ptr::null_mut(),
                )
            };
            assert_ne!(ok, 0);
            let mut len = 0;
            // SAFETY: NUL-terminated string allocated by the call above, freed right after the copy.
            let out = unsafe {
                while *text.add(len) != 0 {
                    len += 1;
                }
                String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
            };
            // SAFETY: allocated by the conversion above and no longer used.
            unsafe { LocalFree(text.cast()) };
            out
        }
    }
}

#[cfg(test)]
mod server_tests {
    use std::time::Duration;

    use tokio::sync::oneshot;

    use super::*;

    /// Signals on drop, so tests can observe deterministically that a spawned task was aborted.
    struct DropSignal(Option<oneshot::Sender<()>>);

    impl Drop for DropSignal {
        fn drop(&mut self) {
            if let Some(tx) = self.0.take() {
                let _ = tx.send(());
            }
        }
    }

    #[tokio::test]
    async fn stop_during_start_aborts_newly_opened_task_and_stays_not_listening() {
        let server = Arc::new(CliServer::new());
        let (entered_tx, entered_rx) = oneshot::channel();
        let (resume_tx, resume_rx) = oneshot::channel();
        let (aborted_tx, aborted_rx) = oneshot::channel();

        let start = {
            let server = server.clone();
            tokio::spawn(async move {
                server
                    .start_with(move |_on_exit| async move {
                        let _ = entered_tx.send(());
                        let _ = resume_rx.await;
                        let signal = DropSignal(Some(aborted_tx));
                        Some(tauri::async_runtime::spawn(async move {
                            let _signal = signal;
                            std::future::pending::<()>().await;
                        }))
                    })
                    .await
            })
        };

        entered_rx.await.unwrap();
        // `stop()` runs while `open` is still awaiting: the generation moves on and `wanted` drops.
        server.stop();
        assert!(!server.is_listening());

        resume_tx.send(()).unwrap();
        let started = start.await.unwrap();
        assert!(!started, "stale start must report false after stop");
        assert!(
            !server.is_listening(),
            "stale start must not leave listening=true"
        );
        assert!(
            server.lock().task.is_none(),
            "stale task must not be stored"
        );
        tokio::time::timeout(Duration::from_secs(2), aborted_rx)
            .await
            .expect("stale task must be aborted promptly")
            .unwrap();
    }

    #[tokio::test]
    async fn a_newer_start_supersedes_an_in_flight_start() {
        let server = Arc::new(CliServer::new());
        let (entered_tx, entered_rx) = oneshot::channel();
        let (resume_tx, resume_rx) = oneshot::channel();
        let (stale_aborted_tx, stale_aborted_rx) = oneshot::channel();
        let (fresh_aborted_tx, mut fresh_aborted_rx) = oneshot::channel();

        let stale_start = {
            let server = server.clone();
            tokio::spawn(async move {
                server
                    .start_with(move |_on_exit| async move {
                        let _ = entered_tx.send(());
                        let _ = resume_rx.await;
                        let signal = DropSignal(Some(stale_aborted_tx));
                        Some(tauri::async_runtime::spawn(async move {
                            let _signal = signal;
                            std::future::pending::<()>().await;
                        }))
                    })
                    .await
            })
        };

        entered_rx.await.unwrap();
        // A stop followed by a fresh start completes while the earlier start is still in `open`.
        server.stop();
        let fresh_started = server
            .start_with(move |_on_exit| async move {
                let signal = DropSignal(Some(fresh_aborted_tx));
                Some(tauri::async_runtime::spawn(async move {
                    let _signal = signal;
                    std::future::pending::<()>().await;
                }))
            })
            .await;
        assert!(fresh_started);
        assert!(server.is_listening());

        // Now the earlier start finishes opening: it must abort itself and leave the fresh one live.
        resume_tx.send(()).unwrap();
        assert!(!stale_start.await.unwrap());
        tokio::time::timeout(Duration::from_secs(2), stale_aborted_rx)
            .await
            .expect("superseded task must be aborted")
            .unwrap();
        assert!(
            server.is_listening(),
            "fresh server must stay listening after stale start resolves"
        );
        assert!(
            fresh_aborted_rx.try_recv().is_err(),
            "fresh task must still be running"
        );

        server.stop();
        assert!(!server.is_listening());
        tokio::time::timeout(Duration::from_secs(2), fresh_aborted_rx)
            .await
            .expect("stop must abort the fresh task")
            .unwrap();
    }
}
