//! Opportunistic LAN shortcut for the blobs of a history transfer
//! (`docs/lan-history-transfer.md`).
//!
//! The sender may serve the **already encrypted** parts and files of one transfer to the
//! recipient over TCP, on the local network. The relay stays the source of truth: it holds
//! every blob, the ordered log and the signed manifest, and any failure here falls back to it.
//!
//! Both ends prove they hold the history key `HK` of the transfer before anything is served:
//!
//! ```text
//! LK = HKDF-SHA256(salt = transfer_id, ikm = HK, info = "tomi/v1/hkdf/lan-transfer-session")
//! C -> S   "TLN1" || client_random(16)
//! S -> C   server_random(16)
//! CK = HKDF-SHA256(salt = client_random || server_random, ikm = LK,
//!                  info = "tomi/v1/hkdf/lan-transfer-connection")
//! C -> S   frame(HELLO)          S -> C   frame(HELLO)
//! C -> S   frame(GetRange)       S -> C   frame(Data | NotFound | Error)     (repeated)
//! frame    = u32be len || XChaCha20-Poly1305(CK, nonce, plaintext)
//! nonce    = direction(1) || counter u64be(8) || 0(15)
//! ```
//!
//! The counters restart with every connection, which is why the frames are sealed under `CK`
//! and not under `LK`: a nonce is never used twice with one key, and the frames recorded on
//! one connection are worth nothing on another.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use crate::crypto::{
    aead_open, aead_seal, hkdf_key, labels, parse_uuid, random_array, KEY_LEN, NONCE_LEN,
};
use crate::error::{CoreError, Result};
use crate::format::TAG_LEN;
use crate::HistoryKey;

/// Largest ciphertext of a frame.
pub const MAX_LAN_FRAME: usize = 2 * 1024 * 1024 + 4096;
/// Most blob bytes one `Data` answer carries.
pub const MAX_LAN_CHUNK: usize = 2 * 1024 * 1024;
/// Time given to one address to connect and prove it holds the key.
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// Time given to receive or send one frame, and longest silence of an idle client.
const IO_TIMEOUT: Duration = Duration::from_secs(10);
/// Connections served at once; the next ones wait in the backlog of the socket.
const MAX_CONNECTIONS: usize = 2;
/// How often the accepting thread looks at its listener and at the stop flag.
const ACCEPT_POLL: Duration = Duration::from_millis(20);
/// Longest nap of a serving thread waiting on its socket: what stopping a server can take.
const SERVE_POLL: Duration = Duration::from_millis(20);

const MAGIC: &[u8; 4] = b"TLN1";
const RANDOM_LEN: usize = 16;

const TO_SERVER: u8 = 0x01;
const TO_CLIENT: u8 = 0x02;

const HELLO: u8 = 0x00;
const GET_RANGE: u8 = 0x01;
const REQUEST_LEN: usize = 1 + 16 + 8 + 4;
const DATA: u8 = 0x01;
const NOT_FOUND: u8 = 0x02;
const ERROR: u8 = 0x03;

fn net(reason: &str) -> CoreError {
    CoreError::Network {
        reason: format!("lan: {reason}"),
    }
}

/// `LK`, the key both ends of one transfer derive from its history key. Zeroized on drop;
/// `Debug` never prints it.
#[derive(Clone)]
pub struct LanSessionKey {
    key: Zeroizing<[u8; KEY_LEN]>,
}

impl LanSessionKey {
    pub fn derive(history_key: &HistoryKey, transfer_id: &str) -> Result<Self> {
        let tid = parse_uuid(transfer_id, "transfer id")?;
        Ok(Self {
            key: hkdf_key(Some(&tid), history_key.raw(), labels::HKDF_LAN_SESSION)?,
        })
    }

    /// `CK`, the key of the frames of one connection.
    fn connection(
        &self,
        client_random: &[u8; RANDOM_LEN],
        server_random: &[u8; RANDOM_LEN],
    ) -> Result<Zeroizing<[u8; KEY_LEN]>> {
        let mut salt = [0u8; 2 * RANDOM_LEN];
        salt[..RANDOM_LEN].copy_from_slice(client_random);
        salt[RANDOM_LEN..].copy_from_slice(server_random);
        hkdf_key(Some(&salt), &*self.key, labels::HKDF_LAN_CONNECTION)
    }
}

impl std::fmt::Debug for LanSessionKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LanSessionKey(<redacted>)")
    }
}

/// One direction of one connection: its key and the number of the next frame.
struct FrameCipher {
    key: Zeroizing<[u8; KEY_LEN]>,
    direction: u8,
    counter: u64,
}

impl FrameCipher {
    fn new(key: &Zeroizing<[u8; KEY_LEN]>, direction: u8) -> Self {
        Self {
            key: key.clone(),
            direction,
            counter: 0,
        }
    }

    fn next_nonce(&mut self) -> Result<[u8; NONCE_LEN]> {
        let mut nonce = [0u8; NONCE_LEN];
        nonce[0] = self.direction;
        nonce[1..9].copy_from_slice(&self.counter.to_be_bytes());
        self.counter = self
            .counter
            .checked_add(1)
            .ok_or_else(|| net("frame counter exhausted"))?;
        Ok(nonce)
    }
}

fn write_frame<W: Write>(w: &mut W, cipher: &mut FrameCipher, plain: &[u8]) -> Result<()> {
    if plain.len() + TAG_LEN > MAX_LAN_FRAME {
        return Err(net("frame too long"));
    }
    let nonce = cipher.next_nonce()?;
    let sealed = aead_seal(&cipher.key, &nonce, labels::AAD_LAN_FRAME, plain)?;
    let len = u32::try_from(sealed.len()).map_err(|_| net("frame too long"))?;
    let mut out = Vec::with_capacity(4 + sealed.len());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&sealed);
    w.write_all(&out).map_err(|_| net("write failed"))
}

/// Reads one frame of at most `max_plain` plaintext bytes (the bound is checked before
/// anything is allocated) and opens it as the next frame of its direction.
fn read_frame<R: Read>(r: &mut R, cipher: &mut FrameCipher, max_plain: usize) -> Result<Vec<u8>> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len).map_err(|_| net("read failed"))?;
    let len = u32::from_be_bytes(len) as usize;
    if len < TAG_LEN || len > MAX_LAN_FRAME.min(max_plain.saturating_add(TAG_LEN)) {
        return Err(net("frame length"));
    }
    let mut sealed = vec![0u8; len];
    r.read_exact(&mut sealed)
        .map_err(|_| net("truncated frame"))?;
    let nonce = cipher.next_nonce()?;
    aead_open(&cipher.key, &nonce, labels::AAD_LAN_FRAME, &sealed)
}

/// A socket with a deadline for everything read or written through it, so that a peer that
/// trickles bytes cannot hold a connection longer than that.
///
/// A client blocks on its socket with a timeout. A server cannot: nothing wakes a blocked read
/// when it is told to stop (`shutdown` from another thread does not on Windows). Its sockets
/// are non-blocking and polled, the stop flag being looked at between two tries.
struct Timed<'a> {
    stream: &'a TcpStream,
    deadline: Instant,
    /// `Some`: a non-blocking socket, given up when the flag is set.
    stop: Option<&'a AtomicBool>,
}

impl<'a> Timed<'a> {
    fn new(stream: &'a TcpStream, within: Duration) -> Self {
        Self {
            stream,
            deadline: Instant::now() + within,
            stop: None,
        }
    }

    /// For a non-blocking socket.
    fn polled(stream: &'a TcpStream, within: Duration, stop: &'a AtomicBool) -> Self {
        Self {
            stop: Some(stop),
            ..Self::new(stream, within)
        }
    }

    fn remaining(&self) -> io::Result<Duration> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(left.max(Duration::from_millis(1)))
    }

    /// Runs `op` until the socket is ready, the deadline passes or the server stops.
    fn poll(
        &self,
        stop: &AtomicBool,
        mut op: impl FnMut() -> io::Result<usize>,
    ) -> io::Result<usize> {
        let mut nap = Duration::from_millis(1);
        loop {
            if stop.load(Ordering::SeqCst) {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            let left = self.remaining()?;
            match op() {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(nap.min(left));
                    nap = (nap * 2).min(SERVE_POLL);
                }
                done => return done,
            }
        }
    }
}

impl Read for Timed<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut stream = self.stream;
        match self.stop {
            Some(stop) => self.poll(stop, || stream.read(buf)),
            None => {
                stream.set_read_timeout(Some(self.remaining()?))?;
                stream.read(buf)
            }
        }
    }
}

impl Write for Timed<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut stream = self.stream;
        match self.stop {
            Some(stop) => self.poll(stop, || stream.write(buf)),
            None => {
                stream.set_write_timeout(Some(self.remaining()?))?;
                stream.write(buf)
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Server
// ---------------------------------------------------------------------------

/// Serves the blobs of one transfer, and nothing else.
pub struct LanBlobServer;

impl LanBlobServer {
    /// Listens on `bind` (`0.0.0.0:0` in the apps) and serves `blobs` to whoever holds `key`.
    /// `blobs` is the whole allowlist: a request names a blob id, never a path.
    pub fn start(
        bind: SocketAddr,
        key: LanSessionKey,
        blobs: HashMap<[u8; 16], PathBuf>,
    ) -> Result<LanServerHandle> {
        let listener = TcpListener::bind(bind).map_err(|_| net("cannot listen"))?;
        listener
            .set_nonblocking(true)
            .map_err(|_| net("cannot listen"))?;
        let addr = listener.local_addr().map_err(|_| net("cannot listen"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Served {
            key,
            blobs,
            stop: stop.clone(),
        });
        let thread = std::thread::Builder::new()
            .name("tomi-lan-accept".into())
            .spawn(move || accept_loop(&listener, &shared))
            .map_err(|_| net("cannot start a thread"))?;
        Ok(LanServerHandle {
            addr,
            stop,
            thread: Some(thread),
        })
    }
}

/// A running [`LanBlobServer`]. Whoever started it owns it: dropping the handle closes the
/// listener and the connections, and returns once every thread of the server has ended (within
/// a few tens of milliseconds, whatever the clients do).
pub struct LanServerHandle {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl LanServerHandle {
    /// The address the server listens on (its port is the one to advertise).
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Same as dropping the handle.
    pub fn stop(self) {}
}

impl std::fmt::Debug for LanServerHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LanServerHandle").finish_non_exhaustive()
    }
}

impl Drop for LanServerHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Served {
    key: LanSessionKey,
    blobs: HashMap<[u8; 16], PathBuf>,
    stop: Arc<AtomicBool>,
}

fn accept_loop(listener: &TcpListener, shared: &Arc<Served>) {
    let mut workers: Vec<JoinHandle<()>> = Vec::new();
    while !shared.stop.load(Ordering::SeqCst) {
        workers.retain(|worker| !worker.is_finished());
        if workers.len() >= MAX_CONNECTIONS {
            std::thread::sleep(ACCEPT_POLL);
            continue;
        }
        let Ok((stream, peer)) = listener.accept() else {
            std::thread::sleep(ACCEPT_POLL);
            continue;
        };
        // Only neighbours: a machine with a public address does not answer the internet.
        if !is_local_peer(peer.ip()) {
            continue;
        }
        // Inherited from the listener on some systems only.
        if stream.set_nonblocking(true).is_err() {
            continue;
        }
        let served = shared.clone();
        let worker = std::thread::Builder::new()
            .name("tomi-lan-serve".into())
            .spawn(move || {
                // Whatever went wrong, the connection is closed and the client falls back.
                let _ = serve(&stream, &served);
                let _ = stream.shutdown(Shutdown::Both);
            });
        if let Ok(worker) = worker {
            workers.push(worker);
        }
    }
    // Each one sees the flag within a nap.
    for worker in workers {
        let _ = worker.join();
    }
}

/// The handshake of the server side, through `io`: the client proves first, so that a
/// stranger learns nothing but 16 random bytes.
fn accept_handshake(io: &mut Timed<'_>, key: &LanSessionKey) -> Result<(FrameCipher, FrameCipher)> {
    let _ = io.stream.set_nodelay(true);
    let mut magic = [0u8; 4];
    let mut client_random = [0u8; RANDOM_LEN];
    io.read_exact(&mut magic).map_err(|_| net("read failed"))?;
    if &magic != MAGIC {
        return Err(net("not this protocol"));
    }
    io.read_exact(&mut client_random)
        .map_err(|_| net("read failed"))?;
    let server_random: [u8; RANDOM_LEN] = random_array()?;
    io.write_all(&server_random)
        .map_err(|_| net("write failed"))?;
    let ck = key.connection(&client_random, &server_random)?;
    let mut recv = FrameCipher::new(&ck, TO_SERVER);
    let mut send = FrameCipher::new(&ck, TO_CLIENT);
    if read_frame(io, &mut recv, 1)? != [HELLO] {
        return Err(net("handshake"));
    }
    write_frame(io, &mut send, &[HELLO])?;
    Ok((recv, send))
}

fn serve(stream: &TcpStream, served: &Served) -> Result<()> {
    let timed = |within| Timed::polled(stream, within, &served.stop);
    let (mut recv, mut send) =
        accept_handshake(&mut timed(DEFAULT_CONNECT_TIMEOUT * 2), &served.key)?;
    loop {
        let request = read_frame(&mut timed(IO_TIMEOUT), &mut recv, REQUEST_LEN)?;
        let answer = answer(&request, &served.blobs);
        write_frame(&mut timed(IO_TIMEOUT), &mut send, &answer)?;
    }
}

fn parse_request(request: &[u8]) -> Option<([u8; 16], u64, u32)> {
    if request.len() != REQUEST_LEN || request[0] != GET_RANGE {
        return None;
    }
    Some((
        request[1..17].try_into().ok()?,
        u64::from_be_bytes(request[17..25].try_into().ok()?),
        u32::from_be_bytes(request[25..29].try_into().ok()?),
    ))
}

fn answer(request: &[u8], blobs: &HashMap<[u8; 16], PathBuf>) -> Vec<u8> {
    let Some((blob_id, offset, len)) = parse_request(request) else {
        return vec![ERROR];
    };
    let Some(path) = blobs.get(&blob_id) else {
        return vec![NOT_FOUND];
    };
    match read_range(path, offset, len) {
        Ok(data) => data,
        Err(e) if e.kind() == io::ErrorKind::NotFound => vec![NOT_FOUND],
        Err(_) => vec![ERROR],
    }
}

/// A `Data` answer: at most `len` (and [`MAX_LAN_CHUNK`]) bytes of the file from `offset`.
fn read_range(path: &Path, offset: u64, len: u32) -> io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    if len == 0 || offset >= size {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let n = u64::from(len).min(MAX_LAN_CHUNK as u64).min(size - offset) as usize;
    let mut out = vec![0u8; 1 + n];
    out[0] = DATA;
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(&mut out[1..])?;
    Ok(out)
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

/// The recipient side of one connection.
pub struct LanBlobClient {
    stream: TcpStream,
    peer: SocketAddr,
    send: FrameCipher,
    recv: FrameCipher,
    /// A failure leaves the stream and the counters in an unknown state: nothing more.
    broken: bool,
}

impl std::fmt::Debug for LanBlobClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LanBlobClient").finish_non_exhaustive()
    }
}

impl LanBlobClient {
    /// Tries the addresses in order and keeps the first one that accepts the connection and
    /// proves it holds `key`, each within `connect_timeout`.
    pub fn connect_first(
        addrs: &[SocketAddr],
        key: LanSessionKey,
        connect_timeout: Duration,
    ) -> Result<Self> {
        let mut last = net("no address");
        for addr in addrs {
            match Self::connect(*addr, &key, connect_timeout) {
                Ok(client) => return Ok(client),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn connect(addr: SocketAddr, key: &LanSessionKey, timeout: Duration) -> Result<Self> {
        let stream =
            TcpStream::connect_timeout(&addr, timeout).map_err(|_| net("cannot connect"))?;
        let _ = stream.set_nodelay(true);
        let (send, recv) = {
            let mut io = Timed::new(&stream, timeout);
            let client_random: [u8; RANDOM_LEN] = random_array()?;
            let mut opening = MAGIC.to_vec();
            opening.extend_from_slice(&client_random);
            io.write_all(&opening).map_err(|_| net("write failed"))?;
            let mut server_random = [0u8; RANDOM_LEN];
            io.read_exact(&mut server_random)
                .map_err(|_| net("read failed"))?;
            let ck = key.connection(&client_random, &server_random)?;
            let mut send = FrameCipher::new(&ck, TO_SERVER);
            let mut recv = FrameCipher::new(&ck, TO_CLIENT);
            write_frame(&mut io, &mut send, &[HELLO])?;
            if read_frame(&mut io, &mut recv, 1)? != [HELLO] {
                return Err(net("handshake"));
            }
            (send, recv)
        };
        Ok(Self {
            stream,
            peer: addr,
            send,
            recv,
            broken: false,
        })
    }

    /// The address that answered.
    pub fn peer_addr(&self) -> SocketAddr {
        self.peer
    }

    /// Up to `len` bytes of a blob from `offset` (fewer at the end of the blob, or when `len`
    /// is above [`MAX_LAN_CHUNK`]). `None` when the peer does not serve this blob. An error
    /// (network, authentication, truncation, an answer longer than asked) ends the
    /// connection.
    pub fn get_blob_range(
        &mut self,
        blob_id: [u8; 16],
        offset: u64,
        len: u64,
    ) -> Result<Option<Vec<u8>>> {
        if self.broken {
            return Err(net("connection already failed"));
        }
        let result = self.request(blob_id, offset, len);
        if result.is_err() {
            self.broken = true;
            let _ = self.stream.shutdown(Shutdown::Both);
        }
        result
    }

    fn request(&mut self, blob_id: [u8; 16], offset: u64, len: u64) -> Result<Option<Vec<u8>>> {
        let asked = len.min(MAX_LAN_CHUNK as u64) as u32;
        if asked == 0 {
            return Err(CoreError::input("empty range"));
        }
        let mut request = Vec::with_capacity(REQUEST_LEN);
        request.push(GET_RANGE);
        request.extend_from_slice(&blob_id);
        request.extend_from_slice(&offset.to_be_bytes());
        request.extend_from_slice(&asked.to_be_bytes());
        let mut io = Timed::new(&self.stream, IO_TIMEOUT);
        write_frame(&mut io, &mut self.send, &request)?;
        let mut answer = read_frame(&mut io, &mut self.recv, asked as usize + 1)?;
        match answer.first() {
            Some(&DATA) if answer.len() > 1 => {
                answer.remove(0);
                Ok(Some(answer))
            }
            Some(&NOT_FOUND) if answer.len() == 1 => Ok(None),
            _ => Err(net("bad answer")),
        }
    }
}

// ---------------------------------------------------------------------------
// Addresses
// ---------------------------------------------------------------------------

/// RFC 1918 IPv4 or unique local IPv6: what is worth telling the other device.
fn is_lan_candidate(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private(),
        IpAddr::V6(v6) => is_unique_local(v6),
    }
}

fn is_unique_local(ip: Ipv6Addr) -> bool {
    ip.segments()[0] & 0xfe00 == 0xfc00
}

/// Who a server answers to.
pub(crate) fn is_local_peer(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => is_local_peer(IpAddr::V4(v4)),
            None => v6.is_loopback() || is_unique_local(v6) || v6.segments()[0] & 0xffc0 == 0xfe80,
        },
    }
}

/// The private addresses of this device on the interfaces of its default routes, with `port`.
/// Connecting a UDP socket only asks the system which address it would send from: no packet
/// leaves (the destinations are documentation addresses). Empty when there is none.
pub fn local_lan_candidates(port: u16) -> Vec<SocketAddr> {
    [
        ("0.0.0.0:0", "192.0.2.1:80"),
        ("[::]:0", "[2001:db8::1]:80"),
    ]
    .iter()
    .filter_map(|(bind, probe)| {
        let socket = UdpSocket::bind(bind).ok()?;
        socket.connect(probe).ok()?;
        let ip = socket.local_addr().ok()?.ip();
        is_lan_candidate(ip).then_some(SocketAddr::new(ip, port))
    })
    .collect()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// A sender that misbehaves, for the tests of the engine.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    #[derive(Clone, Copy)]
    pub(crate) enum Fault {
        /// Gives half of what the first request asks, then hangs up and stops listening.
        DropMidBlob,
        /// Answers every request with the right length and wrong bytes.
        WrongBytes,
    }

    /// Serves one connection after another until `Fault` says to stop. The thread is
    /// detached: with `WrongBytes` it lives as long as the test process.
    pub(crate) fn faulty_server(
        key: LanSessionKey,
        blobs: HashMap<[u8; 16], PathBuf>,
        fault: Fault,
    ) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            while let Ok((stream, _)) = listener.accept() {
                let mut io = Timed::new(&stream, IO_TIMEOUT);
                let Ok((mut recv, mut send)) = accept_handshake(&mut io, &key) else {
                    continue;
                };
                while let Ok(request) =
                    read_frame(&mut Timed::new(&stream, IO_TIMEOUT), &mut recv, REQUEST_LEN)
                {
                    let mut out = answer(&request, &blobs);
                    match fault {
                        Fault::DropMidBlob => out.truncate(1 + (out.len() - 1) / 2),
                        Fault::WrongBytes => out.iter_mut().skip(1).for_each(|b| *b ^= 0x55),
                    }
                    let mut io = Timed::new(&stream, IO_TIMEOUT);
                    if write_frame(&mut io, &mut send, &out).is_err()
                        || matches!(fault, Fault::DropMidBlob)
                    {
                        break;
                    }
                }
                if matches!(fault, Fault::DropMidBlob) {
                    return;
                }
            }
        });
        addr
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRANSFER: &str = "22222222-2222-4222-8222-222222222222";
    const OTHER: &str = "33333333-3333-4333-8333-333333333333";
    const BLOB: [u8; 16] = [7; 16];
    /// For the connections expected to fail.
    const QUICK: Duration = Duration::from_millis(500);

    fn loopback() -> SocketAddr {
        "127.0.0.1:0".parse().unwrap()
    }

    fn key(hk: &HistoryKey, tid: &str) -> LanSessionKey {
        LanSessionKey::derive(hk, tid).unwrap()
    }

    /// A server with one blob of `len` bytes.
    fn serving(len: usize) -> (HistoryKey, LanServerHandle, Vec<u8>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        let path = dir.path().join("blob");
        std::fs::write(&path, &data).unwrap();
        let hk = HistoryKey::generate().unwrap();
        let server = LanBlobServer::start(
            loopback(),
            key(&hk, TRANSFER),
            HashMap::from([(BLOB, path)]),
        )
        .unwrap();
        (hk, server, data, dir)
    }

    fn client(hk: &HistoryKey, server: &LanServerHandle) -> Result<LanBlobClient> {
        LanBlobClient::connect_first(
            &[server.local_addr()],
            key(hk, TRANSFER),
            DEFAULT_CONNECT_TIMEOUT,
        )
    }

    #[test]
    fn a_blob_is_read_range_by_range_over_loopback() {
        let (hk, server, data, _dir) = serving(MAX_LAN_CHUNK + 70_000);
        let mut c = client(&hk, &server).unwrap();
        let total = data.len() as u64;
        let mut got = Vec::new();
        while (got.len() as u64) < total {
            let have = got.len() as u64;
            let part = c.get_blob_range(BLOB, have, total - have).unwrap().unwrap();
            assert!(part.len() <= MAX_LAN_CHUNK);
            got.extend(part);
        }
        assert_eq!(got, data);
        let middle = c.get_blob_range(BLOB, 1000, 16).unwrap().unwrap();
        assert_eq!(middle, data[1000..1016]);
        // Past the end: an error, which ends the connection.
        assert!(c.get_blob_range(BLOB, total, 1).is_err());
        assert!(c.get_blob_range(BLOB, 0, 1).is_err());
    }

    #[test]
    fn a_blob_outside_the_allowlist_is_not_found() {
        let (hk, server, data, _dir) = serving(100);
        let mut c = client(&hk, &server).unwrap();
        assert_eq!(c.get_blob_range([8; 16], 0, 10).unwrap(), None);
        // The connection is still good.
        assert_eq!(c.get_blob_range(BLOB, 0, 100).unwrap().unwrap(), data);
    }

    #[test]
    fn another_history_key_or_transfer_is_refused_at_the_connection() {
        let (hk, server, _data, _dir) = serving(100);
        let addrs = [server.local_addr()];
        let other = HistoryKey::generate().unwrap();
        let started = Instant::now();
        assert!(LanBlobClient::connect_first(&addrs, key(&other, TRANSFER), QUICK).is_err());
        assert!(LanBlobClient::connect_first(&addrs, key(&hk, OTHER), QUICK).is_err());
        assert!(started.elapsed() < IO_TIMEOUT);
        assert!(client(&hk, &server).is_ok());
    }

    #[test]
    fn a_tampered_replayed_or_redirected_frame_is_refused() {
        let hk = HistoryKey::generate().unwrap();
        let ck = key(&hk, TRANSFER).connection(&[1; 16], &[2; 16]).unwrap();
        let mut wire = Vec::new();
        let mut send = FrameCipher::new(&ck, TO_SERVER);
        write_frame(&mut wire, &mut send, b"first").unwrap();
        write_frame(&mut wire, &mut send, b"second").unwrap();
        let first_len = 4 + b"first".len() + TAG_LEN;
        let (first, second) = wire.split_at(first_len);

        let mut recv = FrameCipher::new(&ck, TO_SERVER);
        assert_eq!(read_frame(&mut &*first, &mut recv, 64).unwrap(), b"first");
        // Replayed: the counter moved on.
        assert!(read_frame(&mut &*first, &mut recv, 64).is_err());
        // Out of order.
        let mut recv = FrameCipher::new(&ck, TO_SERVER);
        assert!(read_frame(&mut &*second, &mut recv, 64).is_err());
        // Sent back to its author.
        let mut recv = FrameCipher::new(&ck, TO_CLIENT);
        assert!(read_frame(&mut &*first, &mut recv, 64).is_err());
        // Any byte of the ciphertext or of the tag.
        for i in 4..first.len() {
            let mut bad = first.to_vec();
            bad[i] ^= 1;
            let mut recv = FrameCipher::new(&ck, TO_SERVER);
            assert_eq!(
                read_frame(&mut bad.as_slice(), &mut recv, 64).unwrap_err(),
                CoreError::DecryptionFailed
            );
        }
        // Longer than the reader accepts, refused from the length alone.
        let mut recv = FrameCipher::new(&ck, TO_SERVER);
        assert!(read_frame(&mut u32::MAX.to_be_bytes().as_slice(), &mut recv, 64).is_err());
    }

    #[test]
    fn the_frames_of_one_connection_are_worth_nothing_on_another() {
        let (hk, server, _data, _dir) = serving(100);
        let client_random = [5u8; RANDOM_LEN];
        let open = || {
            let mut s = TcpStream::connect(server.local_addr()).unwrap();
            s.set_read_timeout(Some(IO_TIMEOUT)).unwrap();
            s.write_all(MAGIC).unwrap();
            s.write_all(&client_random).unwrap();
            let mut server_random = [0u8; RANDOM_LEN];
            s.read_exact(&mut server_random).unwrap();
            (s, server_random)
        };
        let (mut first, server_random) = open();
        let ck = key(&hk, TRANSFER)
            .connection(&client_random, &server_random)
            .unwrap();
        let mut hello = Vec::new();
        write_frame(&mut hello, &mut FrameCipher::new(&ck, TO_SERVER), &[HELLO]).unwrap();
        first.write_all(&hello).unwrap();
        let mut back = [0u8; 4 + 1 + TAG_LEN];
        first.read_exact(&mut back).unwrap();

        // The same bytes from the client, on a new connection: the server hangs up.
        let (mut second, again) = open();
        assert_ne!(again, server_random);
        second.write_all(&hello).unwrap();
        assert!(second.read_exact(&mut back).is_err());
    }

    #[test]
    fn an_answer_longer_than_asked_is_refused() {
        let hk = HistoryKey::generate().unwrap();
        let listener = TcpListener::bind(loopback()).unwrap();
        let addr = listener.local_addr().unwrap();
        let theirs = key(&hk, TRANSFER);
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut io = Timed::new(&stream, IO_TIMEOUT);
            let (mut recv, mut send) = accept_handshake(&mut io, &theirs).unwrap();
            read_frame(&mut io, &mut recv, REQUEST_LEN).unwrap();
            let _ = write_frame(&mut io, &mut send, &[DATA, 1, 2, 3, 4, 5]);
        });
        let mut c =
            LanBlobClient::connect_first(&[addr], key(&hk, TRANSFER), DEFAULT_CONNECT_TIMEOUT)
                .unwrap();
        assert!(c.get_blob_range(BLOB, 0, 4).is_err());
        server.join().unwrap();
    }

    #[test]
    fn a_third_connection_waits_for_a_free_slot() {
        let (hk, server, _data, _dir) = serving(100);
        let first = client(&hk, &server).unwrap();
        let _second = client(&hk, &server).unwrap();
        let addrs = [server.local_addr()];
        assert!(LanBlobClient::connect_first(&addrs, key(&hk, TRANSFER), QUICK).is_err());
        drop(first);
        assert!(client(&hk, &server).is_ok());
    }

    #[test]
    fn dropping_the_server_ends_it_even_with_connections_open() {
        let (hk, server, _data, _dir) = serving(100);
        let addr = server.local_addr();
        // One authenticated and idle, one that never says anything.
        let mut idle = client(&hk, &server).unwrap();
        let _silent = TcpStream::connect(addr).unwrap();
        std::thread::sleep(ACCEPT_POLL * 5);
        let started = Instant::now();
        drop(server);
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(idle.get_blob_range(BLOB, 0, 1).is_err());
        assert!(LanBlobClient::connect_first(&[addr], key(&hk, TRANSFER), QUICK).is_err());
    }

    #[test]
    fn only_private_addresses_are_candidates() {
        for yes in [
            "10.0.0.1",
            "172.16.5.4",
            "192.168.1.20",
            "fd00::1",
            "fc00::2",
        ] {
            assert!(is_lan_candidate(yes.parse().unwrap()), "{yes}");
        }
        for no in [
            "127.0.0.1",
            "0.0.0.0",
            "169.254.1.1",
            "224.0.0.251",
            "8.8.8.8",
            "100.64.0.1",
            "::1",
            "::",
            "fe80::1",
            "ff02::1",
            "2001:db8::1",
        ] {
            assert!(!is_lan_candidate(no.parse().unwrap()), "{no}");
        }
        for c in local_lan_candidates(4242) {
            assert!(is_lan_candidate(c.ip()));
            assert_eq!(c.port(), 4242);
        }
    }

    #[test]
    fn a_server_answers_neighbours_only() {
        for yes in [
            "127.0.0.1",
            "192.168.1.20",
            "169.254.1.1",
            "::ffff:10.0.0.1",
        ] {
            assert!(is_local_peer(yes.parse().unwrap()), "{yes}");
        }
        for no in ["8.8.8.8", "::ffff:8.8.8.8", "2001:db8::1"] {
            assert!(!is_local_peer(no.parse().unwrap()), "{no}");
        }
    }

    #[test]
    fn the_key_is_never_printed() {
        let hk = HistoryKey::generate().unwrap();
        assert_eq!(
            format!("{:?}", key(&hk, TRANSFER)),
            "LanSessionKey(<redacted>)"
        );
    }
}
