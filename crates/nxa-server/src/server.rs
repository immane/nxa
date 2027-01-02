//! Loopback HTTP server over the runtime command/event port.
//!
//! One [`Runtime`] per session: sessions never share runs, calls, or
//! approvals. Connection threads are plain blocking I/O; every runtime
//! interaction goes through the shared Tokio handle. Event receivers live
//! behind mutexes because `mpsc::Receiver` is `!Sync`; each session takes at
//! most one SSE subscriber at a time.
//!
//! # User configuration
//!
//! [`Server::set_config`] installs one [`UserConfig`] plus the file it is
//! persisted to. A server built by [`Server::new`] alone holds
//! [`UserConfig::default_config`] with no path.
//!
//! A session's provider and model IDs are fixed when it is created
//! (`POST /sessions` with a required `"provider"` and optional `"model"`).
//! Free requires a reviewed model ID. Configured providers require a matching
//! model and a resolvable credential. Missing providers are rejected before
//! tool assembly.
//!
//! `submit` may repeat the session's own `"provider"`/`"model"` or omit
//! both. An omitted field uses the session binding, and any other value is
//! refused (`400`) before the runtime is touched, so a request can never
//! invoke one model while recording another. Each new run
//! snapshots the current settings for the bound IDs. An accepted
//! run is remembered in a run-to-model map keyed by the session's bound
//! model, and the SSE terminal event records the use in the configuration
//! and saves it.
//!
//! Persistence is best effort by design: a failed save is logged to stderr
//! and the run, its stream, and the in-memory record all continue. Usage
//! telemetry must never convert a completed run into a transport failure,
//! and `record_use` is applied in memory before the save is attempted so
//! the two can never disagree about what was used.

mod connection;
mod history;
mod inbox;
mod models;
mod projects;
mod session;
mod settings;
mod submission;
mod tasks;

mod authentication;

use connection::*;
use inbox::*;
use session::*;
mod routing;
use routing::*;

use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

#[cfg(unix)]
use nxa_bootstrap::inbox::CHILD_RESULT_RETENTION;
use nxa_bootstrap::inbox::{
    Decision as InboxDecision, InboxInput, PendingPrompt, PromptInbox, PromptReceipt,
    PromptReceiptState,
};
#[cfg(all(test, unix))]
use nxa_bootstrap::inbox::{MAX_WAITING_PROMPT_BYTES, MAX_WAITING_PROMPTS};
use nxa_config::ToolsSettings;
use nxa_config::settings::{ProviderSettings, ServerSettings};
use nxa_config::{
    AdapterKind, ConfigError, CredentialRef, ModelEntry, ProtocolKind, ProviderProfile,
    UpdateError, UserConfig, remove_stored_credential_at, store_stored_credential_at, summary,
};
use nxa_core::{
    ApproveCommand, CommandReply, DenyCommand, GetSnapshotCommand, Limits, ProviderPort, RequestId,
    RunId, SessionId, SubmitCommand,
};
#[cfg(any(test, feature = "testing"))]
use nxa_core::{ModelRequest, ProviderCapabilities, ProviderContext, ProviderEvent};
#[cfg(any(test, feature = "testing"))]
use nxa_fakes::FakeProvider;
#[cfg(all(test, unix))]
use nxa_fakes::FakeTool;
#[cfg(unix)]
use nxa_runtime::Policy;
use nxa_runtime::transport::{OrderedEventConsumer, is_control_payload};
use nxa_runtime::{Runtime, SessionStoreHandle};

#[cfg(any(
    unix,
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
))]
use nxa_tools::ProjectImageReader;
#[cfg(unix)]
use nxa_tools::ScopedReader;
use serde_json::Value;
use tokio::sync::mpsc;

#[cfg(any(
    unix,
    all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
))]
const PROJECT_IMAGE_NOTE: &str = "The nxa Web chat can display PNG, JPEG, WebP, and SVG files in the current project. To show a generated image, include a Markdown image with a project-relative path, such as ![Plot](assets/plot.png). Do not run an app to open it or convert it to text.";

#[cfg(all(test, unix))]
mod checkpoint_tests;
#[cfg(unix)]
#[path = "exploration.rs"]
mod exploration;
mod extension;
mod lifecycle;
#[cfg(unix)]
pub(crate) mod peer;
pub use lifecycle::{SessionHook, SessionLifecycle, SessionNotice};
#[cfg(unix)]
mod plugins;

/// Validates the bearer-token syntax used by the server binary.
///
/// The token itself must be obtained through a secret-safe channel such as
/// an environment variable, never command-line arguments or a URL.
///
/// # Errors
/// Returns a static reason when the value is not exactly 64 hexadecimal
/// characters.
pub fn validate_auth_token(value: &str) -> Result<(), &'static str> {
    AuthToken::parse(value).map(|_| ())
}

use crate::auth::{self, AuthToken};
use crate::http::{self, Request, Response};
use crate::json;
use crate::logging;
use crate::projects::{DEFAULT_PROJECT_ID, ProjectCatalog, ProjectError, ProjectErrorKind};

/// Idle SSE window: a `: ping` comment keeps the stream alive.
const SSE_IDLE: Duration = Duration::from_secs(15);
/// Cross-run events retained while one SSE subscriber is filtering the shared
/// session channels. One extra overflow event is retained as a reserve before
/// the stream is closed, so pressure never silently discards a received event.
const MAX_PENDING_EVENTS: usize = 4_096;
const MAX_PENDING_BYTES: usize = 1024 * 1024;
const MAX_PENDING_OVERFLOW_BYTES: usize = 2 * 1024 * 1024;
const SSE_ORDERED_EVENT_BUFFER_CAPACITY: usize = 256;
/// One suspended stream plus one stream draining foreign-run backlog. New
/// streams cannot evict either owner's unacknowledged events.
const MAX_RETAINED_STREAMS: usize = 2;
/// Keep the advertised queue limits and the rejection message together.
const INBOX_FULL_MESSAGE: &str =
    "session inbox is full: up to 16 queued prompts and 128 KiB of text";
/// Hard cap: session runtimes own grants, history, and event receivers and
/// are rejected rather than evicted while their execution state is unknown.
pub const MAX_SESSIONS: usize = 128;
/// Bound retained usage identities independently from client stream behavior.
/// At capacity, bound-model runs are refused until clients consume terminal
/// events and release associations.
pub const MAX_USAGE_ASSOCIATIONS: usize = 128;
/// Completion observers are bounded independently from connection threads.
const MAX_COMPLETION_WATCHERS: usize = MAX_USAGE_ASSOCIATIONS;
/// Default execution profile for web-submitted tasks.
const WEB_PROFILE: &str = "web-test";

#[cfg(unix)]
pub(crate) fn session_entropy() -> std::io::Result<[u8; 16]> {
    use std::io::Read;

    let mut bytes = [0; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

#[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
use nxa_windows::random::random_128 as session_entropy;

/// Tool wiring for sessions. This is re-exported from the shared bootstrap
/// session assembly so transports use one definition.
pub use nxa_bootstrap::session::ToolsMode;

/// Reset the offline fixture for each test run.
#[cfg(any(test, feature = "testing"))]
struct PerRunProvider {
    capabilities: ProviderCapabilities,
    adapter_label: String,
    scope_label: String,
    current: Mutex<PerRunState>,
}

#[cfg(any(test, feature = "testing"))]
struct PerRunState {
    run: Option<RunId>,
    provider: FakeProvider,
}

#[cfg(any(test, feature = "testing"))]
impl PerRunProvider {
    fn new() -> Self {
        let probe = FakeProvider::demo_two_turn();
        Self {
            capabilities: probe.capabilities(),
            adapter_label: probe.adapter_identity().to_owned(),
            scope_label: probe.continuation_scope(WEB_PROFILE),
            current: Mutex::new(PerRunState {
                run: None,
                provider: FakeProvider::demo_two_turn(),
            }),
        }
    }
}

#[cfg(any(test, feature = "testing"))]
impl ProviderPort for PerRunProvider {
    fn capabilities(&self) -> ProviderCapabilities {
        self.capabilities.clone()
    }

    fn adapter_identity(&self) -> &str {
        &self.adapter_label
    }

    fn continuation_scope(&self, _profile: &str) -> String {
        self.scope_label.clone()
    }

    fn stream(&self, request: &ModelRequest, context: &ProviderContext) -> Vec<ProviderEvent> {
        let mut current = self.current.lock().expect("demo provider lockable");
        if current.run.as_ref() != Some(request.run()) {
            current.run = Some(request.run().clone());
            current.provider = FakeProvider::demo_two_turn();
        }
        current.provider.stream(request, context)
    }
}

/// One web session: an owned runtime plus its unconsumed event receivers.
pub struct Session {
    lifecycle: Option<Arc<SessionLifecycle>>,
    execution: Value,
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    commands: Option<nxa_tools::SessionTasks>,
    #[cfg(unix)]
    exploration: Option<Arc<exploration::Controls>>,
    pending_handoffs: Arc<AtomicUsize>,
    inbox_changed: Arc<tokio::sync::Notify>,
    session: SessionId,
    /// Configured provider id this session was bound to at creation, or
    /// `None` for test fixtures. Fixed for the session's lifetime.
    provider: Option<String>,
    /// Configured model id bound at creation. `None` means the provider
    /// default or a test fixture.
    model: Option<String>,
    /// Last selection's bounded metadata-discovery cache, not a run binding.
    discovery_adapter: Mutex<Option<Arc<nxa_openai::OpenAiProvider>>>,
    /// Project id selected at creation, when the client supplied one. The
    /// root is already captured by the session's tool registrations.
    project: Option<String>,
    /// A catalog edit must not retarget an already assembled session.
    project_root: Option<PathBuf>,
    /// Whether the client asked for background delegation. Eligibility is
    /// still decided by the host; `exploration` is the effective result.
    delegation: bool,
    #[cfg(any(
        unix,
        all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
    ))]
    project_images: Option<ProjectImageReader>,
    runtime: Mutex<Runtime>,
    data: Mutex<mpsc::Receiver<nxa_core::RunEvent>>,
    control: Mutex<mpsc::Receiver<nxa_core::RunEvent>>,
    streaming: Mutex<bool>,
    next_request: AtomicU64,
    /// Events consumed from the channels that belong to a run other than
    /// the one being served. `try_recv` consumes, so a foreign event met
    /// while draining cannot be left in the channel; it is stashed here
    /// for its own waiter instead of being dropped.
    pending: Mutex<PendingEvents>,
    /// Unacknowledged SSE events survive socket failure in their original
    /// bounded owner, independently of the foreign-run pending store.
    delivery: Mutex<Vec<SseDelivery>>,
    last_activity: Mutex<Instant>,
    last_run: Mutex<Option<RunId>>,
    inbox: Mutex<SessionInbox>,
    attachments: Mutex<crate::attachments::DraftAttachments>,
    /// Present only for a session created by the experimental extension
    /// adapter. It binds access to the exact live session instance, so a
    /// legacy save/restore or cleanup that reuses an ID cannot inherit it.
    extension_owner: Option<extension::Owner>,
    /// Recent runs whose events were consumed by the scoped SSE route. Their
    /// channel events cannot be replayed; a second scoped or legacy attach
    /// must fail explicitly instead of waiting forever.
    scoped_observed: Mutex<VecDeque<RunId>>,
    /// Bounded mapping from runs minted for an extension scope to that scope.
    /// Run-scoped operations require this proof rather than session ownership
    /// alone, so an extension cannot inspect, observe, cancel or steer a
    /// trusted operator's run in the same session.
    extension_runs: Mutex<VecDeque<(RunId, ExtensionQueueScope)>>,
    projections: Mutex<VecDeque<(RunId, Arc<extension::IndependentProjection>)>>,
}

// Retain ownership for the grant's entire run budget, including earlier
// pages of history. Never infer ownership from a saved session ID.
const MAX_EXTENSION_RUNS: usize = nxa_extensions::control::MAX_GRANT_RUNS as usize;

/// Per-session extension ownership carried by queued user prompts.
#[derive(Clone)]
struct ExtensionQueueScope {
    token: String,
    installation: String,
    session: String,
    profile: Option<nxa_extensions::profiles::ResolvedProfile>,
    operation_scope: nxa_extensions::control::OperationScope,
    operation_id: Option<String>,
}

/// Installed by the operator before serving. Resolve at admission, not when
/// a queued run later reaches the head of its inbox.
pub type ProfileResolver = dyn Fn(
        &nxa_extensions::control::GrantView,
        &str,
        &str,
    ) -> Option<nxa_extensions::profiles::ResolvedProfile>
    + Send
    + Sync;

/// Trusted embedder hook for composing runtime-only host ports (for example
/// a scoped context source or decision provider) onto each new session.
pub type RuntimeComposer = dyn Fn(&SessionId, Runtime) -> Runtime + Send + Sync;

type SessionInbox = PromptInbox<ExtensionQueueScope>;

struct SseDelivery {
    ordering: OrderedEventConsumer,
    bytes: usize,
    retry: Option<nxa_core::RunEvent>,
    terminal: Option<nxa_core::RunEvent>,
}

impl SseDelivery {
    fn new(run: &RunId) -> Self {
        let mut ordering = OrderedEventConsumer::new(SSE_ORDERED_EVENT_BUFFER_CAPACITY);
        ordering.adopt(run);
        Self {
            ordering,
            bytes: 0,
            retry: None,
            terminal: None,
        }
    }

    fn pressured(&self) -> bool {
        self.bytes >= MAX_PENDING_BYTES
            || self.ordering.pending_len() >= SSE_ORDERED_EVENT_BUFFER_CAPACITY
    }

    fn missing_control(&self) -> Option<bool> {
        if !self.pressured() && self.retry.is_none() {
            return None;
        }
        // Both runtime channels are FIFO. Once read-ahead is full, the
        // earliest retained event's predecessor must be on the other side.
        self.ordering
            .first_pending()
            .map(|event| !is_control_payload(event.payload()))
    }

    fn retain(&mut self, event: nxa_core::RunEvent) {
        let bytes = pending_event_bytes(&event);
        let before = self.ordering.pending_len();
        match self.ordering.enqueue(event) {
            Ok(()) => {
                if self.ordering.pending_len() > before {
                    self.bytes = self.bytes.saturating_add(bytes);
                }
            }
            Err(event) => {
                // No further read-ahead is permitted until the missing FIFO
                // predecessor frees space. This is one owned reserve, not a
                // best-effort transfer into the cross-run pending store.
                self.retry = Some(*event);
            }
        }
    }

    fn write_ready(&mut self, stream: &mut impl Write) -> std::io::Result<()> {
        loop {
            if self.retry.as_ref().is_some_and(|event| {
                !self.pressured() || event.seq() == self.ordering.expected_sequence()
            }) && let Some(event) = self.retry.take()
            {
                self.retain(event);
            }
            if self
                .terminal
                .as_ref()
                .is_some_and(|event| event.seq() == self.ordering.expected_sequence())
                && let Some(event) = self.terminal.take()
            {
                self.retain(event);
            }
            let Some(event) = self.ordering.peek_ready() else {
                break;
            };
            let frame = format!(
                "id: {}\ndata: {}\n\n",
                event.seq(),
                crate::json::event_json(event)
            );
            stream.write_all(frame.as_bytes())?;
            stream.flush()?;
            self.bytes = self.bytes.saturating_sub(pending_event_bytes(event));
            self.ordering.pop_ready();
        }
        Ok(())
    }
}

#[derive(Default)]
struct PendingEvents {
    events: Vec<nxa_core::RunEvent>,
    bytes: usize,
    overflow: Option<(nxa_core::RunEvent, usize)>,
    // Interrupted scoped readers yield the slot to owners of retained events.
    // Their IDs stay pinned in scoped_observed until the drain resumes.
    deferred_drains: VecDeque<RunId>,
}

impl PendingEvents {
    fn runnable_drain(&self) -> Option<usize> {
        if self.deferred_drains.is_empty() {
            return None;
        }
        if self.can_receive_more() {
            return Some(0);
        }
        // Another reader may have stashed the missing terminal, even in
        // the overflow slot. Consuming retained events needs no free space.
        self.deferred_drains
            .iter()
            .position(|run| self.has_run(run))
    }

    fn has_run(&self, run: &RunId) -> bool {
        self.overflow
            .as_ref()
            .is_some_and(|(event, _)| event.run() == run)
            || self.events.iter().any(|event| event.run() == run)
    }

    fn can_receive_more(&self) -> bool {
        self.events.len() < MAX_PENDING_EVENTS
            && self.bytes < MAX_PENDING_BYTES
            && self.overflow.is_none()
    }

    /// Stores one event within the ordinary budget, or the single reserve
    /// slot. `false` means the reserve was consumed and the caller must stop
    /// receiving until a reconnect drains retained events.
    fn push(&mut self, event: nxa_core::RunEvent) -> bool {
        let bytes = pending_event_bytes(&event);
        if bytes > MAX_PENDING_OVERFLOW_BYTES {
            // Current core event constructors and runtime output budgets keep
            // every encoded event below this ceiling. Treat a contract breach
            // as a transport failure; never let one malformed event bypass
            // the retained-byte bound.
            eprintln!("nxa-server: runtime event exceeded the SSE event budget");
            return false;
        }
        if self.events.len() < MAX_PENDING_EVENTS
            && self.bytes.saturating_add(bytes) <= MAX_PENDING_BYTES
        {
            self.bytes += bytes;
            self.events.push(event);
            true
        } else if self.overflow.is_none() && bytes <= MAX_PENDING_OVERFLOW_BYTES {
            self.overflow = Some((event, bytes));
            false
        } else {
            false
        }
    }

    fn pop_run(&mut self, run: &RunId) -> Option<nxa_core::RunEvent> {
        let event_pos = self
            .events
            .iter()
            .enumerate()
            .filter(|(_, event)| event.run() == run)
            .min_by_key(|(_, event)| event.seq())
            .map(|(index, _)| index);
        let overflow_matches = self
            .overflow
            .as_ref()
            .is_some_and(|(event, _)| event.run() == run);
        if let Some(index) = event_pos {
            let pending_seq = self.events[index].seq();
            if overflow_matches
                && self
                    .overflow
                    .as_ref()
                    .is_some_and(|(event, _)| event.seq() < pending_seq)
            {
                return self.overflow.take().map(|(event, _)| event);
            }
            let pending = self.events.remove(index);
            self.bytes = self.bytes.saturating_sub(pending_event_bytes(&pending));
            Some(pending)
        } else if overflow_matches {
            let (event, _) = self.overflow.take().expect("matched overflow exists");
            Some(event)
        } else {
            None
        }
    }
}

impl Session {
    /// Builds the next correlation identity for this session.
    fn request_id(&self) -> RequestId {
        let n = self.next_request.fetch_add(1, Ordering::SeqCst);
        RequestId::new(format!("req-web-{n}")).expect("counter request id is valid")
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Ok(runtime) = self.runtime.get_mut() {
            runtime.stop_explorations();
        }
        self.inbox_changed.notify_waiters();
        if let Some(lifecycle) = &self.lifecycle {
            lifecycle.publish(SessionNotice::Closed(self.session.clone()));
            lifecycle.observe_close(self.session.clone());
        }
    }
}

/// Shared server state: runtime ports, live sessions, user configuration,
/// and the HTTP caller credential.
pub struct Server {
    #[cfg(any(test, feature = "testing"))]
    scripted: bool,
    handle: tokio::runtime::Handle,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    shutting_down: Arc<std::sync::atomic::AtomicBool>,
    pending_sessions: AtomicUsize,
    next_restore: AtomicU64,
    #[cfg(unix)]
    project_picker: Mutex<()>,
    /// The live configuration document. Every read and write goes through
    /// this one lock so a run's usage record and the redacted summary can
    /// never observe a half-applied change.
    config: Arc<Mutex<UserConfig>>,
    /// Explicit provider document path. Managed Windows saves use their
    /// bound private store instead.
    config_path: Option<PathBuf>,
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    windows_config: Option<nxa_config::WindowsConfigStore>,
    #[cfg(unix)]
    plugins: plugins::Catalog,
    /// Finite runtime limits applied to sessions created after startup.
    limits: Limits,
    provider_settings: ProviderSettings,
    server_settings: ServerSettings,
    tools_settings: ToolsSettings,
    session_store: Option<SessionStoreHandle>,
    /// The store is scoped to the selected startup workspace by NTFS ID.
    startup_project_history: bool,
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    windows_selection: Option<Mutex<nxa_session::WindowsDesktopSelection>>,
    session_projects: Mutex<Option<SessionProjects>>,
    /// Accepted run id to the model id it was submitted with. Entries are
    /// consumed by the completion watcher, a terminal SSE event, a subsequent
    /// run, or safe idle reclamation; admission caps retained entries.
    run_models: Mutex<HashMap<String, String>>,
    completion_watchers: Arc<AtomicUsize>,
    /// Tool wiring for sessions created after the call. Startup-only: set
    /// before serving, alongside [`Server::set_config`].
    tools_mode: ToolsMode,
    #[cfg(all(unix, feature = "container"))]
    container_manager: Option<(
        nxa_container::ContainerManager,
        nxa_container::ContainerAllocation,
    )>,
    /// Catalog sessions outside the startup workspace never inherit its grants.
    #[cfg(all(unix, feature = "container"))]
    catalog_containers: Option<nxa_container::ContainerManager>,
    #[cfg(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc",
        feature = "windows-beta"
    ))]
    windows_beta: Option<Arc<nxa_tools::windows_exec::WindowsBetaExec>>,
    #[cfg(unix)]
    mutation_ownership: nxa_tools::MutationOwnership,
    #[cfg(unix)]
    default_image_root: Option<PathBuf>,
    /// Web-selectable project roots. Empty by default; the startup tool root
    /// is exposed separately as the reserved `default` project.
    projects: Mutex<ProjectCatalog>,
    /// Optional catalog file. `None` keeps project additions in memory.
    projects_path: Option<PathBuf>,
    auth_token: Option<AuthToken>,
    #[cfg(unix)]
    pub(crate) auth_token_env: Option<String>,
    extension_control: Option<Arc<dyn extension::Adapter>>,
    #[cfg(unix)]
    peer_target: Option<(String, String)>,
    #[cfg(unix)]
    peer_decisions: Option<Arc<RuntimeComposer>>,
    #[cfg(unix)]
    peer_workspace: Option<peer::Workspace>,
    #[cfg(unix)]
    peer_controls: Vec<peer::BindingControl>,
    lifecycle: Option<Arc<SessionLifecycle>>,
    profile_resolver: Option<Arc<ProfileResolver>>,
    runtime_composer: Option<Arc<RuntimeComposer>>,
    host_backend: Option<String>,
    host_tools: Vec<(
        Arc<dyn nxa_core::ToolPort + Send + Sync>,
        nxa_core::ToolAccess,
    )>,
    host_providers: HashMap<String, (String, Arc<dyn ProviderPort + Send + Sync>)>,
    #[cfg(test)]
    extension_before_dispatch: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(test)]
    extension_before_submit_finish: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(test)]
    extension_before_insert: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(test)]
    extension_after_terminal_consumed: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(test)]
    stream_before_attach: Option<Arc<dyn Fn() + Send + Sync>>,
    desktop_launcher: bool,
    desktop_login: Mutex<Vec<DesktopLogin>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Ok(sessions) = self.sessions.get_mut() {
            for session in sessions.values() {
                #[cfg(all(
                    feature = "session-tasks-internal",
                    any(target_os = "macos", target_os = "linux")
                ))]
                if let Some(commands) = &session.commands {
                    commands.close();
                }
                if let Ok(runtime) = session.runtime.lock() {
                    runtime.stop_explorations();
                }
            }
        }
    }
}

struct SessionProjects {
    path: PathBuf,
    entries: HashMap<String, Option<String>>,
}

impl SessionProjects {
    fn save(
        &self,
        entries: &HashMap<String, Option<String>>,
    ) -> Result<(), crate::projects::ProjectError> {
        crate::projects::write_project_data(&self.path, &body_json(serde_json::json!(entries)))
    }
}

struct DesktopLogin {
    code: String,
    token: String,
    expires_at: std::time::Instant,
}

/// Distinguishes a rejected catalog edit from a lock/load/save failure so
/// callers keep the existing HTTP status mapping for each stage.
enum ProjectUpdateError {
    Rejected(Response),
    Persist(ProjectError),
}

/// Session creation failure with its HTTP status and static diagnostic.
/// Rejected input never echoes caller text.
pub struct SessionError {
    status: u16,
    message: &'static str,
}

impl SessionError {
    fn new(status: u16, message: &'static str) -> Self {
        Self { status, message }
    }

    /// Returns the HTTP status for this failure.
    #[must_use]
    pub fn status(&self) -> u16 {
        self.status
    }

    /// Returns the static diagnostic.
    #[must_use]
    pub fn message(&self) -> &'static str {
        self.message
    }

    /// Maps back to a domain error for the legacy constructor path.
    #[cfg(any(test, feature = "testing", target_os = "windows"))]
    fn into_agent_error(self) -> nxa_core::AgentError {
        nxa_core::AgentError::new(
            nxa_core::ErrorCategory::InvalidInput,
            self.message,
            nxa_core::RetryGuidance::DoNotRetry,
        )
        .expect("static safe session message builds")
    }
}

impl From<nxa_bootstrap::session::SessionBuildError> for SessionError {
    fn from(error: nxa_bootstrap::session::SessionBuildError) -> Self {
        if let Some(detail) = error.detail() {
            eprintln!("container environment preparation failed: {detail}");
        }
        let status = match error.kind() {
            nxa_bootstrap::session::SessionBuildErrorKind::InvalidRequest => 400,
            nxa_bootstrap::session::SessionBuildErrorKind::Conflict => 409,
            nxa_bootstrap::session::SessionBuildErrorKind::Unavailable => 503,
            nxa_bootstrap::session::SessionBuildErrorKind::CredentialUnavailable => 503,
            nxa_bootstrap::session::SessionBuildErrorKind::UnsupportedCapability => 400,
            nxa_bootstrap::session::SessionBuildErrorKind::Internal => 500,
        };
        SessionError::new(status, error.message())
    }
}

struct SessionAdmission<'a>(&'a AtomicUsize);

#[cfg(unix)]
struct PendingChildHandoff(Arc<AtomicUsize>);

#[cfg(unix)]
impl Drop for PendingChildHandoff {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Drop for SessionAdmission<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn project_binding_live(path: &Path, id: &str, root: &Path) -> bool {
    ProjectCatalog::load(path).is_ok_and(|snapshot| {
        snapshot.is_some_and(|catalog| nxa_bootstrap::project_workspace(&catalog, id) == Ok(root))
    })
}

impl Server {
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    pub(crate) fn shutdown_commands(&self) {
        self.shutting_down.store(true, Ordering::Release);
        // Publication checks the gate under this same lock. Never hold the
        // session map while waiting for a spawn or a process group to finish.
        let sessions: Vec<_> = self
            .sessions
            .lock()
            .expect("sessions lockable")
            .values()
            .cloned()
            .collect();
        for owner in sessions.iter().filter_map(|s| s.commands.as_ref()) {
            owner.request_close();
        }
        for owner in sessions.iter().filter_map(|s| s.commands.as_ref()) {
            if !owner.close() {
                logging::event("server.shutdown", format_args!("command cleanup pending"));
                while owner.busy() {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
    }

    fn catalog_root(&self) -> Option<&Path> {
        match &self.tools_mode {
            #[cfg(unix)]
            ToolsMode::Unrestricted { root } => Some(root),
            ToolsMode::Development { root } | ToolsMode::RealFiles { root } => Some(root),
            #[cfg(all(unix, feature = "container"))]
            ToolsMode::Container { root, .. }
                if self.auth_token.is_some()
                    && (self.catalog_containers.is_some()
                        || self.container_manager.as_ref().is_some_and(
                            |(manager, allocation)| {
                                *allocation == nxa_container::ContainerAllocation::Dedicated
                                    && manager.supports_project_selection()
                            },
                        )) =>
            {
                Some(root)
            }
            _ => None,
        }
    }

    /// Creates shared state around the Tokio handle used for `block_on`.
    ///
    /// The server starts with [`UserConfig::default_config`], no
    /// configuration path, and no workspace tools. Call
    /// [`Server::set_config`] and [`Server::set_tools_mode`] before serving
    /// to enable submit selection, favourites, persisted recents, and real
    /// jailed file tools.
    #[must_use]
    pub fn new(handle: tokio::runtime::Handle) -> Self {
        Self {
            #[cfg(any(test, feature = "testing"))]
            scripted: false,
            handle,
            sessions: Mutex::new(HashMap::new()),
            #[cfg(all(
                feature = "session-tasks-internal",
                any(target_os = "macos", target_os = "linux")
            ))]
            shutting_down: Arc::default(),
            pending_sessions: AtomicUsize::new(0),
            next_restore: AtomicU64::new(1),
            #[cfg(unix)]
            project_picker: Mutex::new(()),
            config: Arc::new(Mutex::new(UserConfig::default_config())),
            config_path: None,
            #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
            windows_config: None,
            #[cfg(unix)]
            plugins: plugins::Catalog::default(),
            limits: nxa_config::SettingsProfile::Server.default_limits(),
            provider_settings: ProviderSettings::default(),
            server_settings: ServerSettings::default(),
            tools_settings: ToolsSettings::default(),
            session_store: None,
            startup_project_history: false,
            #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
            windows_selection: None,
            session_projects: Mutex::new(None),
            run_models: Mutex::new(HashMap::new()),
            completion_watchers: Arc::new(AtomicUsize::new(0)),
            tools_mode: ToolsMode::Disabled,
            #[cfg(all(unix, feature = "container"))]
            container_manager: None,
            #[cfg(all(unix, feature = "container"))]
            catalog_containers: None,
            #[cfg(all(
                target_os = "windows",
                target_arch = "x86_64",
                target_env = "msvc",
                feature = "windows-beta"
            ))]
            windows_beta: None,
            #[cfg(unix)]
            mutation_ownership: Default::default(),
            #[cfg(unix)]
            default_image_root: None,
            projects: Mutex::new(ProjectCatalog::default()),
            projects_path: None,
            auth_token: None,
            #[cfg(unix)]
            auth_token_env: None,
            extension_control: None,
            #[cfg(unix)]
            peer_target: None,
            #[cfg(unix)]
            peer_decisions: None,
            #[cfg(unix)]
            peer_workspace: None,
            #[cfg(unix)]
            peer_controls: Vec::new(),
            lifecycle: None,
            profile_resolver: None,
            runtime_composer: None,
            host_backend: None,
            host_tools: Vec::new(),
            host_providers: HashMap::new(),
            #[cfg(test)]
            extension_before_dispatch: None,
            #[cfg(test)]
            extension_before_submit_finish: None,
            #[cfg(test)]
            extension_before_insert: None,
            #[cfg(test)]
            extension_after_terminal_consumed: None,
            #[cfg(test)]
            stream_before_attach: None,
            desktop_launcher: false,
            desktop_login: Mutex::new(Vec::new()),
        }
    }

    /// Opt in to shared or project-dedicated reuse before serving sessions.
    #[cfg(all(unix, feature = "container"))]
    pub fn set_container_allocation(&mut self, allocation: nxa_container::ContainerAllocation) {
        self.container_manager = Some((Default::default(), allocation));
        self.catalog_containers = None;
    }

    #[cfg(all(unix, feature = "container"))]
    pub(crate) fn set_catalog_mounts(
        &mut self,
        root: &Path,
        selection: &str,
    ) -> Result<(), &'static str> {
        if !matches!(
            self.container_manager,
            Some((_, nxa_container::ContainerAllocation::Shared))
        ) {
            return Err("catalog mounts require shared allocation");
        }
        let mut grants = Vec::new();
        for item in selection.split(',') {
            let (id, access) = item.split_once(':').ok_or("invalid catalog mount")?;
            let project = self
                .projects
                .get_mut()
                .expect("projects lockable")
                .find(id)
                .filter(|project| project.available())
                .ok_or("unknown catalog mount")?;
            let writable = match access {
                "ro" => false,
                "rw" => true,
                _ => return Err("invalid catalog mount access"),
            };
            grants.push(serde_json::json!({"name":id,"root":project.path,"writable":writable}));
        }
        self.set_container_projects(root, &Value::Array(grants).to_string())?;
        self.catalog_containers = Some(Default::default());
        Ok(())
    }

    #[cfg(all(unix, feature = "container"))]
    pub(crate) fn set_container_projects(
        &mut self,
        root: &Path,
        json: &str,
    ) -> Result<(), &'static str> {
        let (manager, _) = self
            .container_manager
            .as_mut()
            .ok_or("NXA_CONTAINER_PROJECTS requires NXA_CONTAINER_ALLOCATION")?;
        *manager = nxa_container::ContainerManager::with_projects(root, json)
            .map_err(|_| "invalid NXA_CONTAINER_PROJECTS grants or project directories")?;
        Ok(())
    }

    /// Installs the tool wiring for sessions created after this call.
    /// Real roots are validated eagerly so an unreadable jail fails at
    /// startup, never at the first submit.
    pub fn set_tools_mode(&mut self, mode: ToolsMode) -> Result<(), nxa_core::AgentError> {
        #[cfg(all(
            target_os = "windows",
            target_arch = "x86_64",
            target_env = "msvc",
            feature = "windows-beta"
        ))]
        if self.windows_beta.is_some() {
            return Err(
                SessionError::new(409, "Windows Beta tool mode is already bound")
                    .into_agent_error(),
            );
        }
        #[cfg(unix)]
        {
            if let ToolsMode::RealFiles { root } | ToolsMode::Development { root } = &mode {
                ScopedReader::with_root(root)?;
            }
            #[cfg(feature = "container")]
            if let ToolsMode::Container { root, .. } = &mode {
                ScopedReader::with_root(root)?;
            }
            if let ToolsMode::Development { root } = &mode {
                Policy::development(root)?;
            }
            if let ToolsMode::Unrestricted { root } = &mode {
                Policy::unrestricted(root)?;
            }
        }
        #[cfg(not(unix))]
        match &mode {
            ToolsMode::Disabled => {}
            ToolsMode::RealFiles { root } => {
                nxa_tools::windows_workspace_read_tools(root, &self.tools_settings)?;
            }
            _ => {
                return Err(
                    SessionError::new(409, "tool mode is unavailable on Windows")
                        .into_agent_error(),
                );
            }
        }
        if matches!(mode, ToolsMode::Disabled) && !self.host_tools.is_empty() {
            return Err(host_api_error(
                "configured host tools require enabled tools",
            ));
        }
        self.tools_mode = mode;
        #[cfg(unix)]
        {
            self.default_image_root = self
                .catalog_root()
                .and_then(|root| std::path::absolute(root).ok())
                .and_then(|root| crate::projects::validate_project_root(&root).ok());
        }
        Ok(())
    }

    /// Bind Windows Beta to the authenticated startup workspace. Failure
    /// is a startup error; it never silently changes the command backend.
    #[cfg(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc",
        feature = "windows-beta"
    ))]
    pub fn enable_windows_beta(&mut self) -> std::io::Result<()> {
        let ToolsMode::RealFiles { root } = &self.tools_mode else {
            return Err(std::io::Error::other(
                "Windows Beta needs a validated startup workspace",
            ));
        };
        if self.auth_token.is_none()
            || self.windows_beta.is_some()
            || self.session_store.is_some()
            || !self
                .sessions
                .get_mut()
                .expect("sessions lockable")
                .is_empty()
        {
            return Err(std::io::Error::other(
                "Windows Beta must bind before serving authenticated sessions",
            ));
        }
        self.windows_beta = Some(nxa_tools::windows_exec::WindowsBetaExec::open(
            root,
            &self.tools_settings,
        )?);
        Ok(())
    }

    /// Sets the validated finite run limits for subsequently created sessions.
    /// Startup-only, like tool wiring; existing sessions are never changed.
    pub fn set_limits(&mut self, limits: Limits) -> Result<(), nxa_core::AgentError> {
        limits.validate()?;
        self.limits = limits;
        Ok(())
    }

    /// Installs timeout and retry bounds for subsequently created providers.
    /// Existing session adapters retain their settings.
    pub fn set_provider_settings(
        &mut self,
        settings: &ProviderSettings,
    ) -> Result<(), nxa_core::AgentError> {
        nxa_openai::OpenAiProvider::validate_operational_settings(settings)?;
        self.provider_settings = settings.clone();
        Ok(())
    }

    /// Installs admission and idle settings before any sessions are admitted.
    /// Invalid values or existing/pending sessions leave settings unchanged.
    pub fn set_server_settings(
        &mut self,
        settings: &ServerSettings,
    ) -> Result<(), nxa_core::AgentError> {
        let invalid = || {
            nxa_core::AgentError::new(
                nxa_core::ErrorCategory::InvalidInput,
                "server settings are invalid or sessions already exist",
                nxa_core::RetryGuidance::DoNotRetry,
            )
            .expect("static safe settings message builds")
        };
        settings.validate().map_err(|_| invalid())?;
        if !self.sessions.lock().expect("sessions lockable").is_empty()
            || self.pending_sessions.load(Ordering::Acquire) != 0
        {
            return Err(invalid());
        }
        self.server_settings = settings.clone();
        Ok(())
    }

    /// Installs tool bounds before any sessions are admitted.
    /// Invalid values or existing/pending sessions leave settings unchanged.
    pub fn set_tools_settings(
        &mut self,
        settings: &ToolsSettings,
    ) -> Result<(), nxa_core::AgentError> {
        let invalid = || {
            nxa_core::AgentError::new(
                nxa_core::ErrorCategory::InvalidInput,
                "tool settings are invalid or sessions already exist",
                nxa_core::RetryGuidance::DoNotRetry,
            )
            .expect("static safe settings message builds")
        };
        settings.validate().map_err(|_| invalid())?;
        #[cfg(all(
            target_os = "windows",
            target_arch = "x86_64",
            target_env = "msvc",
            feature = "windows-beta"
        ))]
        if self.windows_beta.is_some() {
            return Err(invalid());
        }
        if !self.sessions.lock().expect("sessions lockable").is_empty()
            || self.pending_sessions.load(Ordering::Acquire) != 0
        {
            return Err(invalid());
        }
        self.tools_settings = settings.clone();
        Ok(())
    }

    /// Installs the user configuration and the file it is saved to.
    ///
    /// `path` of `None` keeps later changes in memory only. Changing the
    /// document never touches live runs: selection is resolved per submit
    /// and a run's recorded model is already fixed at acceptance.
    pub fn set_config(&mut self, config: UserConfig, path: Option<PathBuf>) {
        *self.config.lock().expect("config lockable") = config;
        self.config_path = path;
        #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
        {
            self.windows_config = None;
        }
    }

    /// Bind the verified managed store corresponding to the startup config.
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    pub fn set_windows_config_store(&mut self, store: nxa_config::WindowsConfigStore) {
        self.windows_config = Some(store);
    }

    /// Enables the experimental scoped extension adapter on this server.
    /// Disabled by default. The dedicated peer launcher uses the adapter
    /// internally, without exposing the grant bridge on loopback.
    pub fn set_extension_control(
        &mut self,
        control: Arc<nxa_extensions::control::ExtensionControl>,
    ) {
        self.extension_control = Some(Arc::new(control));
    }

    pub fn set_extension_profiles(&mut self, resolver: Arc<ProfileResolver>) {
        self.profile_resolver = Some(resolver);
    }

    /// Installs a trusted host composer for newly created session runtimes.
    /// The host may attach context sources, decision providers or run hooks.
    pub fn set_runtime_composer(&mut self, composer: Arc<RuntimeComposer>) {
        self.runtime_composer = Some(composer);
    }

    /// Installs trusted external tool/backend ports with host-assigned access
    /// categories and a bounded host backend label reported in execution
    /// metadata. They join enabled tool assemblies without being discoverable
    /// from configuration, workspace files or Plugin v2.
    pub fn set_host_tools(
        &mut self,
        backend: impl Into<String>,
        tools: Vec<nxa_core::ToolRegistration>,
    ) -> Result<(), nxa_core::AgentError> {
        let backend = backend.into();
        if backend.is_empty()
            || backend.len() > 64
            || !backend
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'))
        {
            return Err(host_api_error("host backend label is invalid"));
        }
        if !tools.is_empty() && matches!(self.tools_mode, ToolsMode::Disabled) {
            return Err(host_api_error("host tools require enabled tools"));
        }
        self.host_backend = if tools.is_empty() {
            None
        } else {
            Some(backend)
        };
        self.host_tools = tools.into_iter().map(|tool| tool.into_parts()).collect();
        Ok(())
    }

    /// Installs a trusted external provider port bound to one explicit model
    /// identity under a host-only identifier. A port is selected only for
    /// that exact model; multiple models require distinct registrations and
    /// ports. Reserved `@` IDs and configured-provider collisions in either
    /// registration order are rejected.
    pub fn set_host_provider(
        &mut self,
        id: impl Into<String>,
        model: impl Into<String>,
        provider: Arc<dyn ProviderPort + Send + Sync>,
    ) -> Result<(), nxa_core::AgentError> {
        let id = id.into();
        if id.is_empty() || id.starts_with('@') || id.len() > 128 {
            return Err(host_api_error("host provider id is invalid"));
        }
        let model = model.into();
        if model.is_empty() || model.len() > 128 || model.chars().any(char::is_control) {
            return Err(host_api_error("host provider model binding is invalid"));
        }
        if self
            .config
            .lock()
            .expect("config lockable")
            .provider(&id)
            .is_some()
        {
            return Err(host_api_error(
                "host provider id conflicts with configuration",
            ));
        }
        if !provider.capabilities().text {
            return Err(host_api_error("host provider must support text output"));
        }
        if self
            .host_providers
            .values()
            .any(|(_, existing)| Arc::ptr_eq(existing, &provider))
        {
            return Err(host_api_error("host provider port is already registered"));
        }
        self.host_providers.insert(id, (model, provider));
        Ok(())
    }

    fn host_provider(
        &self,
        id: &str,
        model: Option<&str>,
    ) -> Result<Option<Arc<dyn ProviderPort + Send + Sync>>, SessionError> {
        let Some((allowed, provider)) = self.host_providers.get(id) else {
            return Ok(None);
        };
        if self
            .config
            .lock()
            .expect("config lockable")
            .provider(id)
            .is_some()
        {
            return Err(SessionError::new(
                409,
                "host provider id conflicts with configuration",
            ));
        }
        if model != Some(allowed.as_str()) {
            return Err(SessionError::new(
                400,
                "host provider model binding is invalid",
            ));
        }
        Ok(Some(provider.clone()))
    }

    /// Opt into deterministic, unbound sessions for integration tests.
    #[cfg(feature = "testing")]
    pub fn scripted_for_tests(handle: tokio::runtime::Handle) -> Self {
        let mut server = Self::new(handle);
        server.scripted = true;
        server
    }

    /// Routes a parsed request. Returns `None` when the SSE loop took over
    /// the stream (headers already written); anything else is framed here.
    fn route(self: &Arc<Self>, request: &Request, stream: &mut TcpStream) -> Option<Response> {
        #[cfg(unix)]
        if self.peer_target.is_some()
            && request.method == "POST"
            && matches!(
                request.path.as_str(),
                "/peer/operator/restore" | "/peer/operator/transfer" | "/peer/operator/revoke"
            )
        {
            return Some(peer::operator(self, request));
        }
        if request.method == "GET" {
            if let Some(response) = crate::web::response(request.route_path()) {
                return Some(response);
            }
            #[cfg(not(feature = "web"))]
            if crate::web::requested_ui_path(request.route_path()) {
                return Some(error_response(
                    503,
                    "web interface is unavailable in this build",
                ));
            }
        }
        let parsed: Value = if request.method == "POST" && request.route_path() == "/plugins" {
            match std::str::from_utf8(&request.body).ok().and_then(|text| {
                nxa_validation::parse_object(text, crate::http::MAX_BODY_BYTES).ok()
            }) {
                Some(value) => value,
                None => {
                    return Some(error_response(400, "plugin request is invalid"));
                }
            }
        } else if request.body.is_empty() {
            Value::Null
        } else {
            match serde_json::from_slice(&request.body) {
                Ok(value) => value,
                Err(_) => {
                    return Some(error_response(400, "request body is invalid"));
                }
            }
        };
        let body = &parsed;
        let route = route_path(&request.method, &request.path);
        #[cfg(not(unix))]
        if matches!(
            route,
            Route::ImportSessionProjects
                | Route::AddProject
                | Route::RemoveProject { .. }
                | Route::RemoveProjectAndSessions { .. }
                | Route::RenameProject { .. }
        ) {
            return Some(unavailable_on_windows());
        }
        #[cfg(not(unix))]
        if matches!(
            route,
            Route::UpdateThinking
                | Route::AddFavourite
                | Route::RemoveFavourite { .. }
                | Route::UpsertProvider
                | Route::RemoveProvider { .. }
                | Route::UpsertModel
                | Route::EditModel { .. }
                | Route::RemoveModel { .. }
        ) {
            #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
            let writable = self.windows_config.is_some();
            #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
            let writable = false;
            if !writable {
                if self.config_path.is_some() {
                    return Some(error_response(
                        501,
                        "explicit provider files are read-only on Windows; launch without --config and NXA_CONFIG to edit managed settings",
                    ));
                }
                return Some(unavailable_on_windows());
            }
        }
        match route {
            Route::Health => Some(json_value_response(200, crate::json::health_json())),
            Route::DesktopLogin => {
                let Some(code) = body_str(body, "code") else {
                    return Some(error_response(401, "desktop login failed"));
                };
                let Some(token) = self.redeem_desktop_login(code) else {
                    return Some(error_response(401, "desktop login failed"));
                };
                Some(json_value_response(200, serde_json::json!({ "token": token })))
            }
            Route::IssueDesktopLogin => {
                let Some(code) = body_str(body, "code") else {
                    return Some(error_response(400, "invalid login request"));
                };
                match self.issue_desktop_login(code) {
                    Ok(()) => Some(json_response(204, Vec::new())),
                    Err(_) => Some(error_response(400, "invalid login request")),
                }
            }
            Route::ListSessions => Some(self.saved_sessions_page(request.query("cursor"))),
            Route::SelectDesktopSession => {
                #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
                {
                    Some(self.select_desktop_session(body))
                }
                #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
                None
            }
            Route::CreateSession => {
                let (provider, model, project) = match selected_identities(body) {
                    Ok(selection) => selection,
                    Err(response) => return Some(response),
                };
                let delegation = match requested_delegation(body) {
                    Ok(delegation) => delegation,
                    Err(response) => return Some(response),
                };
                let project = self.session_project(project);
                let task_completions = match body.get("task_completions") {
                    None => false,
                    Some(Value::Bool(enabled)) => *enabled,
                    _ => return Some(error_response(400, "task_completions must be a boolean")),
                };
                match self.create_session_inner(provider, model, project, delegation, task_completions) {
                    Ok(token) => {
                        let mut reply = self.session_json(&token);
                        if task_completions {
                            reply["task_completions"] = Value::Bool(true);
                        }
                        if let Some(id) = provider {
                            reply["provider"] = Value::String(id.to_owned());
                        }
                        if let Some(name) = model {
                            reply["model"] = Value::String(name.to_owned());
                        }
                        if let Some(project) = project {
                            reply["project"] = Value::String(project.to_owned());
                        }
                        Some(json_value_response(201, reply))
                    }
                    Err(error) => Some(error_response(error.status(), error.message())),
                }
            }
            Route::RestoreSaved { session } => {
                let (provider, model, project) = match selected_identities(body) {
                    Ok(selection) => selection,
                    Err(response) => return Some(response),
                };
                let delegation = match requested_delegation(body) {
                    Ok(delegation) => delegation,
                    Err(response) => return Some(response),
                };
                let success = |token: String, project: Option<&str>| {
                    let mut reply = self.session_json(&token);
                    reply["restored"] = Value::Bool(true);
                    reply["project"] = serde_json::json!(project);
                    json_value_response(200, reply)
                };
                let open_project = self
                    .sessions
                    .lock()
                    .expect("sessions lockable")
                    .get(session)
                    .and_then(|existing| {
                        (existing.extension_owner.is_none()
                            && existing.provider.as_deref() == provider
                            && existing.model.as_deref() == model
                            && existing.delegation == delegation
                            && (project.is_none() || project == existing.project.as_deref()))
                        .then(|| existing.project.clone())
                    });
                if let Some(open_project) = open_project {
                    return Some(
                        match self.restore_session(
                            session,
                            provider,
                            model,
                            open_project.as_deref(),
                            delegation,
                        ) {
                            Ok(token) => success(token, open_project.as_deref()),
                            Err(error) => error_response(error.status(), error.message()),
                        },
                    );
                }
                let Ok(session_id) = SessionId::new(session) else {
                    return Some(error_response(400, "invalid session"));
                };
                if let Some(lifecycle) = &self.lifecycle
                    && let Err(error) = lifecycle.check(&self.handle, &session_id, true)
                {
                    return Some(error_response(error.status(), error.message()));
                }
                let binding = if let Some(store)=self.session_store.as_ref().filter(|s|s.indexed()){
                    match store.saved_identity(&session_id){
                        Ok(Some((project,_,_))) if project==DEFAULT_PROJECT_ID && self.catalog_root().is_none()=>Some(None),
                        Ok(Some((project,_,_)))=>Some(Some(project)),
                        Ok(None)=>return Some(error_response(404, "saved session was not found")),
                        Err(_)=>return Some(error_response(503, "session index is unavailable")),
                    }
                }else{self
                    .session_projects
                    .lock()
                    .expect("session projects lockable")
                    .as_ref()
                    .and_then(|bindings| bindings.entries.get(session))
                    .cloned()};
                if let (Some(requested), Some(bound)) = (project, &binding)
                    && Some(requested) != bound.as_deref()
                {
                    return Some(error_response(409, "requested project conflicts with the saved project"));
                }
                let project = self.session_project(binding.as_ref().map_or(project, |bound| bound.as_deref()));
                match self.restore_session_owned(
                    session,
                    provider,
                    model,
                    project,
                    delegation,
                    None,
                    true,
                ) {
                    Ok(token) => Some(success(token, project)),
                    Err(error) => Some(error_response(error.status(), error.message())),
                }
            }
            Route::ImportSessionProjects => Some(self.import_session_projects(body)),
            Route::SavedHistory { session } => {
                let after = request
                    .query("after")
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or(0);
                let limit = request
                    .query("limit")
                    .and_then(|value| value.parse::<usize>().ok())
                    .map_or(100, |value| value.clamp(1, 100));
                if let Some(before) = request.query("before") {
                    let before = match before {
                        "latest" => u64::MAX,
                        value => match value.parse::<u64>() {
                            Ok(cursor) if cursor > 0 => cursor,
                            _ => {
                                return Some(error_response(400, "invalid history cursor"));
                            }
                        },
                    };
                    Some(self.saved_history_page(
                        session,
                        after,
                        limit,
                        Some(before),
                        request.query("view") == Some("important"),
                    ))
                } else {
                    Some(self.saved_history(session, after, limit))
                }
            }
            #[cfg(any(unix, all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
            Route::ProjectImage { session } => self.with_session(session, |entry| {
                let Some(path) = body_str(body, "path") else {
                    return Some(error_response(400, "image path is required"));
                };
                let response = match entry
                    .project_images
                    .as_ref()
                    .map(|reader| reader.read(path))
                {
                    Some(Ok(bytes)) => Response::new(200, "application/octet-stream", bytes),
                    Some(Err(message)) => error_response(404, message),
                    None => error_response(404, "project image is unavailable"),
                };
                Some(response)
            }),
            Route::DeleteSaved { session } => Some(self.delete_saved_session(session)),
            Route::StageAttachments { session } => self.with_session(session, |entry| {
                if entry.provider.is_none() {
                    return Some(error_response(409, "attachments need a configured model"));
                }
                let result = entry
                    .attachments
                    .lock()
                    .expect("attachments lockable")
                    .stage(body);
                Some(match result {
                    Ok(()) => json_value_response(201, serde_json::json!({"reply": "staged"})),
                    Err((status, message)) => error_response(status, message),
                })
            }),
            Route::SubmitRun { session } => self.with_session(session, |entry| {
                let response = self.submit_run(&entry, body);
                if response
                    .as_ref()
                    .is_some_and(|reply| matches!(reply.status, 201 | 202))
                    && let Some(id) = body_str(body, "attachment_id")
                {
                    entry
                        .attachments
                        .lock()
                        .expect("attachments lockable")
                        .accept(id);
                }
                response
            }),
            Route::SideQuestion { session } => self.with_session(session, |entry| {
                if entry.extension_owner.is_some() {
                    return Some(error_response(
                        403,
                        "side questions are unavailable for extension-owned sessions",
                    ));
                }
                let Some(provider) = entry.provider.as_deref() else {
                    return Some(error_response(409, "side questions need a configured model"));
                };
                let host_provider = match self.host_provider(provider, entry.model.as_deref()) {
                    Ok(provider) => provider,
                    Err(error) => {
                        return Some(error_response(error.status(), error.message()));
                    }
                };
                let provider_port: Arc<dyn ProviderPort + Send + Sync> =
                    if let Some(host) = host_provider {
                        host
                    } else {
                        let (adapter, _) =
                            match self.select_provider(provider, entry.model.as_deref()) {
                                Ok(selection) => selection,
                                Err(error) => {
                                    return Some(error_response(error.status, error.message));
                                }
                            };
                        Arc::new(adapter)
                    };
                let runtime = match entry
                    .runtime
                    .lock()
                    .expect("runtime lockable")
                    .with_provider(provider_port)
                {
                    Ok(runtime) => runtime,
                    Err(_) => return Some(error_response(400, "provider capabilities do not satisfy runtime requirements")),
                };
                let question = body_str(body, "question").unwrap_or("");
                Some(
                    match self
                        .handle
                        .block_on(runtime.side_question(&entry.session, question))
                    {
                        Ok((answer, usage)) => json_value_response(200, serde_json::json!({
                            "answer": answer, "usage": json::usage_json(&usage)
                        })),
                        Err(error) => {
                            let status = match error.category() {
                                nxa_core::ErrorCategory::InvalidInput => 400,
                                nxa_core::ErrorCategory::PermissionDenied => 403,
                                nxa_core::ErrorCategory::ResourceLimit
                                | nxa_core::ErrorCategory::UnsupportedCapability => 409,
                                _ => 503,
                            };
                            json_value_response(status, serde_json::json!({ "error": error.message() }))
                        }
                    },
                )
            }),
            #[cfg(unix)]
            Route::HelperPreview { session, run, job } => self.with_session(session, |entry| {
                let (Ok(run), Ok(job)) = (RunId::new(run), RequestId::new(job)) else {
                    return Some(error_response(400, "invalid helper identity"));
                };
                let runtime = entry.runtime.lock().expect("runtime lockable").clone();
                Some(match self.handle.block_on(runtime.exploration_preview(&run, &job)) {
                    Some(preview) => {
                        let mut value = serde_json::json!({
                            "status": preview.status.map_or("running", |status| status.as_str()),
                            "text": preview.text,
                            "truncated": preview.truncated,
                        });
                        if !preview.edits.is_empty() {
                            value["edits"] = exploration::edits_json(&preview.edits);
                        }
                        json_value_response(200, value)
                    },
                    None => error_response(404, "unknown helper"),
                })
            }),
            Route::ListInbox { session } => self.with_session(session, |entry| {
                let mut inbox = entry.inbox.lock().expect("inbox lockable");
                inbox.expire_children(Instant::now());
                inbox.settle_steering(false);
                let last = entry.last_run.lock().expect("last run lockable").clone();
                let active = last.filter(|run| {
                    let runtime = entry.runtime.lock().expect("runtime lockable");
                    let (_, snapshot) =
                        self.handle
                            .block_on(runtime.get_snapshot(GetSnapshotCommand {
                                request: entry.request_id(),
                                run: run.clone(),
                            }));
                    snapshot.is_some_and(|snapshot| {
                        snapshot.lifecycle() == nxa_core::RunLifecycle::Active
                    })
                });
                Some(inbox_list(
                    &inbox,
                    active.as_ref(),
                    entry.pending_handoffs.load(Ordering::Acquire),
                ))
            }),
            #[cfg(all(
                feature = "session-tasks-internal",
                any(target_os = "macos", target_os = "linux")
            ))]
            Route::TaskList { session } => Some(self.list_tasks(session)),
            #[cfg(all(
                feature = "session-tasks-internal",
                any(target_os = "macos", target_os = "linux")
            ))]
            Route::TaskOutput { session, task } => {
                Some(self.task_output(session, task, request))
            }
            #[cfg(all(
                feature = "session-tasks-internal",
                any(target_os = "macos", target_os = "linux")
            ))]
            Route::StopTask { session, task } => Some(self.stop_task(session, task, body)),
            Route::RemoveInbox { session, id } => self.with_session(session, |entry| {
                let decision = entry.inbox.lock().expect("inbox lockable").remove(id);
                let response = inbox_decision_response(None, decision);
                entry.inbox_changed.notify_waiters();
                Some(response)
            }),
            Route::StartInbox { session, id } => {
                self.with_session(session, |entry| Some(self.start_inbox_head(&entry, id)))
            }
            Route::Snapshot { session } => self.with_session(session, |entry| {
                let run = request.query("run").unwrap_or("");
                self.snapshot(&entry, run)
            }),
            Route::Cancel { session, run } => {
                self.with_session(session, |entry| self.cancel(&entry, run))
            }
            Route::Decide {
                session,
                run,
                decision,
            } => self.with_session(session, |entry| self.decide(&entry, run, decision, body)),
            Route::Events { session, run } => match self.session(session) {
                // The stream loop owns the connection on success (`None`)
                // and closes it; a refusal (400/409) must still be framed.
                Some(entry) => {
                    let response = self.stream_events(&entry, run, stream);
                    self.drain_ready_inbox(&entry);
                    response
                }
                None => Some(error_response(404, "unknown session")),
            },
            Route::Config => Some(self.config_summary()),
            Route::UpdateThinking => Some(self.update_thinking(body)),
            Route::AddFavourite => Some(self.add_favourite(body)),
            Route::RemoveFavourite { model } => Some(self.remove_favourite(model)),
            Route::ModelCatalog => Some(self.model_catalog(body)),
            Route::UpsertProvider => Some(self.upsert_provider(body)),
            Route::RemoveProvider { provider } => Some(self.remove_provider(provider)),
            Route::UpsertModel => Some(self.upsert_model(None, body)),
            Route::EditModel { model } => Some(self.upsert_model(Some(model), body)),
            Route::RemoveModel { model } => Some(self.remove_model(model)),
            Route::Projects => Some(json_response(200, self.projects_body())),
            #[cfg(unix)]
            Route::Skills => Some(self.local_skills(None)),
            #[cfg(unix)]
            Route::PreviewSkill => Some(self.local_skills(Some(body))),
            #[cfg(unix)]
            Route::Plugins => Some(self.local_plugins(None)),
            #[cfg(unix)]
            Route::EditPlugins => Some(self.local_plugins(Some(body))),
            #[cfg(any(unix, all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
            Route::BrowseProject { project } => {
                let root = match &self.tools_mode {
                    #[cfg(unix)]
                    _ if self.catalog_root().is_some()
                        && project == DEFAULT_PROJECT_ID =>
                    {
                        self.default_image_root.clone()
                    }
                    #[cfg(unix)]
                    _ if self.catalog_root().is_some() => {
                        let mut catalog = self.projects.lock().expect("projects lockable");
                        if self.reload_projects_locked(&mut catalog).is_err() {
                            return Some(error_response(503, "project catalog is unavailable"));
                        }
                        catalog
                            .find(project)
                            .filter(|entry| entry.available())
                            .map(|entry| entry.path.clone())
                    }
                    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
                    ToolsMode::RealFiles { root } if project == DEFAULT_PROJECT_ID => Some(root.clone()),
                    _ => None,
                };
                let directory = body_str(body, "directory").unwrap_or("");
                let query = body_str(body, "query").unwrap_or("");
                let browse = root
                    .as_deref()
                    .and_then(ProjectImageReader::bind)
                    .and_then(|reader| reader.browse(directory, query));
                Some(match browse {
                    Some(browse) => {
                        let items: Vec<_> = browse
                            .entries
                            .into_iter()
                            .map(|(name, directory)| {
                                serde_json::json!({"name": name, "directory": directory})
                            })
                            .collect();
                        json_value_response(200, serde_json::json!({
                            "items": items,
                            "truncated": browse.truncated,
                        }))
                    }
                    None => {
                        error_response(404, "project directory is unavailable")
                    }
                })
            }
            #[cfg(not(any(unix, all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))))]
            Route::ProjectImage { .. } | Route::BrowseProject { .. } => Some(unavailable_on_windows()),
            #[cfg(not(unix))]
            Route::HelperPreview { .. }
            | Route::Skills
            | Route::PreviewSkill
            | Route::Plugins
            | Route::EditPlugins => Some(unavailable_on_windows()),
            Route::AddProject => Some(self.add_project(body)),
            #[cfg(unix)]
            Route::PickProjectFolder => {
                Some(self.pick_project_folder(crate::project_picker::pick_folder))
            }
            #[cfg(not(unix))]
            Route::PickProjectFolder => Some(unavailable_on_windows()),
            Route::RemoveProject { project } => Some(self.remove_project(project)),
            Route::RemoveProjectAndSessions { project } => {
                Some(self.remove_project_inner(project, true))
            }
            Route::RenameProject { project } => Some(self.rename_project(project, body)),
            Route::NotFound => Some(error_response(404, "unknown route")),
        }
    }

    /// Runs a session-scoped handler or reports the missing session.
    fn with_session(
        &self,
        token: &str,
        handler: impl FnOnce(Arc<Session>) -> Option<Response>,
    ) -> Option<Response> {
        match self.session(token) {
            Some(entry) => handler(entry),
            None => Some(error_response(404, "unknown session")),
        }
    }

    /// Trusted operator action only. Reuse the authenticated task owner,
    /// never an extension-owned runtime or a new command invocation.
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    pub fn transfer_foreground(
        &self,
        session: &str,
        run: &RunId,
        call: &nxa_core::CallId,
    ) -> Result<Value, SessionError> {
        let entry = self
            .task_session(session)
            .map_err(|error| SessionError::new(error.status, "task authority unavailable"))?;
        entry
            .commands
            .as_ref()
            .ok_or(SessionError::new(403, "task authority unavailable"))?
            .transfer_foreground(&entry.session, run, call)
            .map_err(|error| SessionError::new(409, error.as_str()))
    }

    /// Returns the bounded snapshot for a known run of this session.
    fn snapshot(&self, session: &Arc<Session>, run: &str) -> Option<Response> {
        let run = match RunId::new(run) {
            Ok(run) => run,
            Err(_) => return Some(error_response(400, "run id is invalid")),
        };
        let command = GetSnapshotCommand {
            request: session.request_id(),
            run,
        };
        let runtime = session.runtime.lock().expect("runtime lockable");
        let (response, snapshot) = self.handle.block_on(runtime.get_snapshot(command));
        match (response.reply(), snapshot) {
            (CommandReply::Accepted, Some(snapshot)) => {
                let mut reply = crate::json::snapshot_json(&snapshot);
                reply["execution"] = session.execution.clone();
                Some(json_response(200, body_json(reply)))
            }
            (reply, _) => Some(json_response(
                crate::json::reply_status(reply),
                body_json(serde_json::json!({ "reply": crate::json::reply_name(reply) })),
            )),
        }
    }

    /// Cancels the named run of this session.
    fn cancel(&self, session: &Arc<Session>, run: &str) -> Option<Response> {
        let run = match RunId::new(run) {
            Ok(run) => run,
            Err(_) => return Some(error_response(400, "run id is invalid")),
        };
        let command = nxa_core::CancelCommand {
            request: session.request_id(),
            run,
        };
        let runtime = session.runtime.lock().expect("runtime lockable");
        let reply = self.handle.block_on(runtime.cancel(command));
        Some(command_reply(reply))
    }

    /// Applies an approval decision with the exact runtime identity from
    /// the `approval-required` event. Nothing is inferred: the grant and
    /// call must name the live tuple or the runtime refuses them.
    fn decide(
        &self,
        session: &Arc<Session>,
        run: &str,
        decision: Decision,
        body: &Value,
    ) -> Option<Response> {
        let run = match RunId::new(run) {
            Ok(run) => run,
            Err(_) => return Some(error_response(400, "run id is invalid")),
        };
        let approval = match body_str(body, "approval").map(nxa_core::ApprovalId::new) {
            Some(Ok(approval)) => approval,
            _ => {
                return Some(error_response(400, "approval identity is invalid"));
            }
        };
        let call = match body_str(body, "call").map(nxa_core::CallId::new) {
            Some(Ok(call)) => call,
            _ => {
                return Some(error_response(400, "call identity is invalid"));
            }
        };
        let runtime = session.runtime.lock().expect("runtime lockable");
        let reply = match decision {
            Decision::Approve => {
                if body.get("scope").is_some_and(|value| !value.is_string()) {
                    return Some(error_response(400, "approval scope is invalid"));
                }
                let command = ApproveCommand {
                    request: session.request_id(),
                    approval,
                    run,
                    call,
                };
                match body_str(body, "scope") {
                    None | Some("once") => self.handle.block_on(runtime.approve(command)),
                    Some("session-directory") => self
                        .handle
                        .block_on(runtime.approve_session_directory(command)),
                    Some("run-tool") => self.handle.block_on(runtime.approve_run_tool(command)),
                    Some("session-tool") => {
                        self.handle.block_on(runtime.approve_session_tool(command))
                    }
                    _ => {
                        return Some(error_response(400, "approval scope is invalid"));
                    }
                }
            }
            Decision::Deny => {
                let command = DenyCommand {
                    request: session.request_id(),
                    approval,
                    run,
                    call,
                };
                self.handle.block_on(runtime.deny(command))
            }
        };
        Some(command_reply(reply))
    }
}

struct WatcherGuard(Arc<AtomicUsize>);

impl Drop for WatcherGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Releases the session's exclusive SSE attachment on every return and
/// unwind path, including socket write failures. A scoped stream may hand
/// ownership to a background drain that must finish before releasing it.
struct SubscriberGuard<'a> {
    slot: &'a Mutex<bool>,
    clear_on_drop: bool,
}

impl<'a> SubscriberGuard<'a> {
    fn new(slot: &'a Mutex<bool>) -> Self {
        Self {
            slot,
            clear_on_drop: true,
        }
    }

    fn hand_off(&mut self) {
        self.clear_on_drop = false;
    }
}

impl Drop for SubscriberGuard<'_> {
    fn drop(&mut self) {
        if self.clear_on_drop {
            *self.slot.lock().expect("stream flag lockable") = false;
        }
    }
}

/// Data or control origin of a received event (kept only to satisfy the
/// `select!` arms; both sides forward identically).
enum StreamSide {
    Data(nxa_core::RunEvent),
    Control(nxa_core::RunEvent),
}

/// Approve or deny branch of the decision route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Grant the exact live call once.
    Approve,
    /// Refuse the live call without executing it.
    Deny,
}

/// Pure route match over method plus path segments.
#[derive(Debug, PartialEq, Eq)]
enum Route<'a> {
    /// `GET /health`.
    Health,
    /// `POST /desktop-login`: one-use local launcher credential exchange.
    DesktopLogin,
    /// `POST /desktop-login/issue`: authenticated launcher code rotation.
    IssueDesktopLogin,
    /// `GET /sessions`: saved session metadata.
    ListSessions,
    /// `POST /sessions/desktop-selection`: persist the last desktop view.
    SelectDesktopSession,
    /// `POST /sessions`.
    CreateSession,
    /// `POST /sessions/project-import`: import previously unknown bindings.
    ImportSessionProjects,
    /// `POST /sessions/{sid}/restore`: open a saved session.
    RestoreSaved {
        session: &'a str,
    },
    /// `GET /sessions/{sid}/history?after=<seq>&limit=<n>` or `before=latest|<seq>`.
    SavedHistory {
        session: &'a str,
    },
    /// `POST /sessions/{sid}/project-image` with a project-local image path.
    ProjectImage {
        session: &'a str,
    },
    /// `DELETE /sessions/{sid}`.
    DeleteSaved {
        session: &'a str,
    },
    /// `POST /sessions/{sid}/runs`.
    SubmitRun {
        session: &'a str,
    },
    /// `POST /sessions/{sid}/attachments`: stage a bounded batch of text files.
    StageAttachments {
        session: &'a str,
    },
    /// `POST /sessions/{sid}/side-question`.
    SideQuestion {
        session: &'a str,
    },
    /// `GET /sessions/{sid}/runs/{rid}/helpers/{job}`.
    HelperPreview {
        session: &'a str,
        run: &'a str,
        job: &'a str,
    },
    /// `GET /sessions/{sid}/inbox`.
    ListInbox {
        session: &'a str,
    },
    /// `GET /sessions/{sid}/tasks`: live session command snapshots.
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    TaskList {
        session: &'a str,
    },
    /// `GET /sessions/{sid}/tasks/{task_id}/output`.
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    TaskOutput {
        session: &'a str,
        task: &'a str,
    },
    /// `POST /sessions/{sid}/tasks/{task_id}/stop`.
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    StopTask {
        session: &'a str,
        task: &'a str,
    },
    /// `DELETE /sessions/{sid}/inbox/{id}`.
    RemoveInbox {
        session: &'a str,
        id: &'a str,
    },
    /// `POST /sessions/{sid}/inbox/{id}/start`.
    StartInbox {
        session: &'a str,
        id: &'a str,
    },
    /// `GET /sessions/{sid}/snapshot?run=<rid>`.
    Snapshot {
        session: &'a str,
    },
    /// `POST /sessions/{sid}/runs/{rid}/cancel`.
    Cancel {
        session: &'a str,
        run: &'a str,
    },
    /// `POST .../approve` or `/deny` with the exact grant identity.
    Decide {
        session: &'a str,
        run: &'a str,
        decision: Decision,
    },
    /// `GET /sessions/{sid}/runs/{rid}/events`.
    Events {
        session: &'a str,
        run: &'a str,
    },
    /// `GET /config`: the redacted configuration summary.
    Config,
    /// `POST /config/thinking`: update the inherited task-generation default.
    UpdateThinking,
    /// `POST /config/favourites` with `{"id": "<model id>"}`.
    AddFavourite,
    /// `DELETE /config/favourites/{mid}`.
    RemoveFavourite {
        model: &'a str,
    },
    /// `POST /config/providers`: add or replace one provider.
    UpsertProvider,
    ModelCatalog,
    /// `DELETE /config/providers/{provider}`.
    RemoveProvider {
        provider: &'a str,
    },
    /// `POST /config/models`: add or replace one model entry.
    UpsertModel,
    EditModel {
        model: &'a str,
    },
    RemoveModel {
        model: &'a str,
    },
    /// `GET /projects`: startup workspace plus operator projects.
    Projects,
    /// `GET /skills`: list user Skill metadata.
    Skills,
    /// `POST /skills/preview`: read one user Skill by ID.
    PreviewSkill,
    Plugins,
    EditPlugins,
    /// `POST /projects/{id}/files`: list relative names in an admitted project.
    BrowseProject {
        project: &'a str,
    },
    /// `POST /projects`: add one validated project root.
    AddProject,
    /// `POST /projects/pick-folder`: native chooser on the server desktop.
    PickProjectFolder,
    /// `DELETE /projects/{id}`.
    RemoveProject {
        project: &'a str,
    },
    RemoveProjectAndSessions {
        project: &'a str,
    },
    RenameProject {
        project: &'a str,
    },
    /// Anything else.
    NotFound,
}

use nxa_config::presets::{ProviderPreset, available_id, provider_preset};

type SelectedIdentities<'a> = (Option<&'a str>, Option<&'a str>, Option<&'a str>);

/// Serves one request on a loopback socket and returns the raw response.
#[cfg(test)]
pub(crate) fn loopback_exchange(server: &Arc<Server>, request: &str) -> String {
    use std::io::Read;
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let worker_server = Arc::clone(server);
    let worker = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        worker_server.handle_connection(stream);
    });
    let mut client = TcpStream::connect(address).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    client
        .set_write_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    write!(client, "{request} HTTP/1.1\r\nhost: {address}\r\n\r\n").unwrap();
    let mut wire = String::new();
    client.read_to_string(&mut wire).unwrap();
    worker.join().unwrap();
    wire
}

#[cfg(all(test, unix))]
mod tests;
