//! Interactive TUI over the runtime command/event port.
//!
//! Interactive sessions use the runtime command/event port and private local
//! session storage.
//!
//! Frontend loop invariants (M0-test scope, not product defaults):
//!
//! - The tick interval is persistent: continuously ready events cannot
//!   starve keyboard polling or stalled-reorder handling.
//! - Keyboard handling per input poll is bounded, so an input flood cannot starve
//!   event application or redraws.
//! - A `Submit` clears and records the draft and adopts the run identity
//!   only on an `Accepted` reply; `Busy` keeps the draft untouched. A new
//!   `Accepted` submit after a terminal outcome adopts the next run.
//! - A newly arrived approval takes keyboard focus at once -- the card is
//!   modal, so Tab-hunting is never required; later events never steal
//!   focus back, and a spent or terminal run returns focus to the composer.
//! - Data and control events are merged by the runtime's contiguous per-run
//!   sequence with a finite reorder buffer; older runs, duplicates, and
//!   post-terminal events are rejected, and preceding text is applied in
//!   order before the terminal outcome. A finalized run never reopens.
//! - Quit and error exits cancel live work and reconcile within a bounded
//!   window before the terminal is restored; unresolved native blocking
//!   work is reported instead of being presented as clean cleanup, and the
//!   Tokio runtime teardown uses an explicit `shutdown_timeout`.
//! - User configuration is loaded exactly once at startup on both the
//!   interactive and headless paths: a missing file silently yields
//!   defaults, a present but invalid file is an explicit startup error, and
//!   a run's terminal outcome records the active model in the document
//!   (a failed write is a transcript notice, never a crash).

#![forbid(unsafe_code)]

mod commands;
mod completion;
mod construction;
mod events;
mod workspace;

mod arguments;
use arguments::*;
mod startup;
use events::*;
use startup::*;
use workspace::*;
mod clipboard;
use clipboard::*;
mod input;
use commands::*;
use input::*;

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{self, IsTerminal};
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(all(test, feature = "in-process"))]
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(all(test, feature = "in-process", unix))]
use self::backend::tui_mutation_ownership;
#[cfg(all(test, feature = "in-process"))]
use self::backend::{
    ActiveProvider, LiveResolve, LiveSelection, PerRunProvider, adapter_satisfies_tui_requirements,
    admit_adapter, build_live_runtime, build_live_runtime_with_store, frozen_submit_model,
    live_failure, live_resolve_for_session_error, resolve_live_adapter,
    resolve_live_adapter_with_config, take_selection_for_run, tui_provider_capabilities,
    wiring_notice,
};
use crate as nxa_tui;
use crossterm::event::{
    Event, KeyEvent, KeyEventKind, MouseButton, MouseEvent, MouseEventKind, poll, read,
};
#[cfg(feature = "in-process")]
use nxa_config::update as update_config;
use nxa_config::{
    AdapterKind, AgentMode, CredentialRef, ModelEntry, PermissionMode, ProviderProfile, UserConfig,
};
use nxa_core::{
    ApprovalNotice, CommandReply, CommandResponse, EventPayload, GetSnapshotCommand,
    ListSessionsCommand, RequestId, RestoreSessionCommand, RunEvent, RunId, RunLifecycle,
    RunOutcome, SessionId, SkillId,
};
#[cfg(all(test, feature = "in-process"))]
use nxa_core::{
    ErrorCategory, Limits, ModelRequest, ProviderCapabilities, ProviderContext, ProviderEvent,
    ProviderPort, RetryGuidance, ToolRegistration,
};
#[cfg(all(test, feature = "in-process"))]
use nxa_fakes::{FakeProvider, FakeTool};
use nxa_frontend::transport::{ORDERED_EVENT_BUFFER_CAPACITY, OrderedEventConsumer};
use nxa_frontend::{
    EventStreams, ExecutionMode, SessionConfig, SharedUserConfig, UserConfigDocument,
    shared_user_config, skill_list_text, user_config_snapshot,
};
#[cfg(all(test, feature = "in-process"))]
use nxa_openai::OpenAiProvider;
#[cfg(all(test, feature = "in-process"))]
use nxa_runtime::{Policy, Runtime, RuntimeConfig, SessionStoreHandle};
use nxa_tui::decisions::{approve_notice_command, deny_notice_command};
use nxa_tui::{
    Action, AppState, CompletionItem, Focus, ModelChoice, RefreshGate, SessionArgs, SlashCommand,
    TOAST_TTL, TextSelection, cancel_command, cell_to_char_col, install_panic_hook, map_key,
    next_focus, render, submit_command,
};
#[cfg(all(test, feature = "in-process"))]
use nxa_tui_local::{find_project_paths, local_skill_document};
use nxa_wire::ExecutionReport;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use tokio::sync::mpsc;

#[path = "backend.rs"]
mod backend;
#[path = "connect.rs"]
mod connect;
#[path = "prompts.rs"]
mod prompts;
#[cfg(feature = "session-tasks-internal")]
#[path = "tasks.rs"]
mod tasks;
pub use connect::Catalog;
#[path = "diagnostics.rs"]
mod diagnostics;
#[path = "input_ready.rs"]
mod input_ready;

use backend::{
    BackendSession, CatalogClient, CatalogOpFailure, ConfigClient, ConfigOpFailureKind,
    InProcessBackend, RunSelection,
};
use input_ready::InputReady;

const DEMO_PROFILE: &str = "m0-test";
#[cfg(all(test, feature = "in-process"))]
const DEMO_INPUT: &str = "m0 test-only demo submission";
/// Persistent maintenance cadence, even while events are continuously ready.
const TICK: Duration = Duration::from_millis(50);
/// Periodic parser draining and burst cadence; Linux also observes input readiness.
const INPUT_POLL: Duration = Duration::from_millis(20);
#[cfg(all(test, feature = "in-process"))]
const HEADLESS_TIMEOUT: Duration = Duration::from_secs(60);
/// Bounded window for cancellation reconciliation before terminal restore.
const RECONCILE_TIMEOUT: Duration = Duration::from_millis(500);
const SNAPSHOT_TIMEOUT: Duration = Duration::from_millis(500);
/// Explicit Tokio teardown bound: native blocking provider/tool work is never
/// awaited indefinitely.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);
/// Input events read per poll; bursts cannot starve events and redraws.
const MAX_KEYS_PER_TICK: usize = 32;
/// Finite cross-channel reorder buffer. Beyond this, missing sequences are
/// skipped as explicitly counted presentation gaps, never reordered.
const MAX_REORDER_EVENTS: usize = ORDERED_EVENT_BUFFER_CAPACITY;
const DEMO_SESSION: &str = "sess-tui-m0-test";
const UNRESTRICTED_WARNING: &str = "SECURITY WARNING: unrestricted native execution bypasses sandbox isolation and can access the operator's files and inherited environment.";
static SESSION_NONCE: AtomicU64 = AtomicU64::new(0);

/// How the TUI reaches the runtime. The default never leaves this process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BackendMode {
    InProcess,
    Stdio,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryPoint {
    Standalone,
    Multicall,
}

/// Startup inputs forwarded to the installation-paired stdio child.
#[derive(Debug, Clone)]
struct StdioLaunch {
    child: PathBuf,
    entry: EntryPoint,
    config: Option<PathBuf>,
    base_config: Option<PathBuf>,
    config_overlays: Vec<PathBuf>,
    history: Option<PathBuf>,
    diagnostics: Option<PathBuf>,
    history_default: bool,
    diagnostics_default: bool,
    tools_root: Option<PathBuf>,
    strict_tools: bool,
    permission_mode: Option<PermissionMode>,
    execution: ExecutionMode,
    /// True when the operator explicitly selected `--execution/--run` (or
    /// `--run local`), so an explicit local choice must override child config.
    execution_set: bool,
    gateway_image: Option<String>,
    workload_image: Option<String>,
    network: Option<bool>,
}

/// Configuration plus the selected backend description, resolved once before
/// the terminal is touched.
struct LoadedSession {
    config: SessionConfig,
    stdio: Option<StdioLaunch>,
    session_source: crate::session_source::ResolvedSessionSource,
}

/// Configuration and settings resolved for the TUI launch profile.
struct LoadedConfiguration {
    config: UserConfig,
    config_path: Option<PathBuf>,
    settings: nxa_config::EffectiveSettings,
}

impl LoadedConfiguration {
    fn config(&self) -> &UserConfig {
        &self.config
    }

    fn config_path(&self) -> Option<&Path> {
        self.config_path.as_deref()
    }

    fn settings(&self) -> &nxa_config::EffectiveSettings {
        &self.settings
    }
}

/// Startup arguments select operational-settings layers, the project root,
/// and strict permissions. Provider/model configuration
/// remains selected by `NXA_CONFIG` or the platform config path.
#[derive(Debug, Clone, PartialEq, Eq)]
struct StartupArgs {
    network_access: Option<bool>,
    strict_tools: bool,
    permission_mode: Option<PermissionMode>,
    /// Jail for real file reads and writes. Explicit `--tools-root`, else
    /// the working directory by default; `None` (tests only) uses the test
    /// fixture tool set. Development writes in this root are automatic.
    tools_root: Option<std::path::PathBuf>,
    execution: ExecutionMode,
    execution_set: bool,
    /// Hidden experimental backend selector. Defaults to in-process.
    backend: BackendMode,
    gateway_image: Option<String>,
    workload_image: Option<String>,
    base_config: Option<std::path::PathBuf>,
    config_overlays: Vec<std::path::PathBuf>,
    check_config: bool,
    print_effective_config: bool,
}

/// Argument-parser outcome: run with the parsed jail, or print usage.
enum StartupAction {
    /// Serve the TUI with this optional real-files jail.
    Run(StartupArgs),
    /// Print help and exit successfully.
    Help,
    /// Print usage and exit 2.
    Usage,
}

/// One conversation slot: an owned backend session, its unconsumed event
/// streams, and the frontend (presentation, focus, merge, approval) for it.
/// Switching slots never moves runs, approvals, or drafts between them; a
/// background slot's events buffer in its bounded channels until it is
/// active again.
struct SessionSlot {
    /// Short display label (`s1`, `s2`, ...), stable for the process.
    label: String,
    backend: BackendSession,
    streams: EventStreams,
    front: Frontend,
}

impl Drop for SessionSlot {
    fn drop(&mut self) {
        // A run that never reached a terminal outcome is left to the child's
        // EOF handling; closing it here would be refused anyway.
        if self.front.merger.active_run().is_some() && !self.front.merger.is_finalized() {
            return;
        }
        self.backend.close();
    }
}

/// Local conversation registry: every slot shares the startup
/// configuration template but owns its backend session and history. Only the
/// active slot is polled and drawn; background slots keep buffering. A future
/// stdio backend plugs in at the same boundary without changing the picker
/// surface.
struct SessionRegistry {
    catalog: Option<Catalog>,
    slots: Vec<SessionSlot>,
    active: usize,
    backend: InProcessBackend,
    maintenance: Option<(SessionId, tokio::sync::oneshot::Receiver<String>)>,
    shared_history: bool,
    /// The child stderr drain can deliver the confirmation after the first frame.
    workspace_added: Arc<AtomicBool>,
}

impl SessionRegistry {
    #[cfg(all(test, feature = "in-process"))]
    fn new(first: SessionSlot, template: SessionConfig) -> Self {
        Self::with_backend(first, InProcessBackend::new(template, None))
    }

    fn with_backend(first: SessionSlot, backend: InProcessBackend) -> Self {
        Self {
            catalog: None,
            slots: vec![first],
            active: 0,
            backend,
            maintenance: None,
            shared_history: false,
            workspace_added: Arc::default(),
        }
    }

    /// Borrows the active slot.
    fn active(&self) -> &SessionSlot {
        &self.slots[self.active]
    }

    /// Mutably borrows the active slot.
    fn active_mut(&mut self) -> &mut SessionSlot {
        &mut self.slots[self.active]
    }

    /// Poll disk work without delaying input/rendering. Worker failure does not
    /// imply rollback; recovery must happen before retrying an uncertain write.
    fn poll_maintenance(&mut self) -> bool {
        let Some((_, receiver)) = self.maintenance.as_mut() else {
            return false;
        };
        let message = match receiver.try_recv() {
            Ok(message) => message,
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => return false,
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) =>
                "session maintenance worker failed; restart the TUI to reconcile storage; do not blindly retry".to_owned(),
        };
        let (origin, _) = self.maintenance.take().expect("pending operation");
        if let Some(slot) = self
            .slots
            .iter_mut()
            .find(|slot| slot.front.session == origin)
        {
            slot.front.state.notice(&message);
        }
        true
    }

    /// Counts live slots.
    fn len(&self) -> usize {
        self.slots.len()
    }

    /// Resolves a switch target: 1-based index (`2`), label (`s2`), or exact
    /// runtime session id. Anything else is `None`, never a guess.
    fn resolve_target(&self, target: &str) -> Option<usize> {
        let trimmed = target.trim();
        if let Ok(number) = trimmed.parse::<usize>()
            && (1..=self.slots.len()).contains(&number)
        {
            return Some(number - 1);
        }
        self.slots
            .iter()
            .position(|slot| slot.label == trimmed || slot.front.session.as_str() == trimmed)
    }

    /// Creates a new empty slot and switches to it. A wiring failure leaves
    /// the registry untouched and reports the error instead.
    fn create(&mut self) -> io::Result<usize> {
        let number = self.slots.len() + 1;
        let mut session_config = self.backend.template().clone();
        // New conversations inherit the active slot's configuration: the
        // child owns it over stdio, and in-process onboarding updates the
        // active document after startup.
        session_config.user_config = Arc::clone(&self.active().front.user_config);
        session_config.active_model = if self.backend.is_stdio() {
            // Older children bind at session.create; a child advertising
            // `submit-model` receives the frozen model on every submit, so
            // this is only the session default.
            self.active()
                .front
                .active_model
                .clone()
                .or_else(|| boot_model(&user_config_snapshot(&session_config.user_config)))
        } else {
            boot_model(&user_config_snapshot(&session_config.user_config))
        };
        let (backend_session, streams) = self.backend.create_session(&session_config)?;
        let session = if let Some(session) = backend_session.issued_id() {
            session.clone()
        } else if self.backend.has_store() {
            new_tui_session_id()?
        } else {
            SessionId::new(format!("{DEMO_SESSION}-{number}")).map_err(io::Error::other)?
        };
        let mut front = Frontend::with_config(session, session_config);
        attach_backend_capabilities(&mut front, &self.backend);
        let label = format!("s{number}");
        front.state.set_session_label(&label);
        front
            .state
            .notice(&format!("new conversation · {label} · type a task below"));
        front.attach_live(
            backend_session.selection(),
            self.backend.template().tools_root.as_deref(),
            self.backend.template().execution,
        );
        self.slots.push(SessionSlot {
            label,
            backend: backend_session,
            streams,
            front,
        });
        self.active = self.slots.len() - 1;
        Ok(self.active)
    }

    /// Switches to `index`. Returns false for out-of-range indices and for
    /// the already-active slot.
    fn switch(&mut self, index: usize) -> bool {
        if index >= self.slots.len() || index == self.active {
            return false;
        }
        self.active = index;
        true
    }

    /// One transcript line per slot: label, runtime session id, active
    /// marker, and live status. The active slot sorts first implicitly by
    /// its marker; order is creation order otherwise.
    fn describe(&self) -> Vec<String> {
        self.slots
            .iter()
            .enumerate()
            .map(|(index, slot)| {
                let marker = if index == self.active {
                    " [active]"
                } else {
                    ""
                };
                format!(
                    "{} ({}){marker} — {}",
                    slot.label,
                    slot.front.session.as_str(),
                    slot.front.state.status()
                )
            })
            .collect()
    }
}

/// Runs the standalone TUI. `argv` includes the command name at index zero.
pub fn run_standalone(argv: &[String]) {
    #[cfg(feature = "in-process")]
    let catalog = Some(nxa_tui_local::preset_models as Catalog);
    #[cfg(not(feature = "in-process"))]
    let catalog = None;
    run_cli(argv, EntryPoint::Standalone, catalog);
}

/// Runs the multicall TUI with its own executable as the stdio companion.
///
/// `argv` includes the command name at index zero.
pub fn run_multicall(argv: &[String]) {
    run_cli(argv, EntryPoint::Multicall, None);
}

/// The packaged host supplies discovery without linking provider I/O into the client.
pub fn run_with_catalog(argv: &[String], catalog: Catalog) {
    run_cli(argv, EntryPoint::Multicall, Some(catalog));
}

fn run_cli(argv: &[String], entry: EntryPoint, catalog: Option<Catalog>) {
    install_panic_hook();
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("nxa-tui failed to start: {error}");
            std::process::exit(1);
        }
    };
    let result = runtime.block_on(run(argv, entry, catalog));
    // Explicit bounded teardown: a blocking provider/tool call that outlives
    // the frontend must not hold process exit open indefinitely. Any work
    // still outstanding after the bound is reported, never claimed clean.
    let shutdown_started = Instant::now();
    runtime.shutdown_timeout(SHUTDOWN_TIMEOUT);
    if shutdown_started.elapsed() >= SHUTDOWN_TIMEOUT {
        eprintln!(
            "nxa-tui: Tokio shutdown_timeout elapsed with work outstanding; \
             native blocking work was not joined (no rollback claim)"
        );
    }
    if let Err(error) = result {
        eprintln!("nxa-tui failed: {error}");
        std::process::exit(1);
    }
}

async fn run(argv: &[String], entry: EntryPoint, catalog: Option<Catalog>) -> io::Result<()> {
    // Loaded once, before the terminal is touched: an invalid document must
    // fail as a startup error on the plain stderr surface, never inside a
    // restored-screen report. Both paths below share this one load.
    let LoadedSession {
        config: session_config,
        stdio,
        session_source,
    } = load_session_config(argv, entry)?;
    let startup_policy = if stdio.is_some() {
        "execution report unavailable (unknown)"
    } else {
        match backend::session_execution_report(&session_config) {
            ExecutionReport::Strict => permission_mode_policy_text(PermissionMode::Strict),
            ExecutionReport::Development => {
                permission_mode_policy_text(PermissionMode::Development)
            }
            ExecutionReport::Unrestricted => {
                permission_mode_policy_text(PermissionMode::Unrestricted)
            }
            ExecutionReport::None => "workspace tools disabled",
            ExecutionReport::Container => "container execution selected",
        }
    };
    eprintln!(
        "nxa-tui dev: live wiring by default. Interactive sessions use private local history storage (not encrypted); \
          A slot whose model resolves to a configured provider with a credential \
          uses the real adapter (network egress, billable); local --tools-root enables \
           file tools + exec; {startup_policy}. \
           --execution container is experimental and does not establish isolation. \
           Choose Free or configure a provider with :connect."
    );
    if session_config.execution == ExecutionMode::Container {
        eprintln!(
            "SECURITY WARNING: container isolation is not validated on native Linux. \
             The selected workspace is live-mounted; model/tool code can read and modify it. \
             Public egress and host/LAN/metadata denial are not verified."
        );
    }
    if io::stdout().is_terminal() {
        match nxa_tui::TerminalGuard::setup_with_mouse(
            session_config.settings.tui().input.mouse_capture,
        ) {
            Ok(mut guard) => {
                let report = interactive(session_config, stdio, session_source, catalog).await;
                // Retryable restoration: a step that fails stays owned and is
                // attempted again on drop, and the failure is reported rather
                // than presented as a clean restore.
                let restored = guard.restore();
                match report {
                    Ok(report) => {
                        for (_label, _warning) in report.close_warnings {
                            eprintln!("nxa-tui: close warning emitted (details redacted)");
                        }
                        if report.unresolved_blocking {
                            eprintln!(
                                "nxa-tui: run cancellation did not reconcile; native \
                                 provider/tool work may still be running (bounded by the \
                                 explicit Tokio shutdown_timeout; no rollback claim)"
                            );
                        }
                        if let Err(error) = restored {
                            eprintln!(
                                "nxa-tui: terminal restore incomplete ({error}); a retry \
                                 will be attempted on exit"
                            );
                        }
                        report.result
                    }
                    Err(error) => {
                        if let Err(restore_error) = restored {
                            eprintln!(
                                "nxa-tui: terminal restore incomplete ({restore_error}); \
                                 a retry will be attempted on exit"
                            );
                        }
                        Err(error)
                    }
                }
            }
            Err(error) => {
                if stdio.is_some() {
                    return Err(io::Error::other(format!(
                        "terminal setup failed ({error}); the experimental stdio backend requires an interactive terminal"
                    )));
                }
                if session_config.execution == ExecutionMode::Container {
                    return Err(io::Error::other(format!(
                        "terminal setup failed ({error}); container execution requires an interactive terminal"
                    )));
                }
                Err(io::Error::other(format!(
                    "terminal setup failed ({error}); an interactive terminal is required"
                )))
            }
        }
    } else {
        if stdio.is_some() {
            return Err(io::Error::other(
                "the experimental stdio backend requires an interactive terminal",
            ));
        }
        if session_config.execution == ExecutionMode::Container {
            return Err(io::Error::other(
                "container execution requires an interactive terminal",
            ));
        }
        Err(io::Error::other(
            "no terminal attached; an interactive terminal is required",
        ))
    }
}

/// Cross-channel event merger with a finite reorder buffer.
///
/// The runtime assigns one contiguous per-run sequence across both bounded
/// channels, but frontends must not assume cross-channel arrival order. This
/// helper holds at most [`MAX_REORDER_EVENTS`] out-of-order events and yields
/// them by contiguous sequence until explicitly flushed or saturated. Unlike
/// authoritative consumers, this TUI-only best-effort presentation policy
/// skips missing sequences on saturation, counting gaps for `report_merger`.
/// Late predecessors are then rejected rather than reordered. Events for older
/// runs, duplicates, and anything arriving after the terminal outcome are
/// rejected; a finalized run never reopens.
#[derive(Debug)]
struct EventMerger(OrderedEventConsumer);

impl EventMerger {
    fn new() -> Self {
        Self(OrderedEventConsumer::new(MAX_REORDER_EVENTS))
    }

    /// Adopts the runtime-accepted run. Called with the `Submit` reply before
    /// any event for that run is merged; events observed before adoption are
    /// rejected rather than guessed into a run.
    fn adopt(&mut self, run: &RunId) {
        self.0.adopt(run);
    }

    fn active_run(&self) -> Option<&RunId> {
        self.0.active_run()
    }

    fn is_finalized(&self) -> bool {
        self.0.is_finalized()
    }

    /// True when the terminal event was received but is still waiting behind
    /// a reorder gap.
    fn has_terminal(&self) -> bool {
        self.0.has_terminal()
    }

    fn has_pending(&self) -> bool {
        self.0.has_pending()
    }

    #[cfg(all(test, feature = "in-process"))]
    fn pending_len(&self) -> usize {
        self.0.pending_len()
    }

    fn gaps(&self) -> u64 {
        self.0.gaps()
    }

    fn rejected(&self) -> u64 {
        self.0.rejected()
    }

    /// Pushes one event, flushing counted gaps on presentation-buffer saturation.
    fn push(&mut self, event: RunEvent) -> Vec<RunEvent> {
        match self.0.push(event) {
            Ok(ready) => ready,
            Err(event) => {
                let mut ready = self.0.flush();
                ready.extend(
                    self.0
                        .push(*event)
                        .expect("flushed reorder buffer has room"),
                );
                ready
            }
        }
    }

    /// Emits every buffered event in sequence order, counting sequences that
    /// never arrived as explicit gaps. The terminal event is always last.
    fn flush(&mut self) -> Vec<RunEvent> {
        self.0.flush()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SnapshotCompleteness {
    Clean,
    Truncated,
    Unknown,
}

/// One in-flight child `project.complete` request. `generation` and `query`
/// bind the reply to the prefix that requested it, so a late answer never
/// replaces a newer candidate set.
struct PendingCompletion {
    generation: u64,
    query: String,
    receiver: tokio::sync::oneshot::Receiver<Result<nxa_wire::ProjectCompletion, CatalogOpFailure>>,
}

/// Frontend session state: presentation, focus, accepted-run merge, and the
/// live runtime approval notice used to build decisions.
struct Frontend {
    prompts: prompts::Prompts,
    #[cfg(feature = "session-tasks-internal")]
    tasks: tasks::View,
    state: AppState,
    focus: Focus,
    session: SessionId,
    merger: EventMerger,
    checked_run: Option<RunId>,
    snapshot_completeness: SnapshotCompleteness,
    terminal_outcome: Option<(RunId, RunOutcome)>,
    incomplete_run_seen: bool,
    close_warning: Option<&'static str>,
    request_counter: u64,
    /// Exact runtime notice for the live approval, captured in merged order.
    live_approval: Option<(RunId, ApprovalNotice)>,
    reported_gaps: u64,
    rejected_reported: bool,
    state_rejected: u64,
    state_rejected_reported: bool,
    /// The single process-owned user document. Reads take short snapshots;
    /// terminal usage updates and persistence are serialized through this owner.
    user_config: SharedUserConfig,
    /// Currently selected model id, or `None` when none is configured.
    active_model: Option<String>,
    /// Actual model identity captured for each accepted run. Terminal usage
    /// is attributed from this map, never from the mutable picker selection.
    run_models: HashMap<RunId, String>,
    /// Shared provider selection for this slot's backend session. `None` in
    /// unit tests (which use the demo-only wiring); production slots set it
    /// right after [`Frontend::with_config`] and refresh it on every
    /// model switch so the next run resolves the new selection.
    selection: Option<RunSelection>,
    execution: ExecutionMode,
    /// Backend-reported execution for display; `None` means unknown.
    execution_report: Option<nxa_wire::ExecutionReport>,
    /// True when this slot is served by the experimental stdio backend.
    backend_is_stdio: bool,
    /// True when that child accepts a per-run `submit.model`.
    stdio_submit_model: bool,
    /// Child-owned configuration channel. `Some` only for a stdio child that
    /// advertises `config`; `None` keeps the local document path unchanged.
    stdio_config: Option<ConfigClient>,
    /// Child-served Skills catalog. `Some` only for a stdio child that
    /// advertises `skills-catalog`; `None` keeps the local lookup.
    stdio_skills: Option<CatalogClient>,
    /// Child-served project completion. `Some` only for a stdio child that
    /// advertises `project-complete`; `None` keeps the local scan.
    stdio_path_completion: Option<CatalogClient>,
    /// Monotonic request marker: a reply for an older prefix is dropped.
    completion_generation: u64,
    /// In-flight child completion request, polled without blocking input.
    pending_completion: Option<PendingCompletion>,
    /// One static notice when a stdio model switch can only apply next time.
    stdio_model_notice_shown: bool,
    /// One static notice when path completion has no child capability.
    #[cfg(not(feature = "in-process"))]
    completion_unavailable_noticed: bool,
    /// Queued `:session` intents in recording order: key handling appends on
    /// the active front, and the loop drains them against the registry after
    /// the batch, where runtimes can be built. At most one push per Enter
    /// keypress, drained every tick, so the queue stays tiny.
    pending_session_cmds: Vec<SessionArgs>,
    catalog: Option<Catalog>,
    connect: Option<connect::Dialog>,
    free_alternatives: Vec<String>,
    draft_skill: Option<SkillId>,
    storage_busy: bool,
    /// Stable tool-card identity; committed on release, never on a drag.
    pointer_press: Option<usize>,
    /// First `g` in a viewport `gg` jump is waiting for its second key.
    g_pending: bool,
    /// Clipboard I/O boundary; input tests inject a writer without a desktop session.
    clipboard_writer: fn(&str, nxa_config::tui_settings::ClipboardMode) -> bool,
    tool_network_access: bool,
}

impl Frontend {}

/// One frontend loop step: a merged channel event, the persistent tick, or
/// both channels closed.
enum LoopStep {
    Event(Box<RunEvent>),
    Tick,
    Closed,
}

/// Non-blocking next input event; ignored traffic consumes at most one event
/// per poll, while mouse wheel notches surface beside key presses.
fn read_input() -> io::Result<Option<Input>> {
    if poll(Duration::ZERO)? {
        return Ok(match read()? {
            Event::Key(key) => Some(Input::Key(key)),
            Event::Paste(text) => Some(Input::Paste(text)),
            Event::Mouse(mouse) => Some(Input::Mouse(mouse)),
            _ => None,
        });
    }
    Ok(None)
}

/// One terminal input: a key press or a mouse report. Wheel, press, drag,
/// and release drive scrolling and drag selection; other mouse traffic is
/// drained and ignored.
enum Input {
    Key(KeyEvent),
    Paste(String),
    Mouse(MouseEvent),
}

/// Outcome of one bounded keyboard batch.
struct KeyBatch {
    handled: usize,
    quit: bool,
}

/// Maximum live conversation slots in one TUI process. Each slot owns a
/// runtime plus bounded presentation state; the cap keeps slot creation
/// from growing either without bound.
const MAX_SESSIONS: usize = 16;

const PARTIAL_HISTORY_NOTICE: &str = "Shared history is incomplete. Check the shared store, its project bindings and session.shared_projects.";

/// Result of one interactive session, consumed after terminal restoration so
/// diagnostics land on the restored screen.
struct InteractiveReport {
    result: io::Result<()>,
    unresolved_blocking: bool,
    close_warnings: Vec<(String, &'static str)>,
}

async fn cancel_slots_before_reconcile(slots: &mut [SessionSlot]) -> Vec<bool> {
    let mut cancellations = tokio::task::JoinSet::new();
    let deadline = tokio::time::Instant::now() + RECONCILE_TIMEOUT;
    let mut attempted = vec![false; slots.len()];
    for (index, slot) in slots.iter_mut().enumerate() {
        if let Some(command) = stop_cancel_command(&mut slot.front) {
            attempted[index] = true;
            let backend = slot.backend.clone();
            cancellations.spawn(async move {
                let reply = tokio::time::timeout_at(deadline, backend.handle(command)).await;
                (index, reply.map(|reply| reply.reply()))
            });
        }
    }
    let mut cancel_unknown = vec![false; slots.len()];
    while let Some(result) = cancellations.join_next().await {
        match result {
            Ok((index, reply)) => match reply {
                Ok(reply) => slots[index]
                    .front
                    .state
                    .notice(&format!("exit: cancel reply {reply:?}")),
                Err(_) => cancel_unknown[index] = true,
            },
            Err(_) => {
                // A failed task does not identify its slot here; conservatively
                // report every attempted cancellation as unknown.
                for (unknown, attempted) in cancel_unknown.iter_mut().zip(&attempted) {
                    *unknown |= *attempted;
                }
            }
        }
    }
    cancel_unknown
}

#[cfg(feature = "container")]
fn resolve_container_images(session_config: &mut SessionConfig) -> io::Result<()> {
    nxa_tui_local::resolve_container_images(session_config)
}

#[cfg(feature = "container")]
async fn prepare_live_runtime_with_progress(
    mut session_config: SessionConfig,
    backend: InProcessBackend,
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    front: &mut Frontend,
) -> io::Result<Option<((BackendSession, EventStreams), SessionConfig)>> {
    prepare_container_with_progress(
        move || {
            resolve_container_images(&mut session_config)?;
            let session = backend.create_session(&session_config)?;
            Ok((session, session_config))
        },
        front,
        startup_read_input,
        |front, message| {
            front.state.set_toast(message.to_owned(), TOAST_TTL);
            front.state.tick_caret();
            draw(terminal, front)
        },
    )
    .await
}

// Keep Docker and terminal I/O at the boundary so lifecycle failures can be
// exercised with a controlled resource owner and without a real daemon or TTY.
#[cfg(feature = "container")]
async fn prepare_container_with_progress<T: Send + 'static, U>(
    prepare: impl FnOnce() -> io::Result<T> + Send + 'static,
    ui: &mut U,
    mut read_input: impl AsyncFnMut(&mut U) -> io::Result<bool>,
    mut draw_progress: impl FnMut(&mut U, &str) -> io::Result<()>,
) -> io::Result<Option<T>> {
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let worker = std::thread::Builder::new()
        .name("container-startup".to_owned())
        .spawn(move || {
            let _ = sender.send(prepare());
        })
        .map_err(io::Error::other)?;

    let mut quit_requested = false;
    let mut terminal_error = None;
    loop {
        if terminal_error.is_none() && !quit_requested {
            match read_input(ui).await {
                Ok(quit) => quit_requested = quit,
                Err(error) => {
                    terminal_error = Some(error);
                    quit_requested = true;
                }
            }
        } else if terminal_error.is_none() {
            // Continue draining input while initialization finishes; never
            // let queued keystrokes become the first task after startup.
            if let Err(error) = read_input(ui).await {
                terminal_error = Some(error);
            }
        }

        match receiver.try_recv() {
            Ok(Ok(runtime)) if quit_requested || terminal_error.is_some() => {
                worker.join().map_err(|_| {
                    startup_error_with_terminal_context(
                        terminal_error.take(),
                        io::Error::other("container startup worker panicked"),
                    )
                })?;
                if terminal_error.is_none()
                    && let Err(error) = draw_progress(
                        ui,
                        "Quit requested. Waiting for container startup to finish safely…",
                    )
                {
                    terminal_error = Some(error);
                }
                let cleanup = std::thread::Builder::new()
                    .name("container-startup-cleanup".to_owned())
                    .spawn(move || drop(runtime))
                    .map_err(|error| {
                        startup_error_with_terminal_context(terminal_error.take(), error)
                    })?;
                while !cleanup.is_finished() {
                    if terminal_error.is_none()
                        && let Err(error) =
                            draw_progress(ui, "Quit requested. Cleaning up the prepared container…")
                    {
                        terminal_error = Some(error);
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                if cleanup.join().is_err() {
                    return Err(startup_error_with_terminal_context(
                        terminal_error,
                        io::Error::other("container startup cleanup thread panicked"),
                    ));
                }
                if let Some(error) = terminal_error {
                    return Err(error);
                }
                return Ok(None);
            }
            Ok(result) => {
                worker.join().map_err(|_| {
                    startup_error_with_terminal_context(
                        terminal_error.take(),
                        io::Error::other("container startup worker panicked"),
                    )
                })?;
                return result
                    .map(Some)
                    .map_err(|error| startup_error_with_terminal_context(terminal_error, error));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                let _ = worker.join();
                return Err(startup_error_with_terminal_context(
                    terminal_error,
                    io::Error::other("container startup worker exited without a result"),
                ));
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }

        let message = if quit_requested {
            "Quit requested. Waiting for container startup to finish safely…"
        } else {
            "Preparing container · Enter to submit is disabled"
        };
        if terminal_error.is_none()
            && let Err(error) = draw_progress(ui, message)
        {
            terminal_error = Some(error);
            quit_requested = true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[cfg(feature = "container")]
fn startup_error_with_terminal_context(
    terminal_error: Option<io::Error>,
    startup_error: io::Error,
) -> io::Error {
    match terminal_error {
        Some(terminal_error) => io::Error::new(
            startup_error.kind(),
            format!("{startup_error}; terminal I/O also failed: {terminal_error}"),
        ),
        None => startup_error,
    }
}

#[cfg(all(test, feature = "in-process"))]
mod refresh_loop_tests;

#[cfg(all(test, feature = "in-process"))]
mod tests;

/// Coverage for the binary's private loop internals.
///
/// [`EventMerger`], the persistent tick, key batching, and quit
/// reconciliation live in this binary target and are therefore unreachable
/// from the library or integration tests. Each case below asserts the
/// documented invariant directly, reads private merger state where the
/// bound itself is the claim, and waits only inside an explicit bound.
#[cfg(all(test, feature = "in-process"))]
mod cov_main_private;

#[cfg(all(test, feature = "container"))]
mod container_startup_tests;

/// Coverage top-up for the paths the two modules above leave unexercised:
/// the non-terminal fallback itself, the full `handle_key` action table, the
/// approval decision and cancellation branches, the presentation-state
/// rejection counter, the closed-control-channel select arm, the control-side
/// drain, the reconcile loop's data arm, and the redraw path behind the loop.
///
/// Determinism: the scripted `nxa-fakes` runtime and fixed id literals
/// only; no clock, sleep, thread spawn, randomness, or terminal-size query.
/// The `headless` transcript is captured by the test harness and the redraw
/// tests use a fixed viewport, so no real terminal is required.
#[cfg(all(test, feature = "in-process"))]
mod cov_main_topup;

#[cfg(all(test, feature = "in-process"))]
mod cov_live_wiring;

#[cfg(all(test, feature = "in-process"))]
mod preference_tests;

#[cfg(all(test, feature = "in-process"))]
mod stdio_backend_tests;
