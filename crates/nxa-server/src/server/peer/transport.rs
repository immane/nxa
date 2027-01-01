//! One authenticated child per binding. A reader can always withdraw the
//! grant and settle callbacks even while the synchronous owner is dispatching.
use super::{Binding, ConnectionGrant, ExtensionControl, LIMIT, MAX_ID, Server, control, fields};
use serde_json::{Value, json};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

const FAILED: &str = "private peer unavailable";
const WRITE: Duration = Duration::from_secs(3);
const CALLBACKS: usize = 8;

struct Reader {
    socket: UnixStream,
    until: Instant,
}
impl Read for Reader {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.socket.set_read_timeout(Some(remaining(self.until)?))?;
        self.socket.read(bytes)
    }
}

fn remaining(until: Instant) -> io::Result<Duration> {
    until
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| io::ErrorKind::TimedOut.into())
}

fn receive(reader: &mut BufReader<Reader>, until: Instant) -> Option<Value> {
    reader.get_mut().until = until;
    let mut line = String::new();
    reader
        .by_ref()
        .take(LIMIT as u64)
        .read_line(&mut line)
        .ok()?;
    if !line.ends_with('\n') {
        return None;
    }
    let frame = nxa_validation::parse_document_object(&line, LIMIT).ok()?;
    (Instant::now() < until && frame["v"] == 2).then_some(frame)
}

fn write_frame(mut socket: &UnixStream, frame: &Value, until: Instant) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(frame)?;
    if bytes.len() >= LIMIT {
        return Err(io::ErrorKind::InvalidData.into());
    }
    bytes.push(b'\n');
    let mut tail = bytes.as_slice();
    while !tail.is_empty() {
        socket.set_write_timeout(Some(remaining(until)?))?;
        let n = socket.write(tail)?;
        if n == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        tail = &tail[n..];
    }
    Ok(())
}

enum Answer {
    Blocking(mpsc::SyncSender<Value>),
    Async(oneshot::Sender<Value>),
}

struct Pending {
    id: u64,
    nonce: String,
    deadline: Instant,
    answer: Answer,
}

pub(super) struct Peer {
    binding: Binding,
    socket: UnixStream,
    lifecycle: Mutex<()>,
    active: AtomicBool,
    revoked: AtomicBool,
    revoke: Option<Box<dyn Fn() + Send + Sync>>,
    next: AtomicU64,
    // At most eight outstanding calls; results may arrive in any order.
    pending: Mutex<Vec<Pending>>,
    outbound: mpsc::SyncSender<(Value, Instant)>,
}

// Future drop removes its pending callback. Late results cannot resolve a
// different call or authorize a retry.
struct Waiting<'a>(&'a Peer, u64);
impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if self.0.take_pending(self.1).is_some() {
            self.0.send(
                json!({"v":2,"kind":"cancel","id":self.1}),
                Instant::now() + WRITE,
            );
        }
    }
}

impl Peer {
    fn take_pending(&self, id: u64) -> Option<Pending> {
        let mut pending = self.pending.lock().expect("pending");
        let index = pending.iter().position(|call| call.id == id)?;
        Some(pending.swap_remove(index))
    }

    pub(super) fn live(&self) -> bool {
        self.active.load(Ordering::Acquire) && Instant::now() < self.binding.expires
    }
    pub(super) fn configured(&self, cap: &str) -> bool {
        self.binding.capabilities.contains(cap)
    }
    pub(super) fn has(&self, cap: &str) -> bool {
        !self.revoked.load(Ordering::Acquire) && self.configured(cap)
    }
    pub(super) fn revoke(&self) -> bool {
        let _lifecycle = self.lifecycle.lock().expect("lifecycle");
        if self.revoked.load(Ordering::Acquire) || !self.live() {
            return false;
        }
        self.revoked.store(true, Ordering::Release);
        self.stop_locked();
        true
    }
    pub(super) fn connection(&self) -> &str {
        &self.binding.connection
    }
    pub(super) fn epoch(&self) -> u64 {
        self.binding.epoch
    }
    pub(super) fn principal(&self) -> &str {
        &self.binding.principal
    }
    pub(super) fn installation(&self) -> &str {
        &self.binding.installation
    }
    pub(super) fn project(&self) -> &str {
        "default"
    }
    pub(super) fn model(&self) -> &str {
        &self.binding.model
    }

    fn stop_locked(&self) {
        if self.active.swap(false, Ordering::AcqRel) {
            if let Some(revoke) = &self.revoke {
                revoke();
            }
            let _ = self.socket.shutdown(Shutdown::Both);
            self.pending.lock().expect("pending").clear();
        }
    }

    fn stop(&self) {
        let _lifecycle = self.lifecycle.lock().expect("lifecycle");
        self.stop_locked();
    }

    fn send(&self, frame: Value, deadline: Instant) -> bool {
        if self.live()
            && self
                .outbound
                .try_send((frame, deadline.min(self.binding.expires)))
                .is_ok()
        {
            return true;
        }
        self.stop();
        false
    }

    fn begin(
        &self,
        op: &str,
        body: Value,
        deadline: Instant,
        answer: Answer,
    ) -> Option<Waiting<'_>> {
        if !self.has(op) || !self.live() || Instant::now() >= deadline {
            return None;
        }
        let nonce = format!(
            "{:032x}",
            u128::from_be_bytes(super::super::session_entropy().ok()?)
        );
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let mut pending = self.pending.lock().expect("pending");
        if pending.len() >= CALLBACKS || id > MAX_ID {
            return None;
        }
        pending.push(Pending {
            id,
            nonce: nonce.clone(),
            deadline,
            answer,
        });
        drop(pending);
        let guard = Waiting(self, id);
        let mut frame = json!({"v":2,"kind":"callback","id":id,"op":op,"challenge":nonce});
        frame["body"] = body;
        self.send(frame, deadline).then_some(guard)
    }

    pub(super) fn call(&self, op: &str, body: Value, timeout: Duration) -> Option<Value> {
        let end = self
            .binding
            .expires
            .min(Instant::now() + timeout.min(Duration::from_secs(5)));
        let (tx, rx) = mpsc::sync_channel(1);
        let _waiting = self.begin(op, body, end, Answer::Blocking(tx))?;
        let value = rx.recv_timeout(remaining(end).ok()?).ok()?;
        (self.live() && Instant::now() < end).then_some(value)
    }

    pub(super) async fn call_async(
        &self,
        op: &str,
        body: Value,
        timeout: Duration,
    ) -> Option<Value> {
        let end = self
            .binding
            .expires
            .min(Instant::now() + timeout.min(Duration::from_secs(5)));
        let (tx, rx) = oneshot::channel();
        let _waiting = self.begin(op, body, end, Answer::Async(tx))?;
        let value = tokio::time::timeout(remaining(end).ok()?, rx)
            .await
            .ok()?
            .ok()?;
        (self.live() && Instant::now() < end).then_some(value)
    }

    fn read_loop(&self, reader: &mut BufReader<Reader>, requests: mpsc::SyncSender<Value>) {
        let mut last = 0;
        while self.live() {
            let Some(mut frame) = receive(reader, self.binding.expires) else {
                break;
            };
            let Some(id) = frame["id"].as_u64().filter(|n| (1..=MAX_ID).contains(n)) else {
                break;
            };
            let count = frame.as_object().map(|m| m.len());
            if !frame["body"].is_object() {
                break;
            }
            match frame["kind"].as_str() {
                Some("result") if count == Some(5) && frame["challenge"].is_string() => {
                    let Some(call) = self.take_pending(id) else {
                        if id >= self.next.load(Ordering::Relaxed) {
                            break;
                        }
                        continue;
                    };
                    if frame["challenge"] != call.nonce {
                        break;
                    }
                    if Instant::now() >= call.deadline {
                        continue;
                    }
                    let body = frame["body"].take();
                    match call.answer {
                        Answer::Blocking(tx) => {
                            let _ = tx.try_send(body);
                        }
                        Answer::Async(tx) => {
                            let _ = tx.send(body);
                        }
                    }
                }
                Some("request")
                    if id > last
                        && count == Some(6)
                        && frame["connection"] == self.connection()
                        && self.revoke.is_some()
                        && frame["op"] != "run.lifecycle.v1"
                        && frame["op"].as_str().is_some_and(|op| self.has(op)) =>
                {
                    last = id;
                    if requests.try_send(frame).is_err() {
                        break;
                    }
                }
                _ => break,
            }
        }
        self.stop();
    }
}

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(super) struct Channel {
    pub(super) peer: Arc<Peer>,
    reader: BufReader<Reader>,
    child: Process,
    output: mpsc::Receiver<(Value, Instant)>,
}

fn negotiate(hello: &Value, binding: &Binding) -> Result<(), &'static str> {
    const BAD: &str = "invalid-hello";
    fields(hello, &["v", "kind", "revisions", "required", "optional"]).map_err(|_| BAD)?;
    if hello["v"] != 2 || hello["kind"] != "hello" {
        return Err(BAD);
    }
    let versions = hello["revisions"]
        .as_array()
        .filter(|a| (1..=16).contains(&a.len()))
        .ok_or(BAD)?;
    for (i, v) in versions.iter().enumerate() {
        if !v.as_u64().is_some_and(|v| (1..=65535).contains(&v)) || versions[..i].contains(v) {
            return Err(BAD);
        }
    }
    let mut offer = std::collections::BTreeSet::new();
    let mut unsupported = false;
    for key in ["required", "optional"] {
        for value in hello[key].as_array().filter(|a| a.len() <= 32).ok_or(BAD)? {
            let name = value.as_str().ok_or(BAD)?;
            unsupported |= key == "required" && !binding.capabilities.contains(name);
            let (stem, rev) = name.rsplit_once(".v").ok_or(BAD)?;
            if name.len() > 128
                || rev.is_empty()
                || rev.starts_with('0')
                || !rev.bytes().all(|b| b.is_ascii_digit())
                || !stem.split('.').all(|part| {
                    part.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
                        && part
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                })
                || !offer.insert(name)
            {
                return Err(BAD);
            }
        }
    }
    if !versions.iter().any(|v| v == 2) {
        return Err("unsupported-revision");
    }
    if unsupported {
        return Err("unsupported-capability");
    }
    if binding
        .capabilities
        .iter()
        .any(|name| !offer.contains(name.as_str()))
    {
        return Err("not-granted");
    }
    Ok(())
}

impl Channel {
    pub(super) fn open(
        path: &str,
        binding: Binding,
        owner: Option<&ConnectionGrant>,
    ) -> Result<Self, &'static str> {
        let path = Path::new(path);
        if !path.is_absolute() {
            return Err(FAILED);
        }
        let metadata = path.symlink_metadata().map_err(|_| FAILED)?;
        if !metadata.is_file()
            || metadata.permissions().mode() & 0o022 != 0
            || path.canonicalize().map_err(|_| FAILED)? != path
        {
            return Err("expected a trusted absolute executable");
        }
        let until = Instant::now() + Duration::from_secs(10);
        let (socket, child_socket) = UnixStream::pair().map_err(|_| FAILED)?;
        let child = Process(
            Command::new(path)
                .env_clear()
                .current_dir("/")
                .stdin(OwnedFd::from(child_socket.try_clone().map_err(|_| FAILED)?))
                .stdout(OwnedFd::from(child_socket))
                .stderr(Stdio::null())
                .spawn()
                .map_err(|_| FAILED)?,
        );
        let mut reader = BufReader::new(Reader {
            socket: socket.try_clone().map_err(|_| FAILED)?,
            until,
        });
        let hello = receive(&mut reader, until).ok_or(FAILED)?;
        if let Err(code) = negotiate(&hello, &binding) {
            let _ = write_frame(&socket, &json!({"v":2,"kind":"refused","code":code}), until);
            return Err(FAILED);
        }
        let (outbound, output) = mpsc::sync_channel(16);
        let peer = Arc::new(Peer {
            binding,
            socket,
            lifecycle: Mutex::new(()),
            active: AtomicBool::new(true),
            revoked: AtomicBool::new(false),
            revoke: owner.map(|grant| Box::new(grant.revoker()) as Box<dyn Fn() + Send + Sync>),
            next: AtomicU64::new(1),
            pending: Mutex::new(Vec::new()),
            outbound,
        });
        Ok(Self {
            peer,
            reader,
            child,
            output,
        })
    }

    pub(super) fn ready(&mut self, execution: &Value) -> Result<(), &'static str> {
        let b = &self.peer.binding;
        write_frame(
            &self.peer.socket,
            &json!({"v":2,"kind":"ready","revision":2,
            "connection":b.connection,"epoch":b.epoch,"supported":b.capabilities,
            "granted":b.capabilities,"execution":execution}),
            self.reader.get_ref().until,
        )
        .map_err(|_| FAILED)
    }

    pub(super) fn start(
        self,
        server: &Arc<Server>,
        ledger: Arc<ExtensionControl>,
        owner: Option<ConnectionGrant>,
    ) -> Result<(), &'static str> {
        let Self {
            peer,
            mut reader,
            child,
            output,
        } = self;
        let (requests, input) = mpsc::sync_channel::<Value>(8);
        if let Some(owner) = owner {
            let connection = peer.clone();
            let server = Arc::downgrade(server);
            thread::Builder::new()
                .name("peer-owner".into())
                .spawn(move || {
                    while let Ok(frame) = input.recv() {
                        let Some(server) = server.upgrade() else {
                            break;
                        };
                        if !connection.live() || owner.discover().is_err() {
                            break;
                        }
                        let (status, body) =
                            control::dispatch(&server, &ledger, &connection, &owner, &frame);
                        // This binding cannot also own callbacks. Finish delivery
                        // before admitting a later close/restore on this channel.
                        let mut reply = json!({"v":2,"kind":"reply","id":frame["id"],
                            "status":status});
                        reply["body"] = body;
                        if !connection.live()
                            || owner.discover().is_err()
                            || write_frame(
                                &connection.socket,
                                &reply,
                                connection.binding.expires.min(Instant::now() + WRITE),
                            )
                            .is_err()
                        {
                            break;
                        }
                    }
                    connection.stop();
                })
                .map_err(|_| FAILED)?;
        }
        let writer = peer.clone();
        thread::Builder::new()
            .name("peer-output".into())
            .spawn(move || {
                while writer.live() {
                    let (frame, until) = match output.recv_timeout(Duration::from_secs(1)) {
                        Ok(item) => item,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(_) => break,
                    };
                    if !writer.live() {
                        break;
                    }
                    if frame["kind"] == "callback"
                        && !writer
                            .pending
                            .lock()
                            .expect("pending")
                            .iter()
                            .any(|call| Some(call.id) == frame["id"].as_u64())
                    {
                        continue;
                    }
                    if write_frame(&writer.socket, &frame, until.min(Instant::now() + WRITE))
                        .is_err()
                    {
                        break;
                    }
                }
                writer.stop();
            })
            .map_err(|_| FAILED)?;
        thread::Builder::new()
            .name("peer-reader".into())
            .spawn(move || {
                peer.read_loop(&mut reader, requests);
                drop(child);
            })
            .map_err(|_| FAILED)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding() -> Binding {
        Binding {
            principal: "review".into(),
            installation: "a".repeat(64),
            epoch: 2,
            model: "model".into(),
            capabilities: ["review.result.v1".into()].into(),
            connection: "one".into(),
            expires: Instant::now() + Duration::from_secs(30),
        }
    }

    #[test]
    fn required_gates_cannot_disappear_or_be_replaced_by_a_check() {
        let binding = binding();
        let mut hello = json!({"v":2,"kind":"hello","revisions":[2],
            "required":[],"optional":["future.v1"]});
        assert_eq!(negotiate(&hello, &binding), Err("not-granted"));
        hello["required"] = json!(["transport.check.v1"]);
        assert_eq!(negotiate(&hello, &binding), Err("unsupported-capability"));
        hello["required"] = json!(["review.result.v1"]);
        assert_eq!(negotiate(&hello, &binding), Ok(()));
        hello["optional"] = hello["required"].clone();
        assert_eq!(negotiate(&hello, &binding), Err("invalid-hello"));
        hello["optional"] = json!([]);
        hello["epoch"] = json!(2);
        assert_eq!(negotiate(&hello, &binding), Err("invalid-hello"));
        assert!(hello.as_object_mut().unwrap().remove("epoch").is_some());
        hello["revisions"] = json!([1, 3]);
        assert_eq!(negotiate(&hello, &binding), Err("unsupported-revision"));
    }

    #[test]
    fn absent_peer_executable_is_refused() {
        let missing = std::env::temp_dir().join(format!(
            "nxa-missing-peer-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        assert!(matches!(
            Channel::open(missing.to_str().unwrap(), binding(), None),
            Err(FAILED)
        ));
    }

    #[test]
    fn stalled_reader_returns_no_frame_at_deadline() {
        let (socket, _remote) = UnixStream::pair().unwrap();
        let mut reader = BufReader::new(Reader {
            socket,
            until: Instant::now() + Duration::from_millis(60),
        });
        let started = Instant::now();
        assert!(receive(&mut reader, Instant::now() + Duration::from_millis(60)).is_none());
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn crashing_peer_eof_disconnects_and_wakes_waiters() {
        let (socket, remote) = UnixStream::pair().unwrap();
        let mut reader = BufReader::new(Reader {
            socket: socket.try_clone().unwrap(),
            until: Instant::now() + WRITE,
        });
        let (outbound, _output) = mpsc::sync_channel(8);
        let peer = Peer {
            binding: binding(),
            socket,
            lifecycle: Mutex::new(()),
            active: AtomicBool::new(true),
            revoked: AtomicBool::new(false),
            revoke: None,
            next: AtomicU64::new(1),
            pending: Mutex::new(Vec::new()),
            outbound,
        };
        let (tx, rx) = mpsc::sync_channel(1);
        let end = Instant::now() + Duration::from_secs(30);
        let _waiting = peer
            .begin("review.result.v1", json!({}), end, Answer::Blocking(tx))
            .unwrap();
        drop(remote);
        peer.read_loop(&mut reader, mpsc::sync_channel(1).0);
        assert!(!peer.live());
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn revoke_clears_pending_callbacks_and_disables_every_capability() {
        let (socket, _remote) = UnixStream::pair().unwrap();
        let (outbound, _output) = mpsc::sync_channel(8);
        let peer = Peer {
            binding: binding(),
            socket,
            lifecycle: Mutex::new(()),
            active: AtomicBool::new(true),
            revoked: AtomicBool::new(false),
            revoke: None,
            next: AtomicU64::new(1),
            pending: Mutex::new(Vec::new()),
            outbound,
        };
        let (tx, rx) = mpsc::sync_channel(1);
        let end = Instant::now() + Duration::from_secs(30);
        let _waiting = peer
            .begin("review.result.v1", json!({}), end, Answer::Blocking(tx))
            .unwrap();
        assert!(peer.has("review.result.v1"));
        assert!(peer.revoke());
        assert!(!peer.revoke());
        assert!(peer.configured("review.result.v1"));
        assert!(!peer.has("review.result.v1"));
        assert!(!peer.live());
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn concurrent_revocations_linearize_once_and_expired_revocation_is_refused() {
        use std::sync::atomic::AtomicUsize;
        let owner_calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&owner_calls);
        let (socket, _remote) = UnixStream::pair().unwrap();
        let (outbound, _output) = mpsc::sync_channel(8);
        let peer = Arc::new(Peer {
            binding: binding(),
            socket,
            lifecycle: Mutex::new(()),
            active: AtomicBool::new(true),
            revoked: AtomicBool::new(false),
            revoke: Some(Box::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            })),
            next: AtomicU64::new(1),
            pending: Mutex::new(Vec::new()),
            outbound,
        });
        let first = Arc::clone(&peer);
        let second = Arc::clone(&peer);
        let left = std::thread::spawn(move || first.revoke());
        let right = std::thread::spawn(move || second.revoke());
        let left = left.join().unwrap();
        let right = right.join().unwrap();
        assert!(left ^ right, "exactly one revocation must linearize");
        assert_eq!(owner_calls.load(Ordering::SeqCst), 1);
        assert!(!peer.revoke());
        assert_eq!(owner_calls.load(Ordering::SeqCst), 1);
        assert!(peer.configured("review.result.v1"));
        assert!(!peer.has("review.result.v1"));

        let (socket, _remote) = UnixStream::pair().unwrap();
        let (outbound, _output) = mpsc::sync_channel(8);
        let mut expired = binding();
        expired.expires = Instant::now() - Duration::from_secs(1);
        let peer = Peer {
            binding: expired,
            socket,
            lifecycle: Mutex::new(()),
            active: AtomicBool::new(true),
            revoked: AtomicBool::new(false),
            revoke: None,
            next: AtomicU64::new(1),
            pending: Mutex::new(Vec::new()),
            outbound,
        };
        assert!(!peer.revoke());
        assert!(peer.has("review.result.v1"));
        assert!(!peer.live());
    }

    #[test]
    fn revoke_and_disconnect_serialize_owner_cleanup_once() {
        use std::sync::Barrier;
        use std::sync::atomic::AtomicUsize;
        for _ in 0..32 {
            let owner_calls = Arc::new(AtomicUsize::new(0));
            let counter = Arc::clone(&owner_calls);
            let (socket, _remote) = UnixStream::pair().unwrap();
            let (outbound, _output) = mpsc::sync_channel(8);
            let peer = Arc::new(Peer {
                binding: binding(),
                socket,
                lifecycle: Mutex::new(()),
                active: AtomicBool::new(true),
                revoked: AtomicBool::new(false),
                revoke: Some(Box::new(move || {
                    counter.fetch_add(1, Ordering::SeqCst);
                })),
                next: AtomicU64::new(1),
                pending: Mutex::new(Vec::new()),
                outbound,
            });
            let barrier = Arc::new(Barrier::new(2));
            let stopping = Arc::clone(&peer);
            let stopping_barrier = Arc::clone(&barrier);
            let stopping = std::thread::spawn(move || {
                stopping_barrier.wait();
                stopping.stop();
            });
            let revoking = Arc::clone(&peer);
            let revoking_barrier = Arc::clone(&barrier);
            let revoking = std::thread::spawn(move || {
                revoking_barrier.wait();
                revoking.revoke()
            });
            stopping.join().unwrap();
            let revoked = revoking.join().unwrap();
            assert_eq!(owner_calls.load(Ordering::SeqCst), 1);
            assert!(!peer.live());
            assert!(peer.configured("review.result.v1"));
            assert_eq!(peer.has("review.result.v1"), !revoked);
        }
    }

    #[test]
    fn bad_correlation_disconnects_and_wakes_all_waiters() {
        let (socket, mut remote) = UnixStream::pair().unwrap();
        let mut reader = BufReader::new(Reader {
            socket: socket.try_clone().unwrap(),
            until: Instant::now() + WRITE,
        });
        let (outbound, _output) = mpsc::sync_channel(8);
        let peer = Peer {
            binding: binding(),
            socket,
            lifecycle: Mutex::new(()),
            active: AtomicBool::new(true),
            revoked: AtomicBool::new(false),
            revoke: None,
            next: AtomicU64::new(1),
            pending: Mutex::new(Vec::new()),
            outbound,
        };
        let (tx, rx) = mpsc::sync_channel(1);
        let (other, waiting) = mpsc::sync_channel(1);
        let end = Instant::now() + WRITE;
        let _first = peer
            .begin("review.result.v1", json!({}), end, Answer::Blocking(tx))
            .unwrap();
        let _second = peer
            .begin("review.result.v1", json!({}), end, Answer::Blocking(other))
            .unwrap();
        writeln!(
            remote,
            r#"{{"v":2,"kind":"result","id":1,"challenge":"foreign","body":{{}}}}"#
        )
        .unwrap();
        remote.shutdown(Shutdown::Write).unwrap();
        peer.read_loop(&mut reader, mpsc::sync_channel(1).0);
        assert!(!peer.live());
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        assert_eq!(waiting.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }
}
