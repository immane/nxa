//! Interactive `nxa-headless --stdio` mode.
//!
//! This module implements the revision-1 private pipe protocol described in
//! `docs/contracts/06-stdio-protocol.md`. It is deliberately separate from
//! the one-shot composition root: one-shot mode never loads this module's
//! runtime, writes its banner, or changes its exit codes.
//!
//! stdin is read on a dedicated thread. stdout is owned by exactly one writer
//! thread. stderr only receives redacted diagnostics. Requests are decoded
//! from [`nxa_wire`] frames and dispatched to per-session runtimes built from
//! the shared production bootstrap.
//!
//! Test-only hooks, all gated on `--scripted-provider`:
//! - input containing `eof-block` selects a scripted `host_hold` tool that
//!   blocks until runtime cancellation (bounded to ten seconds);
//! - `NXA_STDIO_TEST_HOLD_REQUESTS=<marker path>` holds every dispatched
//!   handler until that marker file exists (bounded to ten seconds).
//!
//! Neither hook changes a production configuration: without the flag the
//! hooks are never registered or consulted.

mod options;

use options::*;
mod framing;
use framing::*;
mod tasks;
use tasks::*;
mod capabilities;
use capabilities::*;
mod session;
use session::*;
mod submission;
use submission::*;
mod forwarding;
use forwarding::*;
mod history;
use history::*;
mod configuration;
use configuration::*;

use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use nxa_bootstrap::session::{
    HelperRegistration, SessionAssembly, SessionBuildError, SessionBuildErrorKind,
    SessionToolsRequest, ToolsMode, prepare_provider, restore_history,
};
use nxa_bootstrap::{
    BootstrapError, LaunchRequest, LoadedConfiguration, ServerToolsMode, open_workspace_history,
};
use nxa_config::{
    ConfigError, EffectiveSettings, ExecutionMode, PermissionMode, ProtocolKind, ProviderProfile,
    ProviderSettings, SettingsProfile, TUI_SESSION_SOURCE_ENV, TUI_SHARED_DEFAULT_PROJECT_ENV,
    TUI_SHARED_PROJECTS_ENV, TUI_SHARED_STORE_ENV, ToolsSettings, UpdateError, UserConfig,
    parse_tool_network,
};
#[cfg(any(test, feature = "testing"))]
use nxa_core::ToolRegistration;
#[cfg(any(test, feature = "testing"))]
use nxa_core::provider::ModelContextItem;
use nxa_core::{
    AgentError, CancelCommand, Command, CommandReply, ContextManagementSettings, ContextWindow,
    ContextWindowDiscovery, ErrorCategory, Limits, ListSessionsCommand, ModelRequest,
    ProviderCapabilities, ProviderContext, ProviderEvent, ProviderPort, RequestId, RetryGuidance,
    RunEvent, RunId, SessionId, SubmitCommand,
};
#[cfg(any(test, feature = "testing"))]
use nxa_core::{
    EffectState, Evidence, ExecutionStatus, FinishReason, M0_REVISION, ToolCall, ToolContext,
    ToolId, ToolOutcome, ToolPort, ToolSpec, TurnFinished, Usage, UsageFinality,
};
#[cfg(any(test, feature = "testing"))]
use nxa_fakes::{FakeProvider, candidate, tool_turn};
use nxa_openai::OpenAiProvider;
use nxa_runtime::transport::{
    EventStreams, ORDERED_EVENT_BUFFER_CAPACITY, OrderedEventConsumer, is_control_payload,
};
use nxa_runtime::{Runtime, SessionStoreHandle};
use nxa_wire::{
    Frame, FrameError, Op, ProtocolRange, WIRE_REVISION, WireError, encode, read_frame, write_frame,
};
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, oneshot};

/// Static usage text for interactive-mode argument failures.
pub const USAGE: &str = "usage: nxa-headless --stdio [--config FILE] [--base-config FILE] [--config-overlay FILE]... [--tools-root DIR] [--strict-tools] [--permission-mode strict|development|unrestricted] [--execution local|container] [--gateway-image REF] [--workload-image REF] [--network enabled|disabled] [--history DIR|--history-default] [--local-reasoning] [--diagnostics-log FILE|--diagnostics-default]";

/// Maximum live sessions advertised by `ready`.
pub const MAX_SESSIONS: usize = 8;
/// Maximum unanswered requests advertised by `ready`.
pub const MAX_PENDING_REQUESTS: usize = 64;
/// Default handshake deadline.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
/// Default blocked-stdout-write deadline.
pub const STALL_TIMEOUT: Duration = Duration::from_secs(30);
/// Bounded post-EOF wait for terminal events.
pub const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// Test-only bound for the `NXA_STDIO_TEST_HOLD_REQUESTS` release wait.
#[cfg(any(test, feature = "testing"))]
const TEST_HOLD_TIMEOUT: Duration = Duration::from_secs(10);
/// Test-only bound for the `eof-block` scripted tool's cancellation wait.
#[cfg(any(test, feature = "testing"))]
const TEST_TOOL_BLOCK_TIMEOUT: Duration = Duration::from_secs(10);

const INBOUND_CAPACITY: usize = 16;
const CONTROL_CAPACITY: usize = 64;
const DATA_CAPACITY: usize = 64;
/// Static diagnostic for a session created without a model. It matches the
/// in-process TUI's message so both transports fail the same way.
const NO_MODEL_MESSAGE: &str = "no model configured: add a model";
/// Capability advertised by internal task-view builds on macOS and Linux.
#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
const TASK_VIEWS_CAPABILITY: &str = "task-views-v1";
/// Static diagnostic and code for task views the child cannot negotiate.
const TASK_VIEWS_UNAVAILABLE_CODE: &str = "task-views-unavailable";
const TASK_VIEWS_UNAVAILABLE_MESSAGE: &str = "task views are unavailable";

const UNRESTRICTED_WARNING: &str = "SECURITY WARNING: unrestricted native execution bypasses sandbox isolation and can access the operator's files and inherited environment.";

/// Parsed `--stdio` options.
#[derive(Debug, Default)]
struct Options {
    config: Option<String>,
    base_config: Option<PathBuf>,
    config_overlays: Vec<PathBuf>,
    tools_root: Option<PathBuf>,
    strict_tools: bool,
    permission_mode: Option<PermissionMode>,
    execution: Option<ExecutionMode>,
    /// Effective image references after startup resolution; each is an
    /// immutable local `sha256:` image ID.
    gateway_image: Option<String>,
    workload_image: Option<String>,
    network_access: Option<bool>,
    history: Option<PathBuf>,
    history_default: bool,
    history_legacy_present: Option<bool>,
    local_reasoning: bool,
    diagnostics_log: Option<PathBuf>,
    diagnostics_default: bool,
    #[cfg(any(test, feature = "testing"))]
    scripted_provider: bool,
}

/// Runs interactive mode and returns the process exit code.
#[must_use]
pub fn run(args: &[String]) -> i32 {
    run_impl(
        args,
        #[cfg(any(test, feature = "testing"))]
        false,
    )
}

#[cfg(any(test, feature = "testing"))]
pub(crate) fn run_with_options(args: &[String], fixtures: bool) -> i32 {
    run_impl(args, fixtures)
}

fn run_impl(args: &[String], #[cfg(any(test, feature = "testing"))] fixtures: bool) -> i32 {
    let mut options = match parse_args(
        args,
        #[cfg(any(test, feature = "testing"))]
        fixtures,
    ) {
        Ok(options) => options,
        Err(()) => {
            write_stderr_line(USAGE);
            return 2;
        }
    };
    if let Err(failure) = validate_container_cli_selection(&options) {
        return startup_failure_exit(failure);
    }
    let history_requested = options.history.is_some() || options.history_default;
    if options.diagnostics_default {
        options.diagnostics_log = nxa_session::diagnostics::DiagnosticLog::default_file_path();
    }
    #[cfg(unix)]
    if let Some(canonical) = canonical_tools_root_path(options.tools_root.as_deref()) {
        options.tools_root = Some(canonical);
    }
    let hello_timeout = env_timeout("NXA_STDIO_HELLO_TIMEOUT_MS", HELLO_TIMEOUT);
    let stall_timeout = env_timeout("NXA_STDIO_STALL_TIMEOUT_MS", STALL_TIMEOUT);

    let loaded = match load_configuration(&options) {
        Ok(loaded) => loaded,
        Err(error) => {
            let (detail, message) = match &error {
                BootstrapError::PermissionMode(message) => {
                    ((*message).to_owned(), (*message).to_owned())
                }
                other => (format!("{other:?}"), "startup failed".to_owned()),
            };
            write_stderr_line(&format!("nxa-headless: startup failed: {detail}"));
            write_direct(&Frame::ProtocolError {
                code: "startup-failed".to_owned(),
                message: Some(message),
                supported: None,
            });
            return 1;
        }
    };
    options.execution = Some(effective_execution(loaded.settings(), options.execution));
    options.strict_tools = effective_strict_tools(loaded.settings(), options.strict_tools);
    if options.execution == Some(ExecutionMode::Container) {
        // Match TUI startup defaults: configured images are used only when
        // container execution was actually resolved and CLI flags are absent.
        if options.gateway_image.is_none() {
            options.gateway_image = loaded.config().gateway_image().map(str::to_owned);
        }
        if options.workload_image.is_none() {
            options.workload_image = loaded.config().workload_image().map(str::to_owned);
        }
    }
    if let Err(failure) = validate_container_selection(&options) {
        return startup_failure_exit(failure);
    }
    if let Err(failure) = resolve_container_images(&mut options) {
        return startup_failure_exit(failure);
    }
    let execution = options.execution.unwrap_or(ExecutionMode::Local);
    let effective_mode = effective_permission_mode(
        loaded.settings(),
        options.strict_tools,
        execution,
        options.tools_root.as_deref(),
    );
    report_permission_mode(loaded.settings(), execution, effective_mode);

    let (diagnostics, diagnostics_failed) = match options.diagnostics_log.as_deref() {
        None => (None, false),
        Some(path) => match nxa_session::diagnostics::DiagnosticLog::open_file(path) {
            Ok(log) => (Some(log), false),
            Err(_) => {
                write_stderr_line("nxa-headless: diagnostics log unavailable");
                (None, true)
            }
        },
    };

    let source = match tui_history_source(history_requested, options.tools_root.as_deref()) {
        Ok(source) => source,
        Err(message) => {
            write_stderr_line(&format!("nxa-headless: {message}"));
            write_direct(&Frame::ProtocolError {
                code: "startup-failed".to_owned(),
                message: Some(message.to_owned()),
                supported: None,
            });
            return 1;
        }
    };
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    let interactive = match tui_workspace_onboarding_requested() {
        Ok(requested) => requested,
        Err(message) => {
            write_stderr_line(&format!("nxa-headless: {message}"));
            write_direct(&Frame::ProtocolError {
                code: "startup-failed".to_owned(),
                message: Some(message.to_owned()),
                supported: None,
            });
            return 1;
        }
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let interactive = false;
    let (history, workspace_added) = if history_requested {
        match open_workspace_history(
            options.history.as_deref(),
            source,
            interactive,
            options.tools_root.as_deref(),
        ) {
            Ok(opened) => {
                options.history = Some(opened.local_directory);
                options.history_legacy_present = Some(opened.legacy_present);
                (Some(opened.handle), opened.added)
            }
            Err(error) => {
                let message = error.to_string();
                write_stderr_line(&format!("nxa-headless: history store failed: {message}"));
                write_direct(&Frame::ProtocolError {
                    code: "startup-failed".to_owned(),
                    message: Some(message),
                    supported: None,
                });
                return 1;
            }
        }
    } else {
        (None, false)
    };

    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            write_stderr_line(&format!("nxa-headless: runtime failed: {error}"));
            write_direct(&Frame::ProtocolError {
                code: "startup-failed".to_owned(),
                message: Some("startup failed".to_owned()),
                supported: None,
            });
            return 1;
        }
    };
    if workspace_added {
        // Stderr is the diagnostic stream; stdout stays protocol-only.
        write_stderr_line(nxa_config::TUI_WORKSPACE_ADDED_MARKER);
    }

    let shared = Arc::new(Shared::new(
        loaded,
        &options,
        history,
        diagnostics,
        diagnostics_failed,
    ));
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    let load_project_config = shared.config_path.is_none();
    #[cfg(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc",
        any(test, feature = "testing")
    ))]
    let load_project_config = load_project_config && !shared.scripted_provider;
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    if load_project_config && let Some(root) = &shared.tools_root {
        match nxa_config::WindowsConfigStore::open_for_project(root).and_then(|store| store.load())
        {
            Ok(Some(config)) => {
                shared.config.lock().expect("configuration lockable").config = config
            }
            Ok(None) => {}
            Err(_) => {
                write_stderr_line("nxa-headless: private Windows configuration unavailable");
                return 1;
            }
        }
    }
    let (inbound_tx, mut inbound_rx) = mpsc::channel::<Inbound>(INBOUND_CAPACITY);
    spawn_reader(inbound_tx);

    match runtime.block_on(handshake(
        &mut inbound_rx,
        hello_timeout,
        shared.history.is_some(),
        shared.workspace_root.clone(),
        shared.execution,
        shared.permission_mode,
    )) {
        Handshake::Ready => {}
        Handshake::Exit(code) => return code,
    }

    let (control_tx, control_rx) = mpsc::channel::<WriterMsg>(CONTROL_CAPACITY);
    let (data_tx, data_rx) = mpsc::channel::<WriterMsg>(DATA_CAPACITY);
    shared.capture_forwarder_channels(data_tx.clone());
    let (status_tx, status_rx) = mpsc::unbounded_channel::<WriterStatus>();
    let writing = Arc::new(Mutex::new(None::<Instant>));
    let writer = spawn_writer(control_rx, data_rx, status_tx.clone(), Arc::clone(&writing));
    let _watchdog = spawn_stall_watchdog(
        Arc::clone(&shared),
        Arc::clone(&writing),
        stall_timeout,
        runtime.handle().clone(),
    );

    let context = Context {
        shared,
        control: control_tx,
        pending: Arc::new(PendingState::new()),
    };
    let code = runtime.block_on(supervise(context, &mut inbound_rx, status_rx));
    drop(status_tx);
    let _ = writer.join();
    code
}

fn parse_args(
    args: &[String],
    #[cfg(any(test, feature = "testing"))] fixtures: bool,
) -> Result<Options, ()> {
    let mut options = Options::default();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--config" => {
                if options.config.is_some() {
                    return Err(());
                }
                options.config = Some(next_value(args, &mut index)?);
            }
            "--base-config" => {
                if options.base_config.is_some() {
                    return Err(());
                }
                options.base_config = Some(PathBuf::from(next_value(args, &mut index)?));
            }
            "--config-overlay" => {
                options
                    .config_overlays
                    .push(PathBuf::from(next_value(args, &mut index)?));
            }
            "--tools-root" => {
                if options.tools_root.is_some() {
                    return Err(());
                }
                options.tools_root = Some(PathBuf::from(next_value(args, &mut index)?));
            }
            "--strict-tools" => {
                if options.strict_tools {
                    return Err(());
                }
                options.strict_tools = true;
                index += 1;
            }
            "--permission-mode" => {
                if options.permission_mode.is_some() {
                    return Err(());
                }
                let value = next_value(args, &mut index)?;
                options.permission_mode = Some(PermissionMode::parse(&value).ok_or(())?);
            }
            "--execution" => {
                if options.execution.is_some() {
                    return Err(());
                }
                options.execution = Some(match next_value(args, &mut index)?.as_str() {
                    "local" => ExecutionMode::Local,
                    "container" => ExecutionMode::Container,
                    _ => return Err(()),
                });
            }
            "--gateway-image" => {
                if options.gateway_image.is_some() {
                    return Err(());
                }
                options.gateway_image = Some(next_value(args, &mut index)?);
            }
            "--workload-image" => {
                if options.workload_image.is_some() {
                    return Err(());
                }
                options.workload_image = Some(next_value(args, &mut index)?);
            }
            "--network" => {
                if options.network_access.is_some() {
                    return Err(());
                }
                let value = next_value(args, &mut index)?;
                options.network_access = Some(parse_tool_network(&value).ok_or(())?);
            }
            "--history" => {
                if options.history.is_some() || options.history_default {
                    return Err(());
                }
                options.history = Some(PathBuf::from(next_value(args, &mut index)?));
            }
            "--history-default" => {
                if options.history_default || options.history.is_some() {
                    return Err(());
                }
                options.history_default = true;
                index += 1;
            }
            "--local-reasoning" => {
                if options.local_reasoning {
                    return Err(());
                }
                options.local_reasoning = true;
                index += 1;
            }
            "--diagnostics-log" => {
                if options.diagnostics_log.is_some() {
                    return Err(());
                }
                options.diagnostics_log = Some(PathBuf::from(next_value(args, &mut index)?));
            }
            "--diagnostics-default" => {
                if options.diagnostics_default {
                    return Err(());
                }
                options.diagnostics_default = true;
                index += 1;
            }
            #[cfg(any(test, feature = "testing"))]
            "--scripted-provider" if fixtures => {
                if options.scripted_provider {
                    return Err(());
                }
                options.scripted_provider = true;
                index += 1;
            }
            _ => return Err(()),
        }
    }
    Ok(options)
}

/// Static startup diagnostics shared with the in-process TUI launch rules.
const CONTAINER_WORKSPACE_REQUIRED: &str =
    "container execution requires an available workspace directory";
const CONTAINER_STRICT_REFUSED: &str = "container execution cannot be combined with --strict-tools";
const CONTAINER_PERMISSION_MODE_REFUSED: &str =
    "container execution cannot be combined with --permission-mode";
const CONTAINER_IMAGES_REQUIRED: &str = "container execution requires gateway and workload images; configure them in user config or pass --gateway-image and --container-image";
const CONTAINER_IMAGES_LOCAL_ONLY: &str = "container images require --execution container";
#[cfg(all(unix, feature = "container"))]
const CONTAINER_RESOLUTION_FAILED: &str = "container image resolution failed";

const CONTAINER_FEATURE_DISABLED: &str = "container execution is not enabled in this build; rebuild nxa-headless with --features container";

struct StartupFailure {
    message: &'static str,
    detail: Option<String>,
}

enum Inbound {
    Frame(Map<String, Value>),
    Eof,
    Broken(FrameError),
}

enum Handshake {
    Ready,
    Exit(i32),
}

struct Shared {
    config: Mutex<ConfigState>,
    config_path: Option<PathBuf>,
    provider_settings: ProviderSettings,
    limits: Limits,
    tools_settings: ToolsSettings,
    /// Process-local coordination shared by every local development session.
    #[cfg(unix)]
    mutation_ownership: nxa_tools::MutationOwnership,
    /// Additional configured model IDs allowed for background Helpers.
    exploration_models: Vec<String>,
    tools_root: Option<PathBuf>,
    /// Canonical tools root advertised by `ready`, or `None`.
    workspace_root: Option<String>,
    strict_tools: bool,
    permission_mode: Option<PermissionMode>,
    execution: ExecutionMode,
    /// Resolved immutable gateway image when execution is container.
    gateway_image: Option<String>,
    /// Resolved immutable workload image when execution is container.
    workload_image: Option<String>,
    #[cfg(any(test, feature = "testing"))]
    scripted_provider: bool,
    /// Trusted local presentation: publish reasoning deltas on session streams.
    local_reasoning: bool,
    /// Shared runtime metadata sink, or `None` when not requested.
    diagnostics: Option<nxa_session::diagnostics::DiagnosticLog>,
    /// True when the requested sink could not be opened; reported by status.
    diagnostics_failed: bool,
    history: Option<SessionStoreHandle>,
    /// Local legacy marker status, independent of a selected shared source.
    history_legacy_present: bool,
    /// Test-only release marker, active only with `--scripted-provider`.
    #[cfg(any(test, feature = "testing"))]
    test_hold_requests: Option<PathBuf>,
    sessions: Mutex<HashMap<SessionId, Arc<SessionEntry>>>,
    pending_creates: Mutex<usize>,
    next_request: AtomicU64,
    /// Revokes task admission and rejects new task sessions once teardown
    /// starts. Shared with each task owner's authorization closure.
    shutting_down: Arc<AtomicBool>,
    active: Arc<ActiveState>,
    forwarder_data: OnceLock<mpsc::Sender<WriterMsg>>,
}

/// The loaded document and the revision the child reports for it. One lock
/// guards both so a configuration write and a submit's model resolution never
/// observe a torn document.
struct ConfigState {
    config: UserConfig,
    revision: u64,
}

struct SessionEntry {
    runtime: Runtime,
    last_run: Mutex<Option<RunId>>,
    model: Option<String>,
    /// Per-run live provider for a session created with a model. `None` for
    /// test-fixture or no-model sessions, which keep their existing provider.
    live_provider: Option<Arc<LiveRunProvider>>,
    /// Serializes model preparation, submission and close so one accepted run
    /// owns exactly one prepared binding and no closed entry can admit work.
    submit_lock: Arc<tokio::sync::Mutex<()>>,
    /// Non-cloneable command lease for an explicitly negotiated task session.
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    commands: Option<nxa_tools::SessionTasks>,
}

/// Admission slot reserved before blocking session assembly. Dropping the
/// guard releases the slot on every failure path without changing lock order.
struct SessionReservation {
    shared: Arc<Shared>,
    committed: bool,
}

impl SessionReservation {}

impl Drop for SessionReservation {
    fn drop(&mut self) {
        if !self.committed {
            let mut pending = self
                .shared
                .pending_creates
                .lock()
                .expect("sessions lockable");
            *pending -= 1;
        }
    }
}

impl Shared {}

#[derive(Default)]
struct ActiveInner {
    // At most eight sessions. Lookup by either ID already requires a scan.
    active: Vec<(SessionId, RunId)>,
    /// One pending registration per session (`submit_lock` serializes them):
    /// `None` while admission runs, `Some(run)` if its terminal came first.
    pending: Vec<(SessionId, Option<RunId>)>,
}

impl ActiveInner {}

struct ActiveState {
    inner: Mutex<ActiveInner>,
    notify: tokio::sync::Notify,
}

impl ActiveState {}

struct PendingState {
    ids: Mutex<HashSet<String>>,
    notify: tokio::sync::Notify,
}

impl PendingState {}

struct Context {
    shared: Arc<Shared>,
    control: mpsc::Sender<WriterMsg>,
    pending: Arc<PendingState>,
}

enum WriterMsg {
    Frame(Value),
    Barrier(oneshot::Sender<()>),
    Stop,
}

enum WriterStatus {
    WriteError(io::Error),
    Stopped,
}

/// Lists the child's bounded local Skill catalog. This is the same catalog
/// the in-process TUI builds from its configuration path; it never starts a
/// run or touches the runtime.
#[cfg(unix)]
fn skills_list(shared: &Arc<Shared>, id: &str) -> Value {
    use nxa_tools::skills::SkillCatalog;

    let catalog = SkillCatalog::for_user_config(shared.config_path.as_deref());
    let list = match catalog.entries() {
        Ok(entries) => nxa_wire::SkillList {
            entries: entries
                .into_iter()
                .map(|entry| nxa_wire::SkillListEntry {
                    id: entry.id,
                    description: entry.description,
                })
                .collect(),
        },
        Err(_) => return skills_unavailable(id),
    };
    reply(
        id,
        CommandReply::Accepted,
        None,
        Some(nxa_wire::encode_skill_list(&list)),
    )
}

#[cfg(not(unix))]
fn skills_list(_shared: &Arc<Shared>, id: &str) -> Value {
    skills_unavailable(id)
}

/// Previews one Skill from the child's enabled sources with the same body
/// bound and error split as the in-process TUI.
#[cfg(unix)]
fn skills_preview(shared: &Arc<Shared>, id: &str, skill: &str) -> Value {
    use nxa_tools::skills::{SkillCatalog, SkillPreviewError};

    let catalog = SkillCatalog::for_user_config(shared.config_path.as_deref());
    match catalog.preview(skill) {
        Ok(preview) => {
            let preview = nxa_wire::SkillPreview {
                title: preview.title,
                text: preview.text,
                truncated: preview.truncated,
            };
            reply(
                id,
                CommandReply::Accepted,
                None,
                Some(nxa_wire::encode_skill_preview(&preview)),
            )
        }
        Err(SkillPreviewError::InvalidId) => rejected(
            id,
            ErrorCategory::InvalidInput,
            "invalid-skill",
            "skill identity is invalid",
        ),
        Err(SkillPreviewError::Unavailable) => reply(
            id,
            CommandReply::StaleOrUnknownTarget,
            Some(static_error(
                ErrorCategory::InvalidInput,
                "unknown-skill",
                "skill is unavailable",
                RetryGuidance::DoNotRetry,
            )),
            None,
        ),
    }
}

#[cfg(not(unix))]
fn skills_preview(_shared: &Arc<Shared>, id: &str, _skill: &str) -> Value {
    reply(
        id,
        CommandReply::StaleOrUnknownTarget,
        Some(static_error(
            ErrorCategory::InvalidInput,
            "unknown-skill",
            "skill is unavailable",
            RetryGuidance::DoNotRetry,
        )),
        None,
    )
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
async fn create_task_session(
    shared: &Arc<Shared>,
    id: &str,
    model: Option<String>,
    project_root: Option<String>,
    helpers: bool,
) -> Value {
    if !task_views_eligible(shared) || shared.shutting_down.load(Ordering::Acquire) {
        return task_views_unavailable(id);
    }
    create_session_with(shared, id, model, project_root, helpers, true).await
}

#[cfg(not(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
)))]
async fn create_task_session(
    _shared: &Arc<Shared>,
    id: &str,
    _model: Option<String>,
    _project_root: Option<String>,
    _helpers: bool,
) -> Value {
    task_views_unavailable(id)
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
const MAX_TASK_ID_BYTES: usize = 128;

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
async fn task_inspect(
    shared: &Arc<Shared>,
    id: &str,
    session: &SessionId,
    action: &str,
    task_id: Option<&str>,
    stream: Option<&str>,
    offset: u64,
) -> Value {
    if let Err(message) = validate_task_request(action, task_id, stream, offset) {
        return task_request_invalid(id, message);
    }
    if shared.shutting_down.load(Ordering::Acquire) {
        return task_views_unavailable(id);
    }
    let Some((entry, _lock)) = lock_session_entry(shared, session).await else {
        return stale_reply(id, "session is unknown");
    };
    let Some(owner) = entry.commands.as_ref() else {
        return task_views_unavailable(id);
    };
    if !owner.authorized() {
        return task_views_unavailable(id);
    }
    match owner.inspect(action, task_id, stream, offset) {
        Ok(value) => reply(id, CommandReply::Accepted, None, Some(value)),
        Err(message) => task_inspect_error(id, message),
    }
}

#[cfg(not(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
)))]
async fn task_inspect(
    _shared: &Arc<Shared>,
    id: &str,
    _session: &SessionId,
    _action: &str,
    _task_id: Option<&str>,
    _stream: Option<&str>,
    _offset: u64,
) -> Value {
    task_views_unavailable(id)
}

// The forwarder channel is captured when the writer starts; these helpers
// keep `create_session` free of transport plumbing details.
impl Shared {}

struct CreatePlan {
    session: SessionId,
    task_views: bool,
    shutting_down: Arc<AtomicBool>,
    tools_settings: ToolsSettings,
    #[cfg(unix)]
    mutation_ownership: nxa_tools::MutationOwnership,
    limits: Limits,
    history: Option<SessionStoreHandle>,
    exploration_models: Vec<String>,
    tools_root: Option<PathBuf>,
    strict_tools: bool,
    permission_mode: Option<PermissionMode>,
    execution: ExecutionMode,
    /// Only read when the `container` feature is enabled.
    #[allow(dead_code)]
    gateway_image: Option<String>,
    /// Only read when the `container` feature is enabled.
    #[allow(dead_code)]
    workload_image: Option<String>,
    #[cfg(any(test, feature = "testing"))]
    scripted_provider: bool,
    /// A live provider can be wired without a default model for a restored session.
    live_provider: bool,
    project_root: Option<String>,
    helpers: bool,
}

struct BuiltSession {
    runtime: Runtime,
    streams: EventStreams,
    live: Option<Arc<LiveRunProvider>>,
    writable: bool,
    helpers: bool,
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    commands: Option<nxa_tools::SessionTasks>,
    #[cfg(all(test, unix))]
    tools: Vec<ToolRegistration>,
}

/// Typed session-assembly failure for this transport.
struct CreateFailure {
    category: ErrorCategory,
    message: &'static str,
}

impl CreateFailure {}

impl From<SessionBuildError> for CreateFailure {
    fn from(error: SessionBuildError) -> Self {
        if let Some(detail) = error.detail() {
            write_stderr_line(&format!(
                "nxa-headless: container environment preparation failed: {detail}"
            ));
        }
        Self {
            category: match error.kind() {
                SessionBuildErrorKind::InvalidRequest | SessionBuildErrorKind::Conflict => {
                    ErrorCategory::InvalidInput
                }
                SessionBuildErrorKind::Unavailable => ErrorCategory::Unavailable,
                SessionBuildErrorKind::CredentialUnavailable => ErrorCategory::Authentication,
                SessionBuildErrorKind::UnsupportedCapability => {
                    ErrorCategory::UnsupportedCapability
                }
                SessionBuildErrorKind::Internal => ErrorCategory::Internal,
            },
            message: error.message(),
        }
    }
}

/// Frozen parent model binding for one accepted run.
#[derive(Clone)]
struct ParentSelection {
    config: UserConfig,
    config_path: Option<PathBuf>,
    provider_settings: ProviderSettings,
    active_model: String,
}

/// A model resolved and admitted for one run. Discovery still runs only when
/// the runtime asks for it, and only on a cache miss for its provider/model/
/// endpoint.
struct PreparedRun {
    adapter: Arc<OpenAiProvider>,
    settings: ContextManagementSettings,
    discovery: Option<DiscoveryPlan>,
    protocol: ProtocolKind,
    parent: ParentSelection,
}

struct DiscoveryPlan {
    cache_key: String,
    profile: ProviderProfile,
    model_name: String,
    provider_settings: ProviderSettings,
}

/// One session's per-run live provider. A prepared binding belongs to exactly
/// one accepted run; a rejected or busy submit leaves it absent.
struct LiveRunProvider {
    capabilities: ProviderCapabilities,
    state: Mutex<LiveRunState>,
    discovered_context: Arc<Mutex<HashMap<String, ContextWindow>>>,
    protocol: AtomicU8,
    /// Shared `server.exploration_models` allowlist for this child.
    allowed_models: Vec<String>,
}

#[derive(Default)]
struct LiveRunState {
    pending: Option<PreparedRun>,
    pending_run: Option<RunId>,
    active: HashMap<RunId, Arc<OpenAiProvider>>,
    /// Parent model binding for each accepted run, retained for Helpers.
    parents: HashMap<RunId, ParentSelection>,
}

impl LiveRunProvider {}

impl nxa_bootstrap::delegation::ChildModels for LiveRunProvider {
    fn child_provider(
        &self,
        parent: &RunId,
        requested: Option<&str>,
        thinking: &str,
    ) -> Result<Arc<dyn ProviderPort + Send + Sync>, &'static str> {
        let selection = self
            .state
            .lock()
            .expect("live provider lockable")
            .parents
            .get(parent)
            .cloned()
            .ok_or("delegation parent model is unavailable")?;
        nxa_bootstrap::delegation::resolve_child_provider(
            &selection.config,
            selection.config_path.as_deref(),
            &selection.provider_settings,
            Some(&selection.active_model),
            &self.allowed_models,
            requested,
            thinking,
        )
    }
}

fn protocol_code(protocol: ProtocolKind) -> u8 {
    match protocol {
        ProtocolKind::ChatCompletions => 0,
        ProtocolKind::OpenAiResponses => 1,
        ProtocolKind::AnthropicMessages => 2,
    }
}

fn protocol_identity(code: u8) -> &'static str {
    match code {
        1 => "openai-responses-v1",
        2 => "anthropic-messages-v1",
        _ => "openai-chat-completions-v1",
    }
}

impl ProviderPort for LiveRunProvider {
    fn can_reduce_reasoning(&self, run: &RunId) -> bool {
        self.state
            .lock()
            .expect("live provider lockable")
            .active
            .get(run)
            .is_some_and(|adapter| adapter.can_reduce_reasoning(run))
    }

    fn capabilities(&self) -> ProviderCapabilities {
        self.capabilities.clone()
    }

    fn adapter_identity(&self) -> &str {
        protocol_identity(self.protocol.load(Ordering::SeqCst))
    }

    fn context_management(&self) -> ContextManagementSettings {
        self.context_management_for_run().0
    }

    fn context_management_for_run(
        &self,
    ) -> (ContextManagementSettings, Option<ContextWindowDiscovery>) {
        let pending = {
            let state = self.state.lock().expect("live provider lockable");
            state.pending.as_ref().map(|prepared| {
                (
                    prepared.settings,
                    prepared.discovery.as_ref().map(|plan| {
                        (
                            plan.cache_key.clone(),
                            plan.profile.clone(),
                            plan.model_name.clone(),
                            plan.provider_settings.clone(),
                        )
                    }),
                )
            })
        };
        let Some((mut settings, plan)) = pending else {
            return (ContextManagementSettings::default(), None);
        };
        if settings.window.is_some() {
            return (settings, None);
        }
        let Some((cache_key, profile, model_name, provider_settings)) = plan else {
            return (settings, None);
        };
        if let Some(window) = self
            .discovered_context
            .lock()
            .expect("discovered context lockable")
            .get(&cache_key)
            .copied()
        {
            settings.window = Some(window);
            return (settings, None);
        }
        let Ok(adapter) = OpenAiProvider::from_profile(&profile, &model_name)
            .and_then(|adapter| adapter.with_operational_settings(&provider_settings))
        else {
            return (settings, None);
        };
        let adapter = adapter.with_context_management(settings);
        if !adapter.supports_context_discovery() {
            return (settings, None);
        }
        let cache = Arc::clone(&self.discovered_context);
        let discover = Box::new(move || {
            let window = adapter
                .discover_context_management()
                .context_management()
                .window;
            if let Some(window) = window {
                cache
                    .lock()
                    .expect("discovered context lockable")
                    .insert(cache_key, window);
            }
            window
        });
        (settings, Some(discover))
    }

    fn stream(&self, request: &ModelRequest, context: &ProviderContext) -> Vec<ProviderEvent> {
        self.run_turn(request, context, None, false)
    }

    fn supports_incremental_streaming(&self) -> bool {
        true
    }

    fn stream_with_sink(
        &self,
        request: &ModelRequest,
        context: &ProviderContext,
        sink: &(dyn Fn(ProviderEvent) + Send + Sync),
    ) -> Vec<ProviderEvent> {
        self.run_turn(request, context, Some(sink), false)
    }

    fn stream_summary(
        &self,
        request: &ModelRequest,
        context: &ProviderContext,
    ) -> Vec<ProviderEvent> {
        self.run_turn(request, context, None, true)
    }

    fn stream_summary_with_sink(
        &self,
        request: &ModelRequest,
        context: &ProviderContext,
        sink: &(dyn Fn(ProviderEvent) + Send + Sync),
    ) -> Vec<ProviderEvent> {
        self.run_turn(request, context, Some(sink), true)
    }

    fn supports_incremental_summary_streaming(&self) -> bool {
        true
    }

    fn summary_max_output_tokens_for_run(&self, run: &RunId) -> Option<u32> {
        let state = self.state.lock().expect("live provider lockable");
        if let Some(adapter) = state.active.get(run) {
            return adapter.summary_max_output_tokens();
        }
        state
            .pending
            .as_ref()
            .and_then(|prepared| prepared.adapter.summary_max_output_tokens())
    }

    fn summary_context_management_for_run(&self, run: &RunId) -> Option<ContextManagementSettings> {
        let state = self.state.lock().expect("live provider lockable");
        if let Some(adapter) = state.active.get(run) {
            return adapter.summary_context_management();
        }
        state
            .pending
            .as_ref()
            .and_then(|prepared| prepared.adapter.summary_context_management())
    }

    fn reasoning_replay_policy(&self) -> nxa_core::ReasoningReplayPolicy {
        let state = self.state.lock().expect("live provider lockable");
        if let Some(prepared) = state.pending.as_ref() {
            return prepared.adapter.reasoning_replay_policy();
        }
        if let Some(adapter) = state.active.values().next() {
            return adapter.reasoning_replay_policy();
        }
        nxa_core::ReasoningReplayPolicy::Required
    }
}

impl CreatePlan {}

fn create_failure(id: &str, error: CreateFailure) -> Value {
    rejected(id, error.category, "session-create-failed", error.message)
}

/// Locks the session entry shared by close and submit, then verifies the
/// session map still points at that exact entry so a removed or replaced
/// session can never admit or close work.
async fn lock_session_entry(
    shared: &Arc<Shared>,
    session: &SessionId,
) -> Option<(Arc<SessionEntry>, tokio::sync::OwnedMutexGuard<()>)> {
    let entry = shared
        .sessions
        .lock()
        .expect("sessions lockable")
        .get(session)
        .cloned()?;
    let guard = Arc::clone(&entry.submit_lock).lock_owned().await;
    let current = shared
        .sessions
        .lock()
        .expect("sessions lockable")
        .get(session)
        .cloned();
    current
        .is_some_and(|current| Arc::ptr_eq(&current, &entry))
        .then_some((entry, guard))
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
fn close_entry_tasks(entry: Arc<SessionEntry>) {
    let Some(owner) = entry.commands.as_ref() else {
        return;
    };
    owner.request_close();
    while !owner.close() {
        thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
fn request_close_task_owners(shared: &Shared) {
    let entries: Vec<_> = shared
        .sessions
        .lock()
        .expect("sessions lockable")
        .values()
        .cloned()
        .collect();
    for entry in entries {
        if let Some(owner) = &entry.commands {
            owner.request_close();
        }
    }
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
fn close_task_owners(shared: &Shared) {
    let entries: Vec<_> = shared
        .sessions
        .lock()
        .expect("sessions lockable")
        .values()
        .cloned()
        .collect();
    for entry in &entries {
        if let Some(owner) = &entry.commands {
            owner.request_close();
        }
    }
    for entry in &entries {
        if let Some(owner) = &entry.commands {
            while !owner.close() {
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

async fn close_session(shared: &Arc<Shared>, id: &str, session: &SessionId) -> Value {
    let Some((entry, _lock)) = lock_session_entry(shared, session).await else {
        return stale_reply(id, "session is unknown");
    };
    if shared.active.has_session(session) {
        return rejected(
            id,
            ErrorCategory::InvalidInput,
            "run-active",
            "session has an active run",
        );
    }
    // A successful parent may leave explicit-only children running. No
    // future await can reach them after close. Workers retain their own
    // leases until they actually drain.
    entry.runtime.stop_explorations();
    // Stop and wait for owned command process groups before dropping the
    // session, so closing a session never orphans its background commands.
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    if entry.commands.is_some() {
        let closing = Arc::clone(&entry);
        let _ = tokio::task::spawn_blocking(move || close_entry_tasks(closing)).await;
    }
    let removed = shared
        .sessions
        .lock()
        .expect("sessions lockable")
        .remove(session);
    if removed.is_none() {
        return stale_reply(id, "session is unknown");
    }
    reply(id, CommandReply::Accepted, None, None)
}

#[cfg(unix)]
fn load_skill(shared: &Shared, skill: &str) -> Result<String, &'static str> {
    use nxa_tools::skills::{SkillCatalog, SkillId};
    let id = SkillId::parse(skill).map_err(|_| "selected skill identity is invalid")?;
    SkillCatalog::for_user_config(shared.config_path.as_deref())
        .load(&id)
        .map_err(|_| "selected skill is unavailable")
}

#[cfg(not(unix))]
fn load_skill(_shared: &Shared, _skill: &str) -> Result<String, &'static str> {
    Err("selected skill is unavailable on this platform")
}

enum ApprovalKind {
    Approve,
    ApproveDirectory,
}

/// Failure classes for a configuration mutation. `UnknownModel` leaves the
/// document unchanged; `SaveFailed` keeps the validated in-memory change.
enum ConfigApplyError {
    UnknownModel,
    SaveFailed,
}

impl Shared {}

/// Provider for a session without a live provider binding. It never runs:
/// `submit` rejects before admission, but non-run commands still work.
struct NoModelProvider {
    capabilities: ProviderCapabilities,
}

impl NoModelProvider {
    fn new() -> Self {
        Self {
            capabilities: ProviderCapabilities {
                text: true,
                streaming: true,
                tool_calls: true,
                structured_output: false,
                usage_reporting: true,
                max_context_items: None,
                max_output_bytes: None,
            },
        }
    }
}

impl ProviderPort for NoModelProvider {
    fn capabilities(&self) -> ProviderCapabilities {
        self.capabilities.clone()
    }

    fn adapter_identity(&self) -> &str {
        "no-model"
    }

    fn stream(
        &self,
        _request: &nxa_core::ModelRequest,
        _context: &ProviderContext,
    ) -> Vec<ProviderEvent> {
        vec![ProviderEvent::Failed(
            AgentError::new(
                ErrorCategory::InvalidInput,
                NO_MODEL_MESSAGE,
                RetryGuidance::DoNotRetry,
            )
            .expect("static no-model message builds"),
        )]
    }
}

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
        // Match the Server's scripted provider for ordinary input. The
        // approval keyword and `flood` scripts below remain transport-local
        // fixtures behind their keywords.
        let probe = FakeProvider::demo_two_turn();
        Self {
            capabilities: probe.capabilities(),
            adapter_label: probe.adapter_identity().to_owned(),
            scope_label: probe.continuation_scope("stdio-test"),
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

    fn stream(
        &self,
        request: &nxa_core::ModelRequest,
        context: &ProviderContext,
    ) -> Vec<ProviderEvent> {
        let mut current = self.current.lock().expect("scripted provider lockable");
        if current.run.as_ref() != Some(request.run()) {
            current.run = Some(request.run().clone());
            current.provider = provider_for(request);
        }
        current.provider.stream(request, context)
    }
}

#[cfg(any(test, feature = "testing"))]
fn provider_for(request: &nxa_core::ModelRequest) -> FakeProvider {
    let input = request
        .conversation()
        .iter()
        .filter_map(|item| match item {
            ModelContextItem::UserText(text) => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    // Test-only script, selected before the broader approval keywords because
    // `eof-block` also contains `eof`.
    if input.contains("eof-block") {
        return FakeProvider::new(blocking_script());
    }
    if input.contains("flood") {
        return FakeProvider::new(flood_script());
    }
    if input.contains("reasoning") {
        return FakeProvider::new(reasoning_script());
    }
    if input.contains("container-exec") {
        return FakeProvider::new(container_exec_script());
    }
    let needs_approval = ["approval", "deny", "approve", "cancel", "eof", "tool"]
        .iter()
        .any(|word| input.contains(word));
    if needs_approval {
        FakeProvider::new(approval_script())
    } else {
        FakeProvider::demo_two_turn()
    }
}

/// Test-only script: one container `host_exec` call used by the opt-in Docker
/// session test.
#[cfg(any(test, feature = "testing"))]
fn container_exec_script() -> Vec<Vec<ProviderEvent>> {
    vec![
        tool_turn(vec![candidate(
            "item-container-exec",
            "prov-ref-container-exec",
            "host_exec",
            r#"{"shell_command":"printf nxa-container-ok"}"#,
        )]),
        stop_only(),
    ]
}

#[cfg(any(test, feature = "testing"))]
fn approval_script() -> Vec<Vec<ProviderEvent>> {
    vec![
        tool_turn(vec![
            candidate("item-1", "prov-ref-1", "host_read", r#"{"path":"src"}"#),
            candidate("item-2", "prov-ref-2", "host_write", r#"{"path":"dst"}"#),
        ]),
        stop_only(),
    ]
}

/// Test-only script: one call to the cancellation-blocking `host_hold` tool.
#[cfg(any(test, feature = "testing"))]
fn blocking_script() -> Vec<Vec<ProviderEvent>> {
    vec![
        tool_turn(vec![candidate(
            "item-hold",
            "prov-ref-hold",
            "host_hold",
            "{}",
        )]),
        stop_only(),
    ]
}

#[cfg(any(test, feature = "testing"))]
fn stop_only() -> Vec<ProviderEvent> {
    vec![ProviderEvent::TurnFinished(TurnFinished::new(
        FinishReason::Stop,
        Usage::new(None, None, UsageFinality::Final),
        None,
    ))]
}

/// Test-only script: one sensitive reasoning fragment then a stop turn. The
/// runtime publishes it only when the child enabled local reasoning.
#[cfg(any(test, feature = "testing"))]
fn reasoning_script() -> Vec<Vec<ProviderEvent>> {
    vec![vec![
        ProviderEvent::ReasoningDelta {
            text: "considering the request".to_owned(),
        },
        ProviderEvent::TurnFinished(TurnFinished::new(
            FinishReason::Stop,
            Usage::new(None, None, UsageFinality::Final),
            None,
        )),
    ]]
}

#[cfg(any(test, feature = "testing"))]
fn flood_script() -> Vec<Vec<ProviderEvent>> {
    // Stay below the effective 256 KiB model-output budget while producing
    // enough bytes to saturate a pipe whose reader has stopped.
    let mut turn = Vec::new();
    for index in 0..240usize {
        turn.push(ProviderEvent::TextDelta {
            item_key: format!("item-flood-{}", index % 8),
            text: "x".repeat(1024),
        });
    }
    turn.extend(stop_only());
    vec![turn]
}

/// Test-only tool registered only for `--scripted-provider` fake sessions.
///
/// It blocks until the runtime's live cancellation token is observed or the
/// per-tool deadline elapses, whichever comes first, with a static ten-second
/// upper bound of its own. This lets the EOF test close stdin while a tool is
/// still executing and observe the runtime's cancellation reconciliation.
#[cfg(any(test, feature = "testing"))]
struct BlockingTestTool {
    spec: ToolSpec,
}

#[cfg(any(test, feature = "testing"))]
impl BlockingTestTool {
    fn new() -> Self {
        Self {
            spec: ToolSpec::new(
                ToolId::new("host_hold", M0_REVISION).expect("test tool id is valid"),
                "test-only blocking tool",
                r#"{"type":"object"}"#,
            )
            .expect("test tool spec is valid"),
        }
    }
}

#[cfg(any(test, feature = "testing"))]
impl ToolPort for BlockingTestTool {
    fn describe(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn execute(&self, _call: &ToolCall, context: &ToolContext) -> ToolOutcome {
        let hard_deadline = Instant::now() + TEST_TOOL_BLOCK_TIMEOUT;
        let deadline = context
            .deadline()
            .map_or(hard_deadline, |runtime| runtime.min(hard_deadline));
        while !context.is_cancelled() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        let (status, message) = if context.is_cancelled() {
            (ExecutionStatus::Cancelled, "test tool cancelled")
        } else {
            (ExecutionStatus::Failed, "test tool was not cancelled")
        };
        ToolOutcome::new(
            status,
            EffectState::Unknown,
            Evidence::Uncertain,
            message,
            false,
        )
        .expect("static test tool outcome is valid")
    }
}

#[cfg(test)]
mod tests;
