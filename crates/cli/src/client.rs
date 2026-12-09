//! The way to the Tomi app: a local named pipe, Windows only.

use tomi_cli_protocol::{Request, Response};

// Which variants are built depends on the platform: the pipe code is Windows only, `Unsupported` is not.
#[allow(dead_code)]
#[derive(Debug)]
pub enum ClientError {
    /// Not a Windows PC: the app this talks to only exists there.
    Unsupported,
    /// Nothing listens on the pipe: the app is not running, or the command line is off.
    Unreachable,
    /// The app did not answer in time.
    Timeout,
    /// The app answered something that is not a response of this protocol.
    BadAnswer,
    /// Another failure of the pipe.
    Io(String),
}

#[cfg(not(windows))]
pub fn exchange(_request: &Request) -> Result<Response, ClientError> {
    Err(ClientError::Unsupported)
}

/// One request, one response. The pipe is the current user's own: its name carries their SID and
/// the app only lets that user in.
#[cfg(windows)]
pub fn exchange(request: &Request) -> Result<Response, ClientError> {
    use std::sync::mpsc;
    use std::time::Duration;

    // A description of big files can take a while: a little longer than the app's own limit (60 s).
    const ANSWER_WITHIN: Duration = Duration::from_secs(75);

    let name = tomi_cli_protocol::pipe_name().map_err(|e| ClientError::Io(e.to_string()))?;
    let line = request.to_line();
    let (tx, rx) = mpsc::channel();
    // A thread, so that the wait has a limit (a blocking read on a pipe has none).
    std::thread::spawn(move || {
        let _ = tx.send(talk(&name, &line));
    });
    match rx.recv_timeout(ANSWER_WITHIN) {
        Ok(result) => result,
        Err(_) => Err(ClientError::Timeout),
    }
}

#[cfg(windows)]
fn talk(name: &str, line: &[u8]) -> Result<Response, ClientError> {
    use std::fs::OpenOptions;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::time::{Duration, Instant};

    use tomi_cli_protocol::MAX_LINE_BYTES;

    /// `ERROR_PIPE_BUSY`: every instance of the pipe is taken for a moment.
    const PIPE_BUSY: i32 = 231;

    let started = Instant::now();
    let mut pipe = loop {
        match OpenOptions::new().read(true).write(true).open(name) {
            Ok(pipe) => break pipe,
            Err(e) if e.raw_os_error() == Some(PIPE_BUSY) && started.elapsed().as_secs() < 3 => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(ClientError::Unreachable)
            }
            Err(e) => return Err(ClientError::Io(e.to_string())),
        }
    };
    pipe.write_all(line)
        .and_then(|()| pipe.flush())
        .map_err(|e| ClientError::Io(e.to_string()))?;

    let mut answer = Vec::new();
    BufReader::new((&mut pipe).take(MAX_LINE_BYTES as u64 + 1))
        .read_until(b'\n', &mut answer)
        .map_err(|e| ClientError::Io(e.to_string()))?;
    Response::parse(&answer).ok_or(ClientError::BadAnswer)
}
