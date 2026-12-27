//! Client side of the revision-1 interactive stdio protocol.
//!
//! This module owns exactly one child process and its pipes. The child is
//! started directly, without a shell or a `PATH` lookup: the caller passes
//! an absolute executable path. stdout is decoded on a dedicated thread so a
//! slow consumer never blocks the command stream, while stderr is drained on
//! another thread and forwarded to a caller-supplied sink.
//!
//! The client never invents events. When the child exits or its framing
//! breaks, pending requests resolve with [`ClientError::BackendExited`] (or
//! [`ClientError::Protocol`]) and every per-session receiver observes channel
//! closure. No `RunFinished` event is synthesized.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use nxa_core::{CommandReply, RunEvent, SessionId};
use serde_json::Value;
use tokio::sync::{Semaphore, mpsc, oneshot};

use crate::envelope::{
    Frame, Limits, Op, ProtocolRange, WIRE_REVISION, WireError, WorkspaceInfo, decode, encode,
};
use crate::frame::{read_frame, write_frame};

/// Default handshake deadline advertised by the protocol contract.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum unanswered client requests, matching the child's advertised bound.
pub const MAX_PENDING_REQUESTS: usize = 64;
/// Bound on the per-session event queue. A full queue applies backpressure.
pub const SESSION_EVENT_CAPACITY: usize = 256;

/// Child handshake result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadyInfo {
    /// Negotiated protocol revision.
    pub protocol: u32,
    /// Child identity, for example `nxa-headless/0.4.0`.
    pub server: String,
    /// Advertised capability names.
    pub capabilities: Vec<String>,
    /// Advertised limits.
    pub limits: Limits,
    /// Advertised workspace binding. `None` for older children.
    pub workspace: Option<WorkspaceInfo>,
}

impl ReadyInfo {
    /// Returns whether the child advertises `capability`.
    #[must_use]
    pub fn supports(&self, capability: &str) -> bool {
        self.capabilities
            .iter()
            .any(|candidate| candidate == capability)
    }

    /// Returns whether the child supports requesting Helpers before a model
    /// is selected. All three capabilities are required: `helpers`,
    /// `submit-model`, and `helpers-late-model-v1`.
    #[must_use]
    pub fn supports_late_helpers(&self) -> bool {
        self.supports("helpers")
            && self.supports("submit-model")
            && self.supports("helpers-late-model-v1")
    }
}

/// One decoded child reply.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    /// Reply outcome.
    pub reply: CommandReply,
    /// Optional safe diagnostic.
    pub error: Option<WireError>,
    /// Optional operation result.
    pub result: Option<Value>,
}

/// Typed client failure.
#[derive(Debug)]
pub enum ClientError {
    /// The child refused the revision range.
    UnsupportedVersion {
        /// Child-advertised compatible range, when present.
        supported: Option<ProtocolRange>,
    },
    /// Configuration, history locking, or other startup work failed.
    StartupFailed {
        /// Static safe diagnostic from the child.
        message: String,
    },
    /// Framing, decoding, or an unexpected frame broke the protocol.
    Protocol(String),
    /// The child exited before the handshake completed.
    Exited {
        /// Reaped child status.
        status: ExitStatus,
    },
    /// The child exited after the handshake; the outcome is unknown.
    BackendExited,
    /// A bounded wait (handshake or request) elapsed.
    Timeout,
    /// Spawning, writing, or another local I/O operation failed.
    Io(io::Error),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsupportedVersion { supported } => match supported {
                Some(range) => write!(
                    formatter,
                    "child does not support protocol revision {WIRE_REVISION} (supports {}..={})",
                    range.min, range.max
                ),
                None => write!(
                    formatter,
                    "child does not support protocol revision {WIRE_REVISION}"
                ),
            },
            Self::StartupFailed { message } => write!(formatter, "child startup failed: {message}"),
            Self::Protocol(message) => write!(formatter, "stdio protocol error: {message}"),
            Self::Exited { status } => write!(formatter, "child exited before handshake: {status}"),
            Self::BackendExited => {
                write!(formatter, "backend exited; outcome unknown")
            }
            Self::Timeout => write!(formatter, "stdio operation timed out"),
            Self::Io(error) => write!(formatter, "stdio client I/O failed: {error}"),
        }
    }
}

impl std::error::Error for ClientError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for ClientError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Caller-supplied non-blocking stderr sink.
pub type StderrSink = Box<dyn Fn(&str) + Send>;

/// Optional spawn customisation.
///
/// The default inherits the parent environment and forwards redacted child
/// diagnostics to stderr. Tests use [`Self::env`] and [`Self::env_remove`] to
/// isolate `HOME`/`XDG_*` without mutating process-global state.
#[derive(Default)]
pub struct SpawnOptions {
    /// Environment variables added to the child.
    pub env: Vec<(OsString, OsString)>,
    /// Environment variables removed from the inherited environment.
    pub env_remove: Vec<OsString>,
    /// Non-blocking stderr sink. `None` forwards lines to the process stderr.
    pub stderr: Option<StderrSink>,
}

/// One live `nxa-headless --stdio` child.
///
/// The client may be shared through `Arc`: requests, session registration and
/// shutdown are internally synchronised. Dropping the last owner kills and
/// reaps a child that was not shut down explicitly.
pub struct StdioClient {
    shared: Arc<Shared>,
    process: Mutex<Process>,
}

struct Process {
    child: Option<Child>,
    reader: Option<JoinHandle<()>>,
    stderr: Option<JoinHandle<()>>,
}

struct Shared {
    writer: Mutex<Option<io::BufWriter<ChildStdin>>>,
    pending: Mutex<HashMap<String, oneshot::Sender<Result<Reply, ClientError>>>>,
    sessions: Mutex<HashMap<SessionId, mpsc::Sender<RunEvent>>>,
    inflight: Semaphore,
    next_id: AtomicU64,
    closed: AtomicBool,
    dropped_events: AtomicU64,
    unsolicited_replies: AtomicU64,
}

enum Failure {
    Exited,
    Protocol(String),
}

impl Failure {
    fn error(&self) -> ClientError {
        match self {
            Self::Exited => ClientError::BackendExited,
            Self::Protocol(message) => ClientError::Protocol(message.clone()),
        }
    }
}

enum Handshake {
    Ready(ReadyInfo),
    Eof,
    Protocol(ClientError),
}

impl Shared {
    fn new(writer: io::BufWriter<ChildStdin>) -> Self {
        Self {
            writer: Mutex::new(Some(writer)),
            pending: Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            inflight: Semaphore::new(MAX_PENDING_REQUESTS),
            next_id: AtomicU64::new(1),
            closed: AtomicBool::new(false),
            dropped_events: AtomicU64::new(0),
            unsolicited_replies: AtomicU64::new(0),
        }
    }

    fn next_id(&self) -> String {
        format!("c-{}", self.next_id.fetch_add(1, Ordering::SeqCst))
    }

    fn write(&self, value: &Value) -> Result<(), ClientError> {
        let mut writer = self.writer.lock().expect("writer lockable");
        let Some(writer) = writer.as_mut() else {
            return Err(ClientError::BackendExited);
        };
        write_frame(writer, value).map_err(|_| ClientError::BackendExited)
    }

    fn complete(&self, id: String, reply: Reply) {
        let sender = self
            .pending
            .lock()
            .expect("pending requests lockable")
            .remove(&id);
        if let Some(sender) = sender {
            let _ = sender.send(Ok(reply));
        } else {
            // A reply whose id is not tracked is discarded, never
            // mis-correlated to another request. That covers a late reply to
            // a request that already timed out (expected) and a reply for an
            // id the client never sent (a protocol anomaly). Both are counted
            // through `unsolicited_replies` instead of being fatal.
            self.unsolicited_replies.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn route_event(&self, event: RunEvent) {
        let sender = self
            .sessions
            .lock()
            .expect("sessions lockable")
            .get(event.session())
            .cloned();
        let Some(sender) = sender else {
            self.dropped_events.fetch_add(1, Ordering::SeqCst);
            return;
        };
        deliver_event(&sender, event, self);
    }

    fn fail_all(&self, failure: &Failure) {
        self.closed.store(true, Ordering::SeqCst);
        let pending = std::mem::take(&mut *self.pending.lock().expect("pending requests lockable"));
        for (_, sender) in pending {
            let _ = sender.send(Err(failure.error()));
        }
        self.sessions.lock().expect("sessions lockable").clear();
    }

    fn close_writer(&self) {
        let _ = self.writer.lock().expect("writer lockable").take();
    }

    fn dropped_events(&self) -> u64 {
        self.dropped_events.load(Ordering::SeqCst)
    }
}

fn deliver_event(sender: &mpsc::Sender<RunEvent>, event: RunEvent, shared: &Shared) {
    let mut event = event;
    loop {
        if shared.closed.load(Ordering::SeqCst) {
            return;
        }
        match sender.try_send(event) {
            Ok(()) => return,
            Err(mpsc::error::TrySendError::Full(returned)) => {
                event = returned;
                thread::sleep(Duration::from_millis(1));
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                shared.dropped_events.fetch_add(1, Ordering::SeqCst);
                return;
            }
        }
    }
}

impl StdioClient {
    /// Spawns `program` with inherited environment and a stderr drain.
    ///
    /// `program` must be absolute; no shell or `PATH` lookup is performed.
    pub fn spawn(program: &Path, args: &[OsString]) -> Result<(Self, ReadyInfo), ClientError> {
        Self::spawn_with_options(program, args, SpawnOptions::default())
    }

    /// Spawns `program` with explicit environment and stderr options.
    ///
    /// Sends a revision-1 `hello`, waits at most [`HANDSHAKE_TIMEOUT`] for
    /// `ready`, and maps refusal, startup failure, early exit, and broken
    /// framing to typed errors. On every failure the child is killed and
    /// reaped before returning.
    pub fn spawn_with_options(
        program: &Path,
        args: &[OsString],
        options: SpawnOptions,
    ) -> Result<(Self, ReadyInfo), ClientError> {
        if !program.is_absolute() {
            return Err(ClientError::Protocol(
                "stdio program path must be absolute (no PATH lookup)".to_owned(),
            ));
        }
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .envs(options.env);
        for name in options.env_remove {
            command.env_remove(name);
        }
        let mut child = command.spawn().map_err(ClientError::Io)?;
        let stdin = child.stdin.take().ok_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            ClientError::Protocol("child stdin pipe is unavailable".to_owned())
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            ClientError::Protocol("child stdout pipe is unavailable".to_owned())
        })?;
        let stderr = child.stderr.take();
        let shared = Arc::new(Shared::new(io::BufWriter::new(stdin)));
        let (handshake_sender, handshake_receiver) = std_mpsc::channel();
        let reader_shared = Arc::clone(&shared);
        let reader = thread::Builder::new()
            .name("nxa-stdio-client-reader".to_owned())
            .spawn(move || read_loop(stdout, reader_shared, handshake_sender))
            .map_err(|error| {
                let _ = child.kill();
                let _ = child.wait();
                ClientError::Io(error)
            })?;
        let stderr = stderr.map(|stderr| {
            let sink = options
                .stderr
                .unwrap_or_else(|| Box::new(|line: &str| eprintln!("nxa-headless: {line}")));
            thread::Builder::new()
                .name("nxa-stdio-client-stderr".to_owned())
                .spawn(move || drain_stderr(stderr, sink))
        });
        let stderr = match stderr {
            Some(Ok(handle)) => Some(handle),
            Some(Err(error)) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(ClientError::Io(error));
            }
            None => None,
        };
        let client = Self {
            shared,
            process: Mutex::new(Process {
                child: Some(child),
                reader: Some(reader),
                stderr,
            }),
        };
        let hello = encode(&Frame::Hello {
            min: WIRE_REVISION,
            max: WIRE_REVISION,
            client: format!("nxa-tui/{}", env!("CARGO_PKG_VERSION")),
        });
        if let Err(error) = client.shared.write(&hello) {
            client.shutdown_shared(Duration::from_secs(1));
            return Err(error);
        }
        match handshake_receiver.recv_timeout(HANDSHAKE_TIMEOUT) {
            Ok(Handshake::Ready(info)) => Ok((client, info)),
            Ok(Handshake::Protocol(error)) => {
                client.shutdown_shared(Duration::from_secs(1));
                Err(error)
            }
            Ok(Handshake::Eof) => {
                let status = client.shutdown_shared(Duration::from_secs(1));
                match status {
                    Some(status) => Err(ClientError::Exited { status }),
                    None => Err(ClientError::BackendExited),
                }
            }
            Err(_) => {
                client.shutdown_shared(Duration::from_secs(1));
                Err(ClientError::Timeout)
            }
        }
    }

    /// Sends one operation and waits for its correlated reply.
    ///
    /// The client waits for one of [`MAX_PENDING_REQUESTS`] in-flight slots
    /// (it does not fail early); the wait and the reply are bounded by
    /// `timeout`. A timed-out request stops being tracked, so a late reply is
    /// ignored rather than mis-correlated.
    pub async fn request(&self, op: Op, timeout: Duration) -> Result<Reply, ClientError> {
        if self.shared.closed.load(Ordering::SeqCst) {
            return Err(ClientError::BackendExited);
        }
        let deadline = tokio::time::Instant::now() + timeout;
        let permit = tokio::time::timeout_at(deadline, self.shared.inflight.acquire())
            .await
            .map_err(|_| ClientError::Timeout)?
            .map_err(|_| ClientError::BackendExited)?;
        let id = self.shared.next_id();
        let (sender, receiver) = oneshot::channel();
        self.shared
            .pending
            .lock()
            .expect("pending requests lockable")
            .insert(id.clone(), sender);
        let frame = encode(&Frame::Request { id: id.clone(), op });
        if let Err(error) = self.shared.write(&frame) {
            let _ = self
                .shared
                .pending
                .lock()
                .expect("pending requests lockable")
                .remove(&id);
            drop(permit);
            return Err(error);
        }
        let result = tokio::time::timeout_at(deadline, receiver).await;
        drop(permit);
        match result {
            Ok(Ok(reply)) => reply,
            Ok(Err(_)) => Err(ClientError::BackendExited),
            Err(_) => {
                let _ = self
                    .shared
                    .pending
                    .lock()
                    .expect("pending requests lockable")
                    .remove(&id);
                Err(ClientError::Timeout)
            }
        }
    }

    /// Registers a bounded event receiver for one session.
    ///
    /// Registering the same session again replaces the earlier receiver.
    /// Events for unknown sessions are dropped and counted by
    /// [`Self::dropped_events`]. When the backend exits, the sender is
    /// dropped so `recv` returns `None`; no event is synthesized.
    pub fn register_session(&self, session: SessionId) -> mpsc::Receiver<RunEvent> {
        let (sender, receiver) = mpsc::channel(SESSION_EVENT_CAPACITY);
        if self.shared.closed.load(Ordering::SeqCst) {
            return receiver;
        }
        self.shared
            .sessions
            .lock()
            .expect("sessions lockable")
            .insert(session, sender);
        receiver
    }

    /// Number of events dropped because their session was not registered.
    #[must_use]
    pub fn dropped_events(&self) -> u64 {
        self.shared.dropped_events()
    }

    /// Number of replies that could not be matched to a tracked request: an
    /// id the client never sent, or one whose request already timed out.
    ///
    /// Correlation is always by id, so such a reply is discarded and never
    /// routed to another request. A late timed-out reply is expected; an id
    /// the client never sent is a protocol anomaly. Neither is fatal.
    #[must_use]
    pub fn unsolicited_replies(&self) -> u64 {
        self.shared.unsolicited_replies.load(Ordering::SeqCst)
    }

    /// Child process id, for diagnostics and owner-initiated signalling.
    #[must_use]
    pub fn id(&self) -> Option<u32> {
        self.process
            .lock()
            .expect("process lockable")
            .child
            .as_ref()
            .map(Child::id)
    }

    /// Kills the child without waiting. The reader thread observes EOF and
    /// resolves pending requests and session receivers.
    pub fn kill(&self) -> Result<(), ClientError> {
        let mut process = self.process.lock().expect("process lockable");
        match process.child.as_mut() {
            Some(child) => child.kill().map_err(ClientError::Io),
            None => Ok(()),
        }
    }

    /// Closes stdin, waits up to `timeout` for exit, then kills and reaps.
    pub fn shutdown(self, timeout: Duration) {
        let _ = self.shutdown_shared(timeout);
    }

    /// Same as [`Self::shutdown`] but usable through a shared handle.
    pub fn shutdown_shared(&self, timeout: Duration) -> Option<ExitStatus> {
        self.shared.fail_all(&Failure::Exited);
        self.shared.close_writer();
        let mut process = self.process.lock().expect("process lockable");
        let mut status = None;
        if let Some(mut child) = process.child.take() {
            let deadline = Instant::now() + timeout;
            loop {
                match child.try_wait() {
                    Ok(Some(reaped)) => {
                        status = Some(reaped);
                        break;
                    }
                    Ok(None) => {
                        if Instant::now() >= deadline {
                            let _ = child.kill();
                            status = child.wait().ok();
                            break;
                        }
                        thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => {
                        let _ = child.kill();
                        status = child.wait().ok();
                        break;
                    }
                }
            }
        }
        if let Some(reader) = process.reader.take() {
            join_bounded(reader, Duration::from_millis(500));
        }
        if let Some(stderr) = process.stderr.take() {
            join_bounded(stderr, Duration::from_millis(500));
        }
        status
    }
}

/// Joins a helper thread when it finishes promptly, otherwise detaches it.
/// A grandchild can inherit the pipe after the direct child was reaped, so an
/// unbounded join would defeat the shutdown bound.
fn join_bounded(handle: JoinHandle<()>, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while !handle.is_finished() {
        if Instant::now() >= deadline {
            return;
        }
        thread::sleep(Duration::from_millis(5));
    }
    let _ = handle.join();
}

impl Drop for StdioClient {
    fn drop(&mut self) {
        self.shutdown_shared(Duration::from_secs(5));
    }
}

fn drain_stderr(stderr: impl io::Read, sink: Box<dyn Fn(&str) + Send>) {
    let reader = BufReader::new(stderr);
    for line in reader.lines() {
        let Ok(line) = line else {
            return;
        };
        sink(&line);
    }
}

fn read_loop(stdout: ChildStdout, shared: Arc<Shared>, handshake: std_mpsc::Sender<Handshake>) {
    let mut reader = BufReader::new(stdout);
    let mut ready = false;
    loop {
        let frame = match read_frame(&mut reader) {
            Ok(Some(frame)) => frame,
            Ok(None) => {
                if !ready {
                    let _ = handshake.send(Handshake::Eof);
                }
                shared.fail_all(&Failure::Exited);
                return;
            }
            Err(error) => {
                let message = format!("backend framing failed: {error}");
                if !ready {
                    let _ =
                        handshake.send(Handshake::Protocol(ClientError::Protocol(message.clone())));
                }
                shared.fail_all(&Failure::Protocol(message));
                return;
            }
        };
        match decode(frame) {
            Ok(Frame::Ready {
                protocol,
                server,
                capabilities,
                limits,
                workspace,
            }) if !ready => {
                if protocol != WIRE_REVISION {
                    let message = format!("child negotiated unsupported revision {protocol}");
                    let _ =
                        handshake.send(Handshake::Protocol(ClientError::Protocol(message.clone())));
                    shared.fail_all(&Failure::Protocol(message));
                    return;
                }
                ready = true;
                let _ = handshake.send(Handshake::Ready(ReadyInfo {
                    protocol,
                    server,
                    capabilities,
                    limits,
                    workspace,
                }));
            }
            Ok(Frame::Reply {
                id,
                reply,
                error,
                result,
            }) if ready => shared.complete(
                id,
                Reply {
                    reply,
                    error,
                    result,
                },
            ),
            Ok(Frame::Event(event)) if ready => shared.route_event(event),
            Ok(Frame::ProtocolError {
                code,
                message,
                supported,
            }) => {
                let error = match code.as_str() {
                    "unsupported-version" => ClientError::UnsupportedVersion { supported },
                    "startup-failed" => ClientError::StartupFailed {
                        message: message.unwrap_or_else(|| "startup failed".to_owned()),
                    },
                    other => ClientError::Protocol(format!("child refused handshake: {other}")),
                };
                if !ready {
                    let _ = handshake.send(Handshake::Protocol(error));
                } else {
                    shared.fail_all(&Failure::Protocol(
                        "child reported a protocol error".to_owned(),
                    ));
                }
                return;
            }
            Err(error) => {
                let message = format!("child frame is invalid: {error}");
                if !ready {
                    let _ =
                        handshake.send(Handshake::Protocol(ClientError::Protocol(message.clone())));
                }
                shared.fail_all(&Failure::Protocol(message));
                return;
            }
            Ok(other) => {
                let message = format!("unexpected child frame: {other:?}");
                if !ready {
                    let _ =
                        handshake.send(Handshake::Protocol(ClientError::Protocol(message.clone())));
                }
                shared.fail_all(&Failure::Protocol(message));
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready(capabilities: &[&str]) -> ReadyInfo {
        ReadyInfo {
            protocol: WIRE_REVISION,
            server: "nxa-headless/test".to_owned(),
            capabilities: capabilities.iter().map(|name| (*name).to_owned()).collect(),
            limits: Limits {
                max_frame_bytes: 1_048_576,
                max_pending_requests: 64,
                max_sessions: 8,
            },
            workspace: None,
        }
    }

    #[test]
    fn late_helpers_require_helpers_submit_model_and_late_capability() {
        let all = ["helpers", "submit-model", "helpers-late-model-v1"];
        assert!(ready(&all).supports_late_helpers());
        for missing in all {
            let capabilities: Vec<&str> = all
                .into_iter()
                .filter(|capability| *capability != missing)
                .collect();
            assert!(
                !ready(&capabilities).supports_late_helpers(),
                "missing {missing} must not advertise late Helpers"
            );
        }
        assert!(!ready(&[]).supports_late_helpers());
        assert!(!ready(&["helpers"]).supports_late_helpers());
        assert!(!ready(&["submit-model"]).supports_late_helpers());
        assert!(!ready(&["helpers-late-model-v1"]).supports_late_helpers());
    }
}
