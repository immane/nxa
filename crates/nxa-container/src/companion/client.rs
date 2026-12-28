//! Bounded multiplexed client for the private container companion process.
use super::{CAPABILITY, MAX_PENDING, Reply, Request, VERSION, read_frame, write_frame};
use rustix::process::{Pid, Signal, geteuid, kill_process_group};
use std::collections::HashMap;
use std::io::{self, BufReader, ErrorKind as K};
use std::net::Shutdown;
use std::os::fd::OwnedFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError as Rte, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);
const CANCEL_GRACE: Duration = Duration::from_secs(15);
const SHUTDOWN_GRACE: Duration = Duration::from_secs(1);
const WRITE_TIMEOUT: Duration = Duration::from_secs(1);
const POLL: Duration = Duration::from_millis(5);
const ALLOWED_ENV: &str = "HOME XDG_STATE_HOME TMPDIR PATH DOCKER_CONFIG NXA_CONTAINER_LIMITS";
const REJECTED_ENV: &str = "DOCKER_HOST DOCKER_CONTEXT DOCKER_TLS_VERIFY DOCKER_CERT_PATH";
type Io<T> = io::Result<T>;
type ReplySender = SyncSender<Io<Reply>>;
type ReplyReceiver = Receiver<Io<Reply>>;
type Admission = Io<Option<(u64, ReplyReceiver)>>;
type Writer<'a> = MutexGuard<'a, Option<UnixStream>>;
static SHARED: Mutex<Option<Weak<Client>>> = Mutex::new(None);
pub(super) struct Client {
    shared: Arc<Shared>,
    child: Mutex<Child>,
    reader: Option<JoinHandle<()>>,
}
struct Shared {
    alive: AtomicBool,
    pending: Mutex<HashMap<u64, ReplySender>>,
    writer: Mutex<Option<UnixStream>>,
    control: UnixStream,
    next_id: AtomicU64,
}
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
fn err(kind: K) -> io::Error {
    io::Error::new(kind, "container backend unavailable")
}
pub(super) fn shared() -> Io<Arc<Client>> {
    let mut cached = lock(&SHARED);
    if let Some(client) = cached.as_ref().and_then(Weak::upgrade)
        && client.alive()
    {
        return Ok(client);
    }
    *cached = None;
    let client = spawn_backend(&backend_path()?)?;
    *cached = Some(Arc::downgrade(&client));
    Ok(client)
}
fn backend_path() -> io::Result<PathBuf> {
    for name in REJECTED_ENV.split_whitespace() {
        if std::env::var_os(name).is_some() {
            return Err(err(K::PermissionDenied));
        }
    }
    let value = std::env::var_os("NXA_CONTAINER_BACKEND")
        .filter(|v| !v.is_empty())
        .ok_or_else(|| err(K::NotFound))?;
    validate_backend(&PathBuf::from(value))
}
fn validate_backend(path: &Path) -> io::Result<PathBuf> {
    let bad = || err(K::PermissionDenied);
    if !path.is_absolute() {
        return Err(bad());
    }
    let canonical = std::fs::canonicalize(path).map_err(|_| bad())?;
    if canonical.as_os_str() != path.as_os_str() {
        return Err(bad());
    }
    let meta = std::fs::symlink_metadata(path).map_err(|_| bad())?;
    let euid = geteuid().as_raw();
    let ok = |m: &std::fs::Metadata, dir: bool| {
        let mode = m.mode();
        (if dir { m.is_dir() } else { m.is_file() })
            && (m.uid() == 0 || m.uid() == euid)
            && (mode & 0o111 != 0 || dir)
            && (mode & 0o022 == 0 || (dir && mode & 0o1000 != 0))
    };
    let mut parents = canonical.ancestors().skip(1);
    if !ok(&meta, false)
        || parents.any(|p| std::fs::symlink_metadata(p).map_or(true, |m| !ok(&m, true)))
    {
        return Err(bad());
    }
    Ok(canonical)
}
fn spawn_backend(path: &Path) -> io::Result<Arc<Client>> {
    let (host, child_stream) = UnixStream::pair()?;
    let writer = host.try_clone()?;
    let reader_stream = host.try_clone()?;
    let child_in: OwnedFd = child_stream.try_clone()?.into();
    let child_out: OwnedFd = child_stream.into();
    let mut command = Command::new(path);
    command.arg("--stdio");
    command.current_dir("/");
    command.env_clear();
    command.stdin(Stdio::from(child_in));
    command.stdout(Stdio::from(child_out));
    command.stderr(Stdio::null());
    command.process_group(0);
    command.envs(
        ALLOWED_ENV
            .split_whitespace()
            .filter_map(|n| Some((n, std::env::var_os(n)?))),
    );
    let mut child = command.spawn()?;
    drop(command);
    let shared = Arc::new(Shared {
        alive: AtomicBool::new(true),
        pending: Mutex::new(HashMap::new()),
        writer: Mutex::new(Some(writer)),
        control: host,
        next_id: AtomicU64::new(1),
    });
    let reader_shared = Arc::clone(&shared);
    let reader = thread::Builder::new()
        .name("container-replies".into())
        .spawn(move || drop(reader_loop(BufReader::new(reader_stream), reader_shared)))
        .inspect_err(|_| stop_child(&mut child, Duration::ZERO))?;
    let hello = Request::Hello {
        version: VERSION,
        capability: CAPABILITY.to_owned(),
    };
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let handshake = (|| {
        let sent = shared.begin(&hello, deadline, &|| false)?;
        let (id, rx) = sent.ok_or_else(|| err(K::TimedOut))?;
        match wait_reply(&rx, deadline, &|| false)? {
            Reply::Ready {
                version,
                capability,
            } if id == 1 && version == VERSION && capability.as_str() == CAPABILITY => Ok(()),
            _ => Err(err(K::InvalidData)),
        }
    })();
    if let Err(error) = handshake {
        shared.fail(K::ConnectionAborted);
        let _ = reader.join();
        stop_child(&mut child, SHUTDOWN_GRACE);
        return Err(error);
    }
    Ok(Arc::new(Client {
        shared,
        child: Mutex::new(child),
        reader: Some(reader),
    }))
}
fn wait_reply(rx: &ReplyReceiver, end: Instant, stop: &impl Fn() -> bool) -> io::Result<Reply> {
    loop {
        let left = end.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left.min(POLL)) {
            Ok(result) => return result,
            Err(Rte::Disconnected) => return Err(err(K::ConnectionAborted)),
            Err(Rte::Timeout) if Instant::now() >= end => return Err(err(K::TimedOut)),
            Err(Rte::Timeout) if stop() => return Err(err(K::Interrupted)),
            Err(Rte::Timeout) => {}
        }
    }
}
fn reader_loop(mut reader: BufReader<UnixStream>, shared: Arc<Shared>) -> Io<()> {
    loop {
        let (id, reply): (u64, Reply) =
            read_frame(&mut reader).map_err(|_| shared.fail(K::InvalidData))?;
        let opened = matches!(&reply, Reply::Opened { slot } if *slot != id);
        if id == 0 || opened || (id != 1 && matches!(&reply, Reply::Ready { .. })) {
            return Err(shared.fail(K::InvalidData));
        }
        // Release the map before failing the connection; fail drains the same map.
        let sender = lock(&shared.pending).remove(&id);
        let Some(sender) = sender else {
            return Err(shared.fail(K::InvalidData));
        };
        let sent = sender.send(Ok(reply));
        sent.map_err(|_| shared.fail(K::ConnectionAborted))?;
    }
}
fn stop_child(child: &mut Child, grace: Duration) {
    let end = Instant::now() + grace;
    while !matches!(child.try_wait(), Ok(Some(_))) && Instant::now() < end {
        thread::sleep(POLL);
    }
    if !matches!(child.try_wait(), Ok(Some(_))) {
        if let Some(pid) = Pid::from_raw(child.id() as i32) {
            let _ = kill_process_group(pid, Signal::KILL);
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}
fn send(stream: &mut UnixStream, value: &impl serde::Serialize, end: Instant) -> io::Result<()> {
    let wait = end.saturating_duration_since(Instant::now());
    let wait = wait.clamp(Duration::from_millis(1), WRITE_TIMEOUT);
    stream.set_write_timeout(Some(wait))?;
    write_frame(value, stream)
}
impl Shared {
    fn fail(&self, kind: K) -> io::Error {
        self.alive.store(false, Ordering::Release);
        for (_, sender) in std::mem::take(&mut *lock(&self.pending)) {
            let _ = sender.send(Err(err(kind)));
        }
        let _ = self.control.shutdown(Shutdown::Both);
        let _ = self.writer.try_lock().map(|mut writer| writer.take());
        err(kind)
    }
    fn writer(&self, end: Instant, stop: &impl Fn() -> bool) -> Io<Option<Writer<'_>>> {
        while Instant::now() < end && !stop() {
            match self.writer.try_lock() {
                Ok(writer) => return Ok(Some(writer)),
                Err(TryLockError::WouldBlock) => thread::sleep(POLL),
                Err(TryLockError::Poisoned(_)) => return Err(self.fail(K::ConnectionAborted)),
            }
        }
        Ok(None)
    }
    fn begin(&self, request: &Request, end: Instant, stop: &impl Fn() -> bool) -> Admission {
        let Some(mut writer) = self.writer(end, stop)? else {
            return Ok(None);
        };
        let mut pending = lock(&self.pending);
        if !self.alive.load(Ordering::Acquire) {
            return Err(err(K::ConnectionAborted));
        }
        if pending.len() >= MAX_PENDING || stop() || Instant::now() >= end {
            return Ok(None);
        }
        let stream = writer.as_mut().ok_or_else(|| err(K::ConnectionAborted))?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        if id == 0 || id == u64::MAX {
            drop(pending);
            return Err(self.fail(K::ConnectionAborted));
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        pending.insert(id, sender);
        drop(pending);
        let result = send(stream, &(id, request), end);
        drop(writer);
        if let Err(error) = result {
            let _ = self.fail(K::BrokenPipe);
            return Err(error);
        }
        Ok(Some((id, receiver)))
    }
    fn send_cancel(&self, target: u64, end: Instant) -> Io<()> {
        let Some(mut writer) = self.writer(end, &|| false)? else {
            return Err(err(K::TimedOut));
        };
        let stream = writer.as_mut().ok_or_else(|| err(K::ConnectionAborted))?;
        let cancel = Request::Cancel { target };
        send(stream, &(0u64, &cancel), end)
    }
}
impl Client {
    pub(super) fn request(&self, req: Request, end: Instant, stop: impl Fn() -> bool) -> Io<Reply> {
        let Some((id, rx)) = self.shared.begin(&req, end, &stop)? else {
            return Ok(Reply::Refused);
        };
        let failure = match wait_reply(&rx, end, &stop) {
            Ok(reply) => return Ok(reply),
            Err(error) if matches!(error.kind(), K::TimedOut | K::Interrupted) => error,
            Err(error) => return Err(error),
        };
        let grace = Instant::now() + CANCEL_GRACE;
        let sent = self.shared.send_cancel(id, grace);
        let reply = sent.and_then(|()| wait_reply(&rx, grace, &|| false));
        reply.inspect_err(|_| self.invalidate()).or(Err(failure))
    }
    pub(super) fn alive(&self) -> bool {
        self.shared.alive.load(Ordering::Acquire)
    }
    pub(super) fn invalidate(&self) {
        self.shared.fail(K::ConnectionAborted);
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        self.shared.fail(K::ConnectionAborted);
        let _ = self.reader.take().map(|reader| reader.join());
        stop_child(&mut lock(&self.child), SHUTDOWN_GRACE);
    }
}
