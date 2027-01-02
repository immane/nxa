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

fn new_tui_session_id() -> io::Result<SessionId> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let nonce = SESSION_NONCE.fetch_add(1, Ordering::SeqCst);
    SessionId::new(format!(
        "sess-tui-{:x}-{nanos:x}-{nonce:x}",
        std::process::id()
    ))
    .map_err(io::Error::other)
}

#[cfg(all(test, feature = "in-process"))]
fn tui_runtime_limits() -> Limits {
    nxa_config::SettingsProfile::Tui.default_limits()
}

/// Test-only demo session over the shared fakes.
#[cfg(all(test, feature = "in-process"))]
fn build_runtime() -> io::Result<(BackendSession, EventStreams)> {
    let (session, streams) = backend::demo_session(tui_runtime_limits())?;
    Ok((BackendSession::InProcess(session), streams))
}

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

/// Loads the user configuration for both the interactive and the headless
/// path, exactly once per process.
///
/// A missing file is not a failure: it means "not configured yet", so the
/// defaults are used silently. A file that exists but cannot be parsed or
/// validated is an explicit startup error -- silently starting with defaults
/// would hide a broken document and then overwrite it on the first terminal
/// outcome, destroying the user's actual settings.
fn load_session_config(argv: &[String], entry: EntryPoint) -> io::Result<LoadedSession> {
    let mut args = match parse_startup_args_for(argv, entry) {
        StartupAction::Run(args) => args,
        StartupAction::Help => startup_usage(true, entry),
        StartupAction::Usage => startup_usage(false, entry),
    };
    let loaded = load_tui_configuration(
        None,
        args.network_access,
        args.base_config.clone(),
        args.config_overlays.clone(),
    )?;
    let config_path = loaded.config_path().map(Path::to_path_buf);
    let mut session = session_config_from_loaded(&loaded);
    apply_tui_launch_defaults(&mut args, session.settings.launch());
    let tools_root = resolve_tools_root(args.tools_root.clone());
    let real_local_tools = args.execution == ExecutionMode::Local && tools_root.is_some();
    let resolved_permission_mode =
        resolve_tui_permission_mode(&mut session.settings, &args, real_local_tools)?;
    let config = user_config_snapshot(&session.user_config);
    let (effective_gateway, effective_workload) = merge_startup_images(&args, &config);
    let mut effective_args = args.clone();
    effective_args.gateway_image = effective_gateway.clone();
    effective_args.workload_image = effective_workload.clone();
    validate_execution_args(
        &effective_args,
        tools_root.is_some(),
        cfg!(feature = "container"),
    )?;
    session.tools_root = tools_root;
    session.strict_tools = resolved_permission_mode == PermissionMode::Strict;
    session.execution = args.execution;
    session.gateway_image = effective_gateway;
    session.workload_image = effective_workload;
    if args.check_config {
        println!("Configuration is valid.");
        std::process::exit(0);
    }
    if args.print_effective_config {
        println!("{}", effective_config_json(&session));
        std::process::exit(0);
    }
    let launch = session.settings.launch();
    let cwd = std::env::current_dir().unwrap_or_default();
    let tui_preferences =
        nxa_config::load_tui_session_config(nxa_config::resolve_tui_config_path().as_deref())
            .map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid TUI preferences: {error}"),
                )
            })?;
    let session_source =
        crate::session_source::resolve_session_source(&tui_preferences, launch, &cwd);
    #[cfg(any(
        target_os = "macos",
        target_os = "linux",
        all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")
    ))]
    if !session_source.scoped {
        return Err(io::Error::other(
            "session.source = local is unsupported; configure shared history and map the workspace explicitly",
        ));
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    if tui_preferences.shared_store.is_some()
        || tui_preferences.shared_projects.is_some()
        || tui_preferences.shared_default_project.is_some()
        || launch.session_store.is_some()
    {
        return Err(io::Error::other(
            "Windows session history is bound to the selected checkout; remove custom shared session store paths",
        ));
    }
    let reported_permission_mode =
        report_permission_mode(backend::session_execution_report(&session));
    let logged_permission_mode = if args.backend == BackendMode::InProcess {
        reported_permission_mode.map_or("null", PermissionMode::as_str)
    } else {
        "unknown"
    };
    eprintln!(
        "nxa-tui: tool network {} ({:?}; permission_mode={logged_permission_mode})",
        if session.settings.tools().network_access {
            "enabled"
        } else {
            "disabled"
        },
        session.execution,
    );
    if reported_permission_mode == Some(PermissionMode::Unrestricted) {
        eprintln!("{UNRESTRICTED_WARNING}");
    }
    let stdio = if args.backend == BackendMode::Stdio {
        Some(StdioLaunch {
            child: resolve_child_program(entry)?,
            entry,
            config: config_path,
            base_config: args.base_config.clone(),
            config_overlays: args.config_overlays.clone(),
            // The child owns its platform default locations; asking it to
            // apply them here keeps the client free of `nxa-session`.
            history: None,
            diagnostics: None,
            history_default: true,
            diagnostics_default: true,
            tools_root: session.tools_root.clone(),
            strict_tools: args.strict_tools,
            permission_mode: session.settings.permission_mode(),
            execution: session.execution,
            execution_set: args.execution_set,
            gateway_image: session.gateway_image.clone(),
            workload_image: session.workload_image.clone(),
            network: args.network_access,
        })
    } else {
        None
    };
    Ok(LoadedSession {
        config: session,
        stdio,
        session_source,
    })
}

fn apply_tui_launch_defaults(args: &mut StartupArgs, launch: &nxa_config::LaunchSettings) {
    if !args.execution_set {
        args.execution = match launch.execution {
            Some(nxa_config::ExecutionMode::Container) => ExecutionMode::Container,
            Some(nxa_config::ExecutionMode::Local) | None => ExecutionMode::Local,
        };
    }
    args.strict_tools |= launch.strict_tools.unwrap_or(false);
    if args.tools_root.is_none() {
        args.tools_root = launch.tools_root.as_deref().map(std::path::PathBuf::from);
    }
}

fn report_permission_mode(report: ExecutionReport) -> Option<PermissionMode> {
    match report {
        ExecutionReport::Strict => Some(PermissionMode::Strict),
        ExecutionReport::Development => Some(PermissionMode::Development),
        ExecutionReport::Unrestricted => Some(PermissionMode::Unrestricted),
        ExecutionReport::None | ExecutionReport::Container => None,
    }
}

fn effective_config_json(session: &SessionConfig) -> String {
    let report = backend::session_execution_report(session);
    let (backend, mode) = match report {
        ExecutionReport::None => ("none", None),
        ExecutionReport::Container => ("container", None),
        ExecutionReport::Strict => ("local", Some(PermissionMode::Strict)),
        ExecutionReport::Development => ("local", Some(PermissionMode::Development)),
        ExecutionReport::Unrestricted => ("local", Some(PermissionMode::Unrestricted)),
    };
    nxa_config::settings_json_with_execution(&session.settings, backend, mode)
}

fn resolve_tui_permission_mode(
    settings: &mut nxa_config::EffectiveSettings,
    args: &StartupArgs,
    real_local_tools: bool,
) -> io::Result<PermissionMode> {
    settings
        .resolve_permission_mode(args.permission_mode, args.strict_tools, real_local_tools)
        .map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))
}

fn merge_startup_images(
    args: &StartupArgs,
    config: &UserConfig,
) -> (Option<String>, Option<String>) {
    if args.execution == ExecutionMode::Local {
        return (args.gateway_image.clone(), args.workload_image.clone());
    }
    (
        args.gateway_image
            .clone()
            .or_else(|| config.gateway_image().map(str::to_owned)),
        args.workload_image
            .clone()
            .or_else(|| config.workload_image().map(str::to_owned)),
    )
}

fn validate_execution_args(
    args: &StartupArgs,
    root_resolved: bool,
    container_feature: bool,
) -> io::Result<()> {
    if args.execution == ExecutionMode::Local {
        if args.gateway_image.is_some() || args.workload_image.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "container images require --execution container",
            ));
        }
        return Ok(());
    }
    if !root_resolved {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "container execution requires an available workspace directory",
        ));
    }
    if args.strict_tools {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "container execution cannot be combined with --strict-tools",
        ));
    }
    if args.gateway_image.is_none() || args.workload_image.is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "container execution requires gateway and workload images; configure them in user config or pass --gateway-image and --container-image",
        ));
    }
    // The stdio child owns container validation and execution. A thin TUI
    // does not need to link the in-process container implementation.
    if args.backend != BackendMode::Stdio && !container_feature {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "container execution is not enabled in this build; rebuild nxa-tui with --features container",
        ));
    }
    Ok(())
}

/// Resolves the file-tool jail: an explicit `--tools-root` wins, otherwise
/// the process working directory (subdirectories included; `..` escapes are
/// still refused by the jail itself). Pure apart from reading the cwd, so
/// the precedence is unit-testable.
fn resolve_tools_root(cli: Option<std::path::PathBuf>) -> Option<std::path::PathBuf> {
    cli.or_else(|| std::env::current_dir().ok())
}

/// Name of the sibling child executable.
fn child_program_name() -> &'static str {
    if cfg!(windows) {
        "nxa-headless.exe"
    } else {
        "nxa-headless"
    }
}

/// Resolves the child from the canonical parent of `exe`, never from `PATH`.
fn sibling_child_from_exe(exe: &Path) -> io::Result<PathBuf> {
    let parent = exe.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "the TUI executable has no parent directory for the stdio child",
        )
    })?;
    let parent = std::fs::canonicalize(parent).map_err(|error| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "cannot resolve the TUI installation directory {}: {error}",
                parent.display()
            ),
        )
    })?;
    let candidate = parent.join(child_program_name());
    match std::fs::metadata(&candidate) {
        Ok(metadata) if metadata.is_file() => Ok(candidate),
        _ => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!(
                "stdio backend requires the sibling executable {} next to the TUI; not found",
                candidate.display()
            ),
        )),
    }
}

/// Resolve against the running executable, not argv[0], the cwd, or PATH.
fn resolve_child_program(entry: EntryPoint) -> io::Result<PathBuf> {
    let exe = std::env::current_exe().map_err(|error| {
        io::Error::new(
            io::ErrorKind::NotFound,
            format!("cannot locate the running TUI executable: {error}"),
        )
    })?;
    match entry {
        EntryPoint::Standalone => sibling_child_from_exe(&exe),
        EntryPoint::Multicall => exe.canonicalize(),
    }
}

/// Maps TUI launch settings to the child's documented argument list.
fn stdio_child_args(launch: &StdioLaunch) -> Vec<OsString> {
    let mut args = Vec::new();
    if launch.entry == EntryPoint::Multicall {
        args.push(OsString::from("headless"));
    }
    args.push(OsString::from("--stdio"));
    if let Some(config) = &launch.config {
        args.push(OsString::from("--config"));
        args.push(config.as_os_str().to_owned());
    }
    if let Some(base_config) = &launch.base_config {
        args.push(OsString::from("--base-config"));
        args.push(base_config.as_os_str().to_owned());
    }
    for overlay in &launch.config_overlays {
        args.push(OsString::from("--config-overlay"));
        args.push(overlay.as_os_str().to_owned());
    }
    if let Some(root) = &launch.tools_root {
        args.push(OsString::from("--tools-root"));
        args.push(root.as_os_str().to_owned());
    }
    if launch.strict_tools {
        args.push(OsString::from("--strict-tools"));
    }
    if let Some(mode) = launch.permission_mode {
        args.push(OsString::from("--permission-mode"));
        args.push(OsString::from(mode.as_str()));
    }
    if launch.execution == ExecutionMode::Container {
        args.push(OsString::from("--execution"));
        args.push(OsString::from("container"));
        if let Some(image) = &launch.gateway_image {
            args.push(OsString::from("--gateway-image"));
            args.push(image.into());
        }
        if let Some(image) = &launch.workload_image {
            args.push(OsString::from("--workload-image"));
            args.push(image.into());
        }
    } else if launch.execution_set {
        // Preserve legacy default argv, but make an explicit local override
        // win over any container default in the child's configuration layers.
        args.push(OsString::from("--execution"));
        args.push(OsString::from("local"));
    }
    if let Some(enabled) = launch.network {
        args.push(OsString::from("--network"));
        args.push(OsString::from(if enabled { "enabled" } else { "disabled" }));
    }
    if let Some(history) = &launch.history {
        args.push(OsString::from("--history"));
        args.push(history.as_os_str().to_owned());
    } else if launch.history_default {
        args.push(OsString::from("--history-default"));
    }
    args.push(OsString::from("--local-reasoning"));
    if let Some(diagnostics) = &launch.diagnostics {
        args.push(OsString::from("--diagnostics-log"));
        args.push(diagnostics.as_os_str().to_owned());
    } else if launch.diagnostics_default {
        args.push(OsString::from("--diagnostics-default"));
    }
    args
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

fn load_tui_configuration(
    config: Option<String>,
    network_access: Option<bool>,
    base_config: Option<std::path::PathBuf>,
    config_overlays: Vec<std::path::PathBuf>,
) -> io::Result<LoadedConfiguration> {
    let (config, config_path) = match nxa_config::resolve_path(config.as_deref()) {
        Some(path) => match nxa_config::load(&path) {
            Ok(Some(config)) => (config, Some(path)),
            Ok(None) => (UserConfig::default_config(), Some(path)),
            Err(error) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid user configuration: {error}"),
                ));
            }
        },
        None => (UserConfig::default_config(), None),
    };
    let mut settings = nxa_config::load_settings(
        nxa_config::SettingsProfile::Tui,
        base_config.as_deref(),
        &config_overlays,
    )
    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    settings.override_tool_network(network_access);
    Ok(LoadedConfiguration {
        config,
        config_path,
        settings,
    })
}

fn session_config_from_loaded(loaded: &LoadedConfiguration) -> SessionConfig {
    let config = loaded.config().clone();
    let active_model = boot_model(&config);
    SessionConfig::local(
        shared_user_config(
            config,
            loaded.config_path().map(std::path::Path::to_path_buf),
        ),
        loaded.settings().clone(),
        active_model,
    )
}

/// Same contract as [`load_session_config`] with the resolved path supplied
/// directly, so both the missing-file and invalid-file branches are testable
/// without mutating the process environment.
#[cfg(all(test, feature = "in-process"))]
fn session_config_at(path: Option<std::path::PathBuf>) -> io::Result<SessionConfig> {
    let loaded = load_tui_configuration(
        path.map(|path| path.display().to_string()),
        None,
        None,
        Vec::new(),
    )?;
    Ok(session_config_from_loaded(&loaded))
}

/// Project directory for the header: the working directory this process
/// was launched in, which is also the default root real tools are jailed
/// to. Canonicalized so symlinked launches display the real location.
fn session_project_dir() -> Option<String> {
    project_dir_from(std::env::current_dir())
}

/// Pure half of [`session_project_dir`]: canonicalize when possible, fall
/// back to the raw directory (a deleted cwd still displays), or `None`
/// when there is no directory or it is not representable text.
fn project_dir_from(current: io::Result<std::path::PathBuf>) -> Option<String> {
    let dir = current.ok()?;
    std::fs::canonicalize(&dir)
        .unwrap_or(dir)
        .to_str()
        .map(str::to_owned)
}

/// Boot model: the most recently used model, else the first favourite, else
/// the first configured model, else nothing (provider-dependent work then
/// reports not-ready).
fn boot_model(config: &UserConfig) -> Option<String> {
    config.boot_model_id().map(str::to_owned)
}

/// Rebuilds a presentation-only document from a stdio child's safe snapshot.
/// Provider routing details are deliberately absent from the wire; the
/// placeholder values below are never used to resolve a provider because
/// every run still belongs to the child. The returned document has no write
/// path, so a local write can never replace the child's file.
fn config_from_snapshot(snapshot: &nxa_wire::ConfigSnapshot) -> Option<UserConfig> {
    let mut config = UserConfig::default_config();
    for provider in &snapshot.providers {
        let default_model = snapshot
            .models
            .iter()
            .find(|model| model.provider == provider.id)
            .map_or_else(|| provider.id.clone(), |model| model.name.clone());
        let mut profile = ProviderProfile::new(
            provider.id.clone(),
            provider.display_name.clone(),
            AdapterKind::Direct,
            None,
            CredentialRef::env_var("NXA_TUI_SNAPSHOT_KEY").ok()?,
            default_model,
        )
        .ok()?;
        profile.enabled = provider.enabled;
        config.add_provider(profile).ok()?;
    }
    for model in &snapshot.models {
        let mut entry =
            ModelEntry::new(model.id.clone(), model.provider.clone(), model.name.clone()).ok()?;
        entry.context_window_tokens = model.context_window_tokens;
        entry.max_output_tokens = model.max_output_tokens;
        entry.task_reasoning_effort = model
            .task_reasoning_effort
            .as_deref()
            .and_then(snapshot_reasoning_effort);
        config.add_model(entry).ok()?;
    }
    for favourite in &snapshot.favourites {
        config.add_favourite(favourite).ok()?;
    }
    // Stored order is most-recent-first; replay oldest-first so admission
    // yields the same order as the snapshot.
    for id in snapshot.recent.iter().rev() {
        config.record_use(id).ok()?;
    }
    for mode in &snapshot.modes {
        config
            .add_mode(AgentMode::custom(mode.id.clone(), mode.label.clone(), mode.read_only).ok()?)
            .ok()?;
    }
    if let Some(default_mode) = &snapshot.default_mode {
        config.set_default_mode(default_mode).ok()?;
    }
    config.set_show_reasoning(snapshot.show_reasoning);
    Some(config)
}

fn snapshot_reasoning_effort(effort: &str) -> Option<nxa_core::ReasoningEffort> {
    match effort {
        "none" => Some(nxa_core::ReasoningEffort::Disabled),
        "low" => Some(nxa_core::ReasoningEffort::Low),
        _ => None,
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

/// Parses the supported project, permission, and help flags.
/// Unknown flags and bare words are usage errors.
fn parse_startup_args_for(argv: &[String], entry: EntryPoint) -> StartupAction {
    let mut network_access = None;
    let mut tools_root: Option<std::path::PathBuf> = None;
    let mut strict_tools = false;
    let mut permission_mode = None;
    let mut execution = ExecutionMode::Local;
    let mut execution_set = false;
    let allow_in_process = entry == EntryPoint::Standalone && cfg!(feature = "in-process");
    let mut backend = if allow_in_process {
        BackendMode::InProcess
    } else {
        BackendMode::Stdio
    };
    let mut backend_set = false;
    let mut gateway_image = None;
    let mut workload_image = None;
    let mut base_config = None;
    let mut config_overlays = Vec::new();
    let mut check_config = false;
    let mut print_effective_config = false;
    let mut args = argv.iter().skip(1).peekable();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => return StartupAction::Help,
            "--strict-tools" => strict_tools = true,
            "--permission-mode" => {
                if permission_mode.is_some() {
                    return StartupAction::Usage;
                }
                let Some(mode) = args.next().and_then(|value| PermissionMode::parse(value)) else {
                    return StartupAction::Usage;
                };
                permission_mode = Some(mode);
            }
            "--network" => {
                if network_access.is_some() {
                    return StartupAction::Usage;
                }
                let Some(enabled) = args
                    .next()
                    .and_then(|value| nxa_config::parse_tool_network(value))
                else {
                    return StartupAction::Usage;
                };
                network_access = Some(enabled);
            }
            "--execution" | "--run" => {
                if execution_set {
                    return StartupAction::Usage;
                }
                execution_set = true;
                execution = match args.next().map(String::as_str) {
                    Some("local") => ExecutionMode::Local,
                    Some("container") => ExecutionMode::Container,
                    _ => return StartupAction::Usage,
                };
            }
            "--backend" => {
                if backend_set {
                    return StartupAction::Usage;
                }
                backend_set = true;
                backend = match args.next().map(String::as_str) {
                    Some("in-process") | Some("inprocess") if allow_in_process => {
                        BackendMode::InProcess
                    }
                    Some("stdio") => BackendMode::Stdio,
                    _ => return StartupAction::Usage,
                };
            }
            "--gateway-image" => {
                if gateway_image.is_some() {
                    return StartupAction::Usage;
                }
                gateway_image = match args.next() {
                    Some(value) if !value.is_empty() => Some(value.clone()),
                    _ => return StartupAction::Usage,
                };
            }
            "--container-image" => {
                if workload_image.is_some() {
                    return StartupAction::Usage;
                }
                workload_image = match args.next() {
                    Some(value) if !value.is_empty() => Some(value.clone()),
                    _ => return StartupAction::Usage,
                };
            }
            "--base-config" => {
                if base_config.is_some() {
                    return StartupAction::Usage;
                }
                base_config = match args.next() {
                    Some(value) if !value.is_empty() && !value.starts_with("--") => {
                        Some(std::path::PathBuf::from(value))
                    }
                    _ => return StartupAction::Usage,
                };
            }
            "--config-overlay" => match args.next() {
                Some(value) if !value.is_empty() && !value.starts_with("--") => {
                    config_overlays.push(std::path::PathBuf::from(value));
                }
                _ => return StartupAction::Usage,
            },
            "--check-config" => check_config = true,
            "--print-effective-config" => print_effective_config = true,
            "--tools-root" => match args.next() {
                Some(value) if !value.is_empty() => {
                    tools_root = Some(std::path::PathBuf::from(value));
                }
                _ => return StartupAction::Usage,
            },
            _ => return StartupAction::Usage,
        }
    }
    StartupAction::Run(StartupArgs {
        network_access,
        tools_root,
        strict_tools,
        permission_mode,
        execution,
        execution_set,
        backend,
        gateway_image,
        workload_image,
        base_config,
        config_overlays,
        check_config,
        print_effective_config,
    })
}

#[cfg(all(test, feature = "in-process"))]
fn parse_startup_args(argv: &[String]) -> StartupAction {
    parse_startup_args_for(argv, EntryPoint::Standalone)
}

/// Prints actionable help or a concise invalid-argument diagnostic.
/// Keeping the exit separate from parsing makes rejection paths testable.
fn startup_usage(help: bool, entry: EntryPoint) -> ! {
    let (name, backend, container) = match entry {
        EntryPoint::Standalone => (
            "nxa-tui",
            if cfg!(feature = "in-process") {
                "  --backend stdio     Run through the sibling nxa-headless child (default: in-process)"
            } else {
                "  --backend stdio     Default: run through the sibling nxa-headless child"
            },
            if cfg!(feature = "in-process") {
                concat!(
                    "  For --backend stdio, build the paired nxa-headless with --features container.\n",
                    "  For in-process execution: cargo build -p nxa-tui --features container\n",
                    "  Example: cargo run -p nxa-tui --features container -- --execution container\n",
                    "           --tools-root \"$PWD\" --gateway-image GATEWAY --container-image WORKLOAD\n",
                )
            } else {
                "  Container sessions require the paired nxa-headless with --features container.\n"
            },
        ),
        EntryPoint::Multicall => (
            "nxa tui",
            "  --backend stdio     Default: run through this executable's Headless subcommand",
            "  Container sessions require an nxa-cli build with --features container.\n",
        ),
    };
    let text = format!(
        concat!(
            "Usage: {} [OPTIONS]\n\n",
            "Modes:\n",
            "  --execution <MODE>  Select local (default) or container execution\n",
            "  --network <MODE>    Tool network enabled (default) or disabled; providers unaffected\n",
            "  --run <MODE>        Alias for --execution\n\n",
            "Workspace and tools:\n",
            "  --tools-root <PATH> Workspace jail; defaults to the current directory\n",
            "  --strict-tools      Use the strict jailed-tools policy\n",
            "  --permission-mode <MODE>  Local tools: strict, development, or unrestricted\n\n",
            "Operational settings:\n",
            "  --base-config <PATH>       Replace the optional system base file\n",
            "  --config-overlay <PATH>    Apply a partial overlay (repeatable)\n",
            "  --check-config             Validate configuration and exit\n",
            "  --print-effective-config   Print resolved runtime settings and exit\n\n",
            "Container images:\n",
            "  --gateway-image <IMAGE>    Gateway image (overrides configured image)\n",
            "  --container-image <IMAGE>  Workload image (overrides configured image)\n\n",
            "Other:\n",
            "{}\n",
            "  -h, --help          Print this help\n\n",
            "Behavior:\n",
            "  Run :connect to choose Free or configure a provider.\n",
            "  Local mode is default.\n",
            "  Container mode is experimental, needs both images (flags or user config)\n",
            "  and a workspace. It does not establish isolation.\n",
            "{}",
            "  Images must already be available locally; startup does not pull them.\n",
            "  See QUICKSTART.md and docs/design/11-container-execution.md.\n\n",
            "{}\n",
        ),
        name,
        backend,
        container,
        if entry == EntryPoint::Multicall || !cfg!(feature = "in-process") {
            ""
        } else if cfg!(feature = "container") {
            "In-process container support: enabled in this build."
        } else {
            "In-process container support: disabled in this build."
        }
    );
    if help {
        print!("{text}");
        std::process::exit(0);
    }
    eprintln!("Invalid command-line arguments.\n\n{text}");
    std::process::exit(2);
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

/// Applies a child-reported workspace to the header. Older children omit it
/// and keep the TUI process directory.
fn apply_backend_workspace(front: &mut Frontend, backend: &InProcessBackend) {
    if let Some(root) = backend.reported_workspace_root() {
        front.apply_workspace_root(root.as_deref());
    }
}

/// Mirrors every capability this child advertises onto one frontend. Older
/// children keep the local Skills, completion, configuration and restore
/// behavior because the corresponding client stays `None`.
fn attach_backend_capabilities(front: &mut Frontend, backend: &InProcessBackend) {
    front.backend_is_stdio = backend.is_stdio();
    front.stdio_submit_model = backend.supports_submit_model();
    front.stdio_config = backend.config_client();
    front.stdio_skills = backend.skills_catalog_client();
    front.stdio_path_completion = backend.project_complete_client();
    front.execution_report = backend.reported_execution_report();
    apply_backend_workspace(front, backend);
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

fn completeness_warning(completeness: SnapshotCompleteness) -> Option<&'static str> {
    match completeness {
        SnapshotCompleteness::Clean => None,
        SnapshotCompleteness::Truncated => {
            Some("runtime content was truncated; transcript may be incomplete")
        }
        SnapshotCompleteness::Unknown => {
            Some("runtime content completeness is unknown; transcript may be incomplete")
        }
    }
}

fn closed_stream_outcome(front: &Frontend) -> (io::Result<()>, Option<&'static str>) {
    let Some(run) = front.merger.active_run() else {
        return (Ok(()), None);
    };
    if !front.merger.is_finalized() {
        return (
            Err(io::Error::other(
                "event stream closed before the run reached a terminal outcome; runtime content completeness is unknown; transcript may be incomplete",
            )),
            None,
        );
    }
    let completeness = if front.checked_run.as_ref() == Some(run) {
        front.snapshot_completeness
    } else {
        SnapshotCompleteness::Unknown
    };
    (Ok(()), completeness_warning(completeness))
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

fn permission_mode_policy_text(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::Strict => {
            "permission_mode=strict (project-jailed reads; writes/exec require approval; sandbox required)"
        }
        PermissionMode::Development => {
            "permission_mode=development (automatic project/temp writes and sandboxed exec; external paths require approval)"
        }
        PermissionMode::Unrestricted => {
            "permission_mode=unrestricted (native file access and commands without sandbox or approvals)"
        }
    }
}

fn execution_report_policy_text(
    report: Option<ExecutionReport>,
    tools_root: Option<&Path>,
) -> String {
    match report {
        None => "execution report unavailable (unknown)".to_owned(),
        Some(ExecutionReport::None) => "workspace tools disabled".to_owned(),
        Some(ExecutionReport::Container) => match tools_root {
            Some(root) => format!(
                "UNVALIDATED container tools at {} (workspace is writable; isolation is not established)",
                root.display()
            ),
            None => "UNVALIDATED container tools (workspace unavailable)".to_owned(),
        },
        Some(report) => match report_permission_mode(report) {
            Some(mode) => match tools_root {
                Some(root) => format!(
                    "real file tools + exec at {}; {}",
                    root.display(),
                    permission_mode_policy_text(mode)
                ),
                None => "local tools unavailable (workspace unavailable)".to_owned(),
            },
            None => "execution report unavailable (unknown)".to_owned(),
        },
    }
}

impl Frontend {
    fn new(session: SessionId) -> Self {
        Self {
            state: AppState::new(),
            prompts: prompts::Prompts::default(),
            #[cfg(feature = "session-tasks-internal")]
            tasks: tasks::View::default(),
            focus: Focus::Composer,
            session,
            merger: EventMerger::new(),
            checked_run: None,
            snapshot_completeness: SnapshotCompleteness::Unknown,
            terminal_outcome: None,
            incomplete_run_seen: false,
            close_warning: None,
            request_counter: 0,
            live_approval: None,
            reported_gaps: 0,
            rejected_reported: false,
            state_rejected: 0,
            state_rejected_reported: false,
            user_config: shared_user_config(UserConfig::default_config(), None),
            active_model: None,
            run_models: HashMap::new(),
            selection: None,
            execution: ExecutionMode::Local,
            execution_report: None,
            backend_is_stdio: false,
            stdio_submit_model: false,
            stdio_config: None,
            stdio_skills: None,
            stdio_path_completion: None,
            completion_generation: 0,
            pending_completion: None,
            stdio_model_notice_shown: false,
            #[cfg(not(feature = "in-process"))]
            completion_unavailable_noticed: false,
            pending_session_cmds: Vec::new(),
            catalog: None,
            connect: None,
            free_alternatives: Vec::new(),
            draft_skill: None,
            storage_busy: false,
            pointer_press: None,
            g_pending: false,
            clipboard_writer: yank_to_clipboard,
            tool_network_access: true,
        }
    }

    /// Builds a frontend over the already-loaded startup configuration, so
    /// the interactive and headless paths share one load and one document.
    fn with_config(session: SessionId, config: SessionConfig) -> Self {
        let execution_report = Some(backend::session_execution_report(&config));
        let mut front = Self {
            user_config: config.user_config,
            active_model: config.active_model,
            run_models: HashMap::new(),
            tool_network_access: config.settings.tools().network_access,
            execution_report,
            ..Self::new(session)
        };
        front
            .state
            .set_settings(config.settings.tui().clone())
            .expect("validated startup preferences");
        let show_reasoning = front.config_snapshot().show_reasoning();
        front.state.set_reasoning_visible(show_reasoning);
        front.sync_model_display();
        // Composer modes: built-ins first, then configuration customs, with
        // the configured default (or `build`) selected.
        let mut modes = vec![AgentMode::plan(), AgentMode::build()];
        let user_config = front.config_snapshot();
        modes.extend(user_config.modes().iter().cloned());
        front.state.set_modes(modes, user_config.default_mode());
        if let Some(dir) = session_project_dir() {
            front.state.set_project_dir(dir);
        }
        front
    }

    fn config_snapshot(&self) -> UserConfig {
        user_config_snapshot(&self.user_config)
    }

    /// Replaces the header workspace with the backend-reported root. A child
    /// that reports no root must not keep the TUI process directory.
    fn apply_workspace_root(&mut self, root: Option<&str>) {
        match root {
            Some(root) => self.state.set_project_dir(root),
            None => self.state.clear_project_dir(),
        }
    }

    /// Replaces the presentation document with the child's safe snapshot.
    /// `boot` also re-derives the startup model, which is only correct when
    /// the snapshot arrives at startup; later replies must not move the
    /// user's current selection.
    fn use_config_snapshot(&mut self, snapshot: nxa_wire::ConfigSnapshot, boot: bool) {
        let Some(config) = config_from_snapshot(&snapshot) else {
            self.state
                .notice("stdio backend returned an invalid configuration snapshot");
            return;
        };
        if boot {
            self.active_model = boot_model(&config);
        }
        let show_reasoning = config.show_reasoning();
        let mut modes = vec![AgentMode::plan(), AgentMode::build()];
        modes.extend(config.modes().iter().cloned());
        let default_mode = config.default_mode().map(str::to_owned);
        *self
            .user_config
            .lock()
            .expect("user configuration lockable") = UserConfigDocument { config, path: None };
        self.state.set_reasoning_visible(show_reasoning);
        self.state.set_modes(modes, default_mode.as_deref());
        self.sync_model_display();
        self.sync_live_binding();
    }

    /// Mirrors the current document and selection into the runtime's shared
    /// selection, so the next run resolves what the header shows. No-op
    /// without a production handle (unit tests).
    fn sync_live_binding(&mut self) {
        let config = self.config_snapshot();
        if let Some(selection) = &self.selection {
            selection.sync(config, self.active_model.clone());
        }
    }

    /// Freezes the current provider/model choice before dispatch. The
    /// provider consumes this snapshot on its first call for the run.
    fn prepare_run_selection(&mut self) -> bool {
        self.selection
            .as_ref()
            .is_some_and(RunSelection::prepare_run)
    }

    fn clear_unaccepted_selection(&mut self, owns_pending: bool) {
        if let Some(selection) = &self.selection {
            selection.clear_unaccepted(owns_pending);
        }
    }

    fn bind_pending_selection(&mut self, run: &RunId) {
        if let Some(selection) = &self.selection {
            selection.bind_pending(run);
        }
    }

    fn clear_unconsumed_selection(&mut self, run: &RunId) {
        if let Some(selection) = &self.selection {
            selection.clear_unconsumed(run);
        }
    }

    async fn clear_finalized_pending_selection(&mut self, backend: &BackendSession) {
        let run = self
            .selection
            .as_ref()
            .and_then(RunSelection::pending_run_id);
        let Some(run) = run else {
            return;
        };
        let command = GetSnapshotCommand {
            request: self.next_request(),
            run: run.clone(),
        };
        let (_, snapshot) = backend.get_snapshot(command).await;
        if snapshot.is_some_and(|snapshot| snapshot.lifecycle() != nxa_core::RunLifecycle::Active) {
            self.clear_unconsumed_selection(&run);
        }
    }

    /// Attaches the slot's shared selection, syncs it, and reports the
    /// resolved wiring to the transcript. Production slots call this once,
    /// right after [`Frontend::with_config`].
    fn attach_live(
        &mut self,
        selection: RunSelection,
        tools_root: Option<&std::path::Path>,
        execution: ExecutionMode,
    ) {
        self.execution = execution;
        self.selection = Some(selection);
        self.sync_live_binding();
        let message = {
            let selection = self.selection.as_ref().expect("selection attached");
            let provider = selection.provider_notice();
            let tools = execution_report_policy_text(self.execution_report, tools_root);
            let mut notice = format!("wiring: {provider}; {tools}");
            if tools_root.is_some() {
                match (self.execution_report, self.tool_network_access) {
                    (Some(ExecutionReport::Strict), true)
                    | (Some(ExecutionReport::Development), true) => {
                        notice.push_str("; tool network enabled (host reachability)")
                    }
                    (Some(ExecutionReport::Container), true) => notice
                        .push_str("; tool network enabled (experimental public-egress gateway)"),
                    (Some(ExecutionReport::Unrestricted), true) => {
                        notice.push_str("; tool network enabled (OS networking permissions)")
                    }
                    (
                        Some(
                            ExecutionReport::Container
                            | ExecutionReport::Strict
                            | ExecutionReport::Development
                            | ExecutionReport::Unrestricted,
                        ),
                        false,
                    ) => notice.push_str("; tool network disabled (providers unaffected)"),
                    _ => {}
                }
            }
            notice
        };
        self.state.notice(&message);
    }

    /// Advances the active model through the configured models in admission
    /// order, wrapping at the end. With nothing configured this reports that
    /// fact and changes nothing: cycling an empty list must not clear or
    /// invent a selection.
    fn cycle_model(&mut self) {
        let config = self.config_snapshot();
        let ids: Vec<&str> = config
            .models()
            .iter()
            .map(|entry| entry.id.as_str())
            .collect();
        if ids.is_empty() {
            self.state.notice("no configured models");
            return;
        }
        let next = match self
            .active_model
            .as_deref()
            .and_then(|current| ids.iter().position(|id| *id == current))
        {
            Some(index) => ids[(index + 1) % ids.len()],
            // No usable selection yet: start at the first configured model.
            None => ids[0],
        };
        self.active_model = Some(next.to_owned());
        self.state.notice(&format!("model: {next}"));
        self.note_stdio_model_change();
        self.sync_model_display();
        self.sync_live_binding();
    }

    /// A model switch during a stdio conversation applies to the next run
    /// when the child supports per-run selection. Only an older child that
    /// binds at `session.create` needs the static limitation notice.
    fn note_stdio_model_change(&mut self) {
        if self.backend_is_stdio && !self.stdio_submit_model && !self.stdio_model_notice_shown {
            self.stdio_model_notice_shown = true;
            self.state
                .notice("stdio backend: model changes apply to the next new conversation");
        }
    }

    /// Selects exactly the named configured model, mirroring it into the
    /// display and live binding. Unknown ids report the available list and
    /// change nothing: a failed switch never invents or clears a selection.
    fn select_model(&mut self, name: &str) {
        let config = self.config_snapshot();
        if config.model(name).is_some() {
            self.active_model = Some(name.to_owned());
            self.sync_model_display();
            self.sync_live_binding();
            self.state.notice(&format!("model: {name}"));
            self.note_stdio_model_change();
        } else {
            let mut ids: Vec<&str> = config
                .models()
                .iter()
                .map(|entry| entry.id.as_str())
                .collect();
            ids.sort_unstable();
            if ids.is_empty() {
                self.state.notice("unknown model (no configured models)");
            } else {
                self.state
                    .notice(&format!("unknown model: available: {}", ids.join(", ")));
            }
        }
    }

    /// Opens the searchable model picker over the configured models, or
    /// reports that nothing is configured. Shared by bare `:model` and `:m`.
    fn open_model_picker(&mut self) {
        let config = self.config_snapshot();
        let choices: Vec<ModelChoice> = config
            .models()
            .iter()
            .map(|entry| ModelChoice {
                id: entry.id.clone(),
                provider: entry.provider.clone(),
            })
            .collect();
        if choices.is_empty() {
            self.state.notice("no configured models");
        } else {
            self.state.open_model_picker(choices);
        }
    }

    fn refresh_command_completions(&mut self) {
        let Some(input) = self.state.command_line() else {
            self.state.clear_completions();
            return;
        };
        let mut candidates: Vec<(String, String)> = vec![
            (
                "help".into(),
                "Show desktop commands and keyboard help".into(),
            ),
            ("m".into(), "Open the model picker".into()),
            ("model".into(), "Select or inspect the active model".into()),
            ("connect".into(), "Connect a provider".into()),
            (
                "usage".into(),
                "Show observed input/output token usage".into(),
            ),
            ("session".into(), "Show or manage local sessions".into()),
            ("skills".into(), "List or preview local Skills".into()),
            ("q".into(), "Quit the TUI".into()),
            ("quit".into(), "Quit the TUI".into()),
            ("queue".into(), "Review waiting prompts".into()),
            ("queue resume".into(), "Resume waiting prompts".into()),
            ("queue clear".into(), "Remove all waiting prompts".into()),
            #[cfg(feature = "session-tasks-internal")]
            ("tasks".into(), "Inspect or stop background commands".into()),
            ("s".into(), "List sessions".into()),
        ];
        if input.starts_with("model ") {
            candidates.clear();
            candidates.push((
                "model set ".into(),
                "Set an exact configured model ID".into(),
            ));
            if let Some(prefix) = input.strip_prefix("model set ") {
                candidates.extend(
                    self.config_snapshot()
                        .models()
                        .iter()
                        .map(|model| {
                            (
                                format!("model set {}", model.id),
                                format!("Use model from {}", model.provider),
                            )
                        })
                        .filter(|(candidate, _)| {
                            candidate.starts_with(&format!("model set {prefix}"))
                        }),
                );
            }
        } else if input == "s" {
            candidates = vec![
                ("s".into(), "List sessions".into()),
                ("session".into(), "Show or manage local sessions".into()),
            ];
        } else if input.starts_with("session ") {
            candidates = vec![
                (
                    "session new".into(),
                    "Create and switch to a new session".into(),
                ),
                ("session list".into(), "List available sessions".into()),
                (
                    "session delete ".into(),
                    "Delete an old saved session".into(),
                ),
                (
                    "session restore ".into(),
                    "Restore a saved session by ID".into(),
                ),
                (
                    "session switch ".into(),
                    "Switch to a session by index or ID".into(),
                ),
                ("session help".into(), "Show session command usage".into()),
                ("session usage".into(), "Show session command usage".into()),
            ];
        }
        candidates.retain(|(candidate, _)| candidate.starts_with(input));
        self.state.set_completion_items(
            candidates
                .into_iter()
                .map(|(insert, info)| CompletionItem {
                    label: insert.clone(),
                    insert,
                    info,
                })
                .collect(),
        );
    }

    fn refresh_file_completions(&mut self) {
        let Some((_, _, query)) = self.state.composer_at_token() else {
            self.cancel_file_completions();
            return;
        };
        if let Some(client) = self.stdio_path_completion.clone() {
            if self.state.project_dir().is_none() {
                self.cancel_file_completions();
                return;
            }
            self.completion_generation = self.completion_generation.wrapping_add(1);
            let generation = self.completion_generation;
            let (sender, receiver) = tokio::sync::oneshot::channel();
            let Ok(handle) = tokio::runtime::Handle::try_current() else {
                // Production stdio slots always run inside the frontend
                // runtime; without one, never fall back to a local scan.
                self.pending_completion = None;
                return;
            };
            let request_query = query.clone();
            handle.spawn(async move {
                let result = client
                    .complete_paths(&request_query, nxa_core::PROJECT_COMPLETION_MAX_RESULTS)
                    .await;
                let _ = sender.send(result);
            });
            self.pending_completion = Some(PendingCompletion {
                generation,
                query,
                receiver,
            });
            return;
        }
        let Some(root) = self.state.project_dir() else {
            self.state.clear_completions();
            return;
        };
        #[cfg(feature = "in-process")]
        {
            let completion = nxa_tui_local::find_project_paths(std::path::Path::new(root), &query);
            self.apply_completion_paths(completion);
        }
        #[cfg(not(feature = "in-process"))]
        {
            let _ = root;
            self.state.clear_completions();
            if !self.completion_unavailable_noticed {
                self.completion_unavailable_noticed = true;
                self.state.notice(
                    "Path completion requires a paired nxa-headless with the project-complete capability",
                );
            }
        }
    }

    /// Drops any in-flight child completion and the visible candidates.
    fn cancel_file_completions(&mut self) {
        self.completion_generation = self.completion_generation.wrapping_add(1);
        self.pending_completion = None;
        self.state.clear_completions();
    }

    /// Polls the in-flight child completion without blocking input. A reply
    /// for an older generation or prefix is ignored.
    fn poll_file_completions(&mut self) -> bool {
        let Some(pending) = self.pending_completion.as_mut() else {
            return false;
        };
        match pending.receiver.try_recv() {
            Ok(Ok(completion)) => {
                let generation = pending.generation;
                let query = pending.query.clone();
                self.pending_completion = None;
                let current_query = self.state.composer_at_token().map(|(_, _, query)| query);
                if generation != self.completion_generation
                    || current_query.as_deref() != Some(query.as_str())
                {
                    return false;
                }
                self.apply_completion_paths(completion.paths);
                true
            }
            Ok(Err(_)) => {
                self.pending_completion = None;
                self.state.clear_completions();
                true
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => false,
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                self.pending_completion = None;
                false
            }
        }
    }

    fn apply_completion_paths(&mut self, paths: Vec<String>) {
        self.state.set_completion_items(
            paths
                .into_iter()
                .map(|path| CompletionItem {
                    info: if path.ends_with('/') {
                        "Directory · continue path".to_owned()
                    } else {
                        "Project file · reference only".to_owned()
                    },
                    label: path.clone(),
                    insert: path,
                })
                .collect(),
        );
    }

    fn accept_completion(&mut self) {
        let Some(candidate) = self
            .state
            .selected_completion()
            .map(|candidate| candidate.insert.clone())
        else {
            return;
        };
        if self.state.command_line().is_none()
            && let Some((start, end, _)) = self.state.composer_at_token()
        {
            self.state.complete_composer_token(start, end, &candidate);
            return;
        }
        self.state.set_command_line(candidate);
        self.state.clear_completions();
    }

    /// Mirrors the selected model (and its provider, when the id still
    /// resolves) into presentation state. Unknown ids clear the display
    /// instead of showing a stale name.
    fn sync_model_display(&mut self) {
        let config = self.config_snapshot();
        let display = self.active_model.as_deref().and_then(|id| {
            if let Some((source, name)) = nxa_config::presets::free_model(id) {
                return Some((name.to_owned(), format!("Free · {}", source.name)));
            }
            config
                .model(id)
                .map(|entry| (id.to_owned(), entry.provider.clone()))
        });
        match display {
            Some((model, provider)) => {
                self.state.set_active_model(Some(model), Some(provider));
            }
            None => self.state.set_active_model(None, None),
        }
    }

    /// Records the active model as recently used and writes the document
    /// back. Called when a run reaches its terminal outcome, so the recents
    /// list reflects runs that actually ran.
    ///
    /// Every failure here is a transcript notice: the model list is a
    /// convenience, so a document that cannot be read back or written must
    /// never take down a session that already produced its output. A failed
    /// save keeps the recorded use in memory; an invalid or unreadable
    /// document is reported without replacing it.
    fn record_model_use(&mut self, run: &RunId) {
        let Some(id) = self.run_models.remove(run) else {
            return;
        };
        if nxa_config::presets::free_model(&id).is_some() {
            return;
        }
        if let Some(config) = self.stdio_config.clone() {
            match config.record_use(&id) {
                Ok(snapshot) => self.use_config_snapshot(snapshot, false),
                Err(error) => {
                    if let Some(snapshot) = error.snapshot {
                        self.use_config_snapshot(*snapshot, false);
                    }
                    if error.kind == ConfigOpFailureKind::SaveFailed {
                        self.state.notice("config save failed");
                    }
                }
            }
            return;
        }
        #[cfg(not(feature = "in-process"))]
        {
            self.state.notice(
                "Saving model use requires a paired nxa-headless with the config capability",
            );
        }
        #[cfg(feature = "in-process")]
        {
            let save_failed = {
                let mut document = self
                    .user_config
                    .lock()
                    .expect("user configuration lockable");
                if document.config.model(&id).is_none() {
                    return;
                }
                // Keep mutation and writeback serialized so concurrent terminal
                // outcomes cannot persist stale snapshots over one another.
                match document.path.clone() {
                    None => document.config.record_use(&id).is_err(),
                    Some(path) => {
                        update_config(&path, &mut document.config, |fresh| fresh.record_use(&id))
                            .is_err()
                    }
                }
            };
            if save_failed {
                self.state.notice("config save failed");
            }
        }
    }

    fn toggle_reasoning(&mut self) {
        let show = !self.state.reasoning_visible();
        self.state.set_reasoning_visible(show);
        if let Some(config) = self.stdio_config.clone() {
            match config.set_show_reasoning(show) {
                Ok(snapshot) => self.use_config_snapshot(snapshot, false),
                Err(error) => {
                    if let Some(snapshot) = error.snapshot {
                        self.use_config_snapshot(*snapshot, false);
                    }
                    self.state
                        .notice("reasoning visibility changed; config save failed");
                    return;
                }
            }
            self.state.notice(if show {
                "reasoning expanded · Ctrl+R folds"
            } else {
                "reasoning folded · Ctrl+R expands"
            });
            return;
        }
        #[cfg(not(feature = "in-process"))]
        {
            self.state.notice(
                "Reasoning settings require a paired nxa-headless with the config capability",
            );
        }
        #[cfg(feature = "in-process")]
        {
            let save_failed = {
                let mut document = self
                    .user_config
                    .lock()
                    .expect("user configuration lockable");
                match document.path.clone() {
                    None => {
                        document.config.set_show_reasoning(show);
                        false
                    }
                    Some(path) => update_config(&path, &mut document.config, |fresh| {
                        fresh.set_show_reasoning(show);
                        Ok::<(), nxa_config::ConfigError>(())
                    })
                    .is_err(),
                }
            };
            self.state.notice(if save_failed {
                "reasoning visibility changed; config save failed"
            } else if show {
                "reasoning expanded · Ctrl+R folds"
            } else {
                "reasoning folded · Ctrl+R expands"
            });
        }
    }

    fn next_request(&mut self) -> RequestId {
        self.request_counter += 1;
        RequestId::new(format!("req-tui-{}", self.request_counter))
            .expect("counter request id is valid")
    }

    /// Takes queued session intents in recording order, clearing the queue
    /// so each executes exactly once.
    fn take_session_cmds(&mut self) -> Vec<SessionArgs> {
        std::mem::take(&mut self.pending_session_cmds)
    }

    /// Adopts the accepted submit reply before any event is merged. `Busy`
    /// and rejected replies adopt nothing; the caller keeps the draft.
    fn adopt_accepted(&mut self, reply: &CommandResponse) -> bool {
        if reply.reply() != CommandReply::Accepted {
            return false;
        }
        if let Some(run) = reply.run() {
            self.merger.adopt(run);
        }
        true
    }

    async fn check_finalized(&mut self, backend: &BackendSession) -> bool {
        if !self.merger.is_finalized() {
            return false;
        }
        let Some(run) = self.merger.active_run().cloned() else {
            return false;
        };
        if self.checked_run.as_ref() == Some(&run) {
            return false;
        }
        let command = GetSnapshotCommand {
            request: self.next_request(),
            run: run.clone(),
        };
        let result = tokio::time::timeout(SNAPSHOT_TIMEOUT, backend.get_snapshot(command)).await;
        self.snapshot_completeness = match result {
            Ok((reply, Some(snapshot)))
                if reply.reply() == CommandReply::Accepted
                    && reply.run() == Some(&run)
                    && snapshot.run() == &run
                    && snapshot.session() == &self.session
                    && self
                        .terminal_outcome
                        .as_ref()
                        .is_some_and(|(terminal_run, outcome)| {
                            terminal_run == &run
                                && snapshot.lifecycle() == RunLifecycle::Finalized(*outcome)
                        }) =>
            {
                if snapshot.is_content_truncated() {
                    self.state
                        .notice("runtime content was truncated; transcript may be incomplete");
                    SnapshotCompleteness::Truncated
                } else {
                    SnapshotCompleteness::Clean
                }
            }
            _ => {
                self.state.notice(
                    "runtime content completeness is unknown; transcript may be incomplete",
                );
                SnapshotCompleteness::Unknown
            }
        };
        self.incomplete_run_seen |= self.snapshot_completeness != SnapshotCompleteness::Clean;
        if backend.report_diagnostics_failure().await {
            self.state.notice(
                "local runtime diagnostic write failed; diagnostics may be missing (redirected stderr remains a fallback)",
            );
        }
        self.checked_run = Some(run);
        true
    }

    /// Applies merged events in order. Returns true when the terminal
    /// outcome was applied; the run is never reopened afterwards. A
    /// terminal outcome returns keyboard focus to the composer so the
    /// next task can be typed immediately. A newly arrived approval takes
    /// focus at once -- the card is modal, so its decision keys must work
    /// without Tab-hunting -- but later events never steal focus back
    /// once the user has deliberately moved away.
    fn apply_events(&mut self, events: impl IntoIterator<Item = RunEvent>) -> bool {
        let had_pending = self.state.pending_approval().is_some();
        for event in events {
            let terminal = event.is_terminal();
            self.note_approval(&event);
            if !self.state.apply_event(&event) {
                self.state_rejected += 1;
            } else if let EventPayload::UserSteered { request, .. } = event.payload() {
                self.prompts.consumed(request);
            } else if let EventPayload::RunFinished(finished) = event.payload() {
                self.terminal_outcome = Some((event.run().clone(), finished.outcome()));
                if self
                    .active_model
                    .as_deref()
                    .and_then(nxa_config::presets::free_model)
                    .is_some()
                    && self.run_models.get(event.run()) == self.active_model.as_ref()
                    && finished.error().is_some_and(|error| {
                        error.category() == nxa_core::ErrorCategory::RateLimited
                            || error.correlation().iter().any(|(k, v)| {
                                k == "http_status" && matches!(v.as_str(), "404" | "503")
                            })
                    })
                {
                    if let Some(next) = self.free_alternatives.pop() {
                        self.state
                            .notice(&format!("Free model unavailable. Next message: {next}"));
                        self.active_model = Some(next);
                        self.sync_model_display();
                        self.sync_live_binding();
                    } else {
                        self.state
                            .notice("Free unavailable. Retry later or use :connect.");
                    }
                }
            }
            if terminal {
                self.focus = Focus::Composer;
                self.state.clear_colon();
                // The run completed, so this model is genuinely "used":
                // record it before the notice history moves on.
                self.record_model_use(event.run());
                // A run can be cancelled or fail before its provider's first
                // call consumes the selection snapshot. Do not let that
                // abandoned identity leak into the next accepted run.
                self.clear_unconsumed_selection(event.run());
                return true;
            }
        }
        if !had_pending && self.state.pending_approval().is_some() {
            // A newly arrived approval takes keyboard focus at once; any
            // open dialog steps aside so its keys cannot shadow the
            // decision shortcuts.
            self.state.dismiss_overlay();
            self.state.clear_colon();
            self.focus = Focus::ApprovalCard;
        }
        false
    }

    /// Tracks the exact runtime approval identity from merged events; the
    /// presentation card is display-only and is never used to infer a target.
    fn note_approval(&mut self, event: &RunEvent) {
        match event.payload() {
            EventPayload::ApprovalRequired(notice) => {
                self.live_approval = Some((event.run().clone(), notice.clone()));
            }
            EventPayload::ToolFinished(info) => {
                if self
                    .live_approval
                    .as_ref()
                    .is_some_and(|(_, notice)| notice.call == info.call)
                {
                    self.live_approval = None;
                }
            }
            EventPayload::RunFinished(_) => self.live_approval = None,
            _ => {}
        }
    }

    /// Surfaces merge truncation and rejections as explicit, bounded notices
    /// instead of silently losing presentation content.
    fn report_merger(&mut self) {
        let gaps = self.merger.gaps();
        if gaps > self.reported_gaps {
            let delta = gaps - self.reported_gaps;
            self.reported_gaps = gaps;
            self.incomplete_run_seen = true;
            self.state.notice(&format!(
                "presentation gap: {delta} event(s) missing from the data channel"
            ));
        }
        if self.merger.rejected() > 0 && !self.rejected_reported {
            self.rejected_reported = true;
            self.state.notice(&format!(
                "{} old, duplicate, or post-terminal event(s) rejected",
                self.merger.rejected()
            ));
        }
        if self.state_rejected > 0 && !self.state_rejected_reported {
            self.state_rejected_reported = true;
            self.incomplete_run_seen = true;
            self.state.notice(&format!(
                "{} event(s) rejected by presentation state",
                self.state_rejected
            ));
        }
    }
}

/// One frontend loop step: a merged channel event, the persistent tick, or
/// both channels closed.
enum LoopStep {
    Event(Box<RunEvent>),
    Tick,
    Closed,
}

/// Waits for the next data/control event or the next tick. The interval is
/// borrowed so its deadline persists across iterations: continuously ready
/// events can delay a tick only until its scheduled instant, never restart
/// the wait.
async fn next_loop_step(
    interval: &mut tokio::time::Interval,
    data: &mut mpsc::Receiver<RunEvent>,
    control: &mut mpsc::Receiver<RunEvent>,
) -> LoopStep {
    // Closure is learned only from recv(): a closed receiver can still have
    // outstanding permits. These flags belong to this wait, so cancelling it
    // for input or switching sessions cannot transfer state to another stream.
    let mut data_done = false;
    let mut control_done = false;
    loop {
        if data_done && control_done {
            return LoopStep::Closed;
        }
        tokio::select! {
            biased;
            _ = interval.tick() => return LoopStep::Tick,
            result = async {
                tokio::select! {
                    event = data.recv(), if !data_done => (true, event),
                    event = control.recv(), if !control_done => (false, event),
                }
            } => match result {
                (_, Some(event)) => return LoopStep::Event(Box::new(event)),
                (true, None) => data_done = true,
                (false, None) => control_done = true,
            },
        }
    }
}

async fn next_interactive_step(
    interval: &mut tokio::time::Interval,
    input_interval: &mut tokio::time::Interval,
    data: &mut mpsc::Receiver<RunEvent>,
    control: &mut mpsc::Receiver<RunEvent>,
    input_ready: &mut InputReady,
) -> io::Result<Option<LoopStep>> {
    tokio::select! {
        step = next_loop_step(interval, data, control) => Ok(Some(step)),
        _ = input_interval.tick() => {
            input_ready.arm();
            Ok(None)
        },
        ready = input_ready.ready() => {
            ready?;
            input_ready.defer(input_interval);
            Ok(None)
        },
    }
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

/// Applies one mouse report. Wheel notches scroll the expanded approval
/// detail while it is open, else the conversation viewport; a left press
/// starts a drag selection (body rows or the composer draft), dragging
/// extends it, and release copies it to the clipboard. Focus is never moved
/// by the mouse. Returns true when state changed and a redraw is due.
/// Maps a terminal cell onto a body content position, if the cell sits
/// on one. Columns past the text width (scrollbar, margins) and rows over
/// hero, notice, or empty space yield `None` and never anchor. Terminal
/// columns are cells; the returned column is a character index into the
/// given window line, so CJK-wide glyphs map exactly.
fn body_hit(state: &AppState, lines: &[String], column: u16, row: u16) -> Option<(usize, usize)> {
    let geo = state.pointer_geometry();
    if column < geo.body_x || row < geo.body_y {
        return None;
    }
    let cell = (column as usize).saturating_sub(geo.body_x as usize);
    if cell >= geo.text_width.max(1) {
        return None;
    }
    let rel = (row as usize).saturating_sub(geo.body_y as usize);
    let index = rel.checked_sub(geo.content_offset)?;
    if index >= geo.content_len {
        return None;
    }
    let line = lines.get(index).map(String::as_str).unwrap_or("");
    Some((index, cell_to_char_col(line, cell)))
}

/// Fresh window rows for hit mapping: the same window the renderer drew;
// heights are cached so this never re-measures history.
fn window_lines(state: &AppState) -> Vec<String> {
    state
        .visible_lines(state.viewport_width(), state.viewport_height())
        .lines
}

/// Maps a terminal cell onto a composer draft character offset, if the
/// cell sits on a draft row. Columns clamp to the line end; rows past
/// the last draft line yield `None`.
fn composer_hit(state: &AppState, column: u16, row: u16) -> Option<usize> {
    let geo = state.pointer_geometry();
    let rel_row = (row as usize).saturating_sub((geo.composer_y + 1) as usize);
    if rel_row >= geo.composer_rows.max(1) {
        return None;
    }
    let cell =
        (column as usize).saturating_sub((geo.composer_x + 1) as usize) + geo.composer_scroll_x;
    let mut offset = 0usize;
    for (index, line) in state.composer().lines().enumerate() {
        if index == rel_row + geo.composer_scroll_y {
            return Some(offset + cell_to_char_col(line, cell));
        }
        offset += line.chars().count() + 1;
    }
    // A trailing-newline draft has one more (empty) visual row.
    (rel_row + geo.composer_scroll_y == state.composer().lines().count()).then_some(offset)
}

/// Yank text is the exact visible selection: window rows as drawn for
/// the body, the draft substring for the composer.
fn selection_text(state: &AppState) -> Option<String> {
    match state.text_selection() {
        Some(TextSelection::Composer { .. }) => state.composer_selection_text(),
        Some(TextSelection::Body { .. }) => {
            let viewport = (state.viewport_width(), state.viewport_height());
            let view = state.visible_lines(viewport.0, viewport.1);
            state.body_selection_text(&view.lines)
        }
        None => None,
    }
}

/// Minimal base64 (RFC 4648 alphabet) for the OSC 52 clipboard write.
/// Hand-rolled so selection adds no dependency.
fn base64_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut word = 0u32;
        for byte in chunk {
            word = (word << 8) | u32::from(*byte);
        }
        word <<= 8 * (3 - chunk.len());
        for _ in 0..chunk.len() + 1 {
            out.push(ALPHABET[(word >> 18) as usize & 63] as char);
            word = (word << 6) & 0xFF_FFFF;
        }
        for _ in chunk.len() + 1..4 {
            out.push('=');
        }
    }
    out
}

/// Copies according to the selected backend, without diagnostics. Auto tries
/// a platform helper before OSC 52; explicit backends never fall back.
/// Disabled mode and empty text never invoke either backend.
fn yank_to_clipboard(text: &str, mode: nxa_config::tui_settings::ClipboardMode) -> bool {
    if text.is_empty() {
        return false;
    }
    copy_with(text, mode, write_clipboard_helper, write_osc52)
}

fn copy_with(
    text: &str,
    mode: nxa_config::tui_settings::ClipboardMode,
    system: impl FnOnce(&str) -> bool,
    osc52: impl FnOnce(&str) -> bool,
) -> bool {
    use nxa_config::tui_settings::ClipboardMode;
    if text.is_empty() {
        return false;
    }
    match mode {
        ClipboardMode::Auto => system(text) || osc52(text),
        ClipboardMode::System => system(text),
        ClipboardMode::Osc52 => osc52(text),
        ClipboardMode::Disabled => false,
    }
}

/// Selects the platform clipboard helper (program plus argv), or `None`
/// when no known helper is installed. `probe` reports an executable on
/// `PATH`; callers pass the real lookup, tests inject fakes so no process
/// ever spawns there.
fn clipboard_command(
    probe: &dyn Fn(&str) -> bool,
) -> Option<(&'static str, &'static [&'static str])> {
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let _ = probe;
    #[cfg(target_os = "macos")]
    if probe("pbcopy") {
        return Some(("pbcopy", &[] as &[&str]));
    }
    #[cfg(target_os = "linux")]
    {
        if probe("wl-copy") {
            return Some(("wl-copy", &[] as &[&str]));
        }
        if probe("xclip") {
            return Some(("xclip", &["-selection", "clipboard"] as &[&str]));
        }
        if probe("xsel") {
            return Some(("xsel", &["--clipboard", "--input"] as &[&str]));
        }
    }
    None
}

/// True when `name` resolves to an executable file on `PATH`.
fn executable_on_path(name: &str) -> bool {
    let Some(paths) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&paths)
        .map(|dir| dir.join(name))
        .any(|path| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                path.is_file()
                    && path
                        .metadata()
                        .map(|meta| meta.permissions().mode() & 0o111 != 0)
                        .unwrap_or(false)
            }
            #[cfg(not(unix))]
            {
                path.is_file()
            }
        })
}

/// Feeds text to the platform helper's stdin and reaps it. Every failure
/// (missing helper, failed spawn, broken pipe, bad exit) falls through to
/// the OSC 52 fallback via a false return.
fn write_clipboard_helper(text: &str) -> bool {
    use std::io::Write as _;
    let Some((program, args)) = clipboard_command(&executable_on_path) else {
        return false;
    };
    let mut child = match std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return false,
    };
    let wrote = child
        .stdin
        .take()
        .map(|mut stdin| stdin.write_all(text.as_bytes()).is_ok())
        .unwrap_or(false);
    // stdin drops here, so the helper sees EOF and exits; reaping never
    // claims success the helper did not report.
    wrote && child.wait().map(|status| status.success()).unwrap_or(false)
}

/// Writes the OSC 52 clipboard sequence. Returns whether the bytes went
/// out; terminals decide whether to honor them. Silent outside a terminal
/// (notably under test harnesses with piped stdout).
fn write_osc52(text: &str) -> bool {
    if !std::io::IsTerminal::is_terminal(&std::io::stdout()) {
        return false;
    }
    use std::io::Write as _;
    let mut stdout = std::io::stdout().lock();
    let encoded = base64_encode(text.as_bytes());
    write!(stdout, "\x1b]52;c;{encoded}\x07").is_ok() && stdout.flush().is_ok()
}

fn handle_mouse(front: &mut Frontend, mouse: MouseEvent) -> bool {
    if !front.state.settings().input.mouse_capture {
        return false;
    }
    let wheel_lines = front.state.settings().input.scroll_lines;
    // The mouse never completes a `:` command: a press disarms it so a
    // later letter cannot fire behind a click.
    if matches!(mouse.kind, MouseEventKind::Down(_)) {
        front.state.clear_colon();
    }
    match mouse.kind {
        MouseEventKind::ScrollUp => {
            front.pointer_press = None;
            if front.state.approval_detail_open() {
                front.state.approval_detail_scroll(-(wheel_lines as isize));
            } else {
                front.state.scroll_up(wheel_lines);
            }
            true
        }
        MouseEventKind::ScrollDown => {
            front.pointer_press = None;
            if front.state.approval_detail_open() {
                front.state.approval_detail_scroll(wheel_lines as isize);
            } else {
                front.state.scroll_down(wheel_lines);
            }
            true
        }
        MouseEventKind::Down(MouseButton::Left) => {
            front.pointer_press = None;
            // A new press replaces any previous selection outright; cells
            // outside both regions only clear.
            let window = window_lines(&front.state);
            if let Some((row, col)) = body_hit(&front.state, &window, mouse.column, mouse.row) {
                front.pointer_press = front.state.tool_identity_at(row);
                front.state.begin_body_selection(row, col);
            } else if let Some(offset) = composer_hit(&front.state, mouse.column, mouse.row) {
                front.state.begin_composer_selection(offset);
            } else {
                front.state.clear_text_selection();
            }
            true
        }
        MouseEventKind::Drag(MouseButton::Left) => {
            front.pointer_press = None;
            if front.state.text_selection().is_none() {
                return false;
            }
            let window = window_lines(&front.state);
            if let Some((row, col)) = body_hit(&front.state, &window, mouse.column, mouse.row) {
                front.state.extend_body_selection(row, col);
            } else if let Some(offset) = composer_hit(&front.state, mouse.column, mouse.row) {
                front.state.extend_composer_selection(offset);
            } else {
                return false;
            }
            true
        }
        MouseEventKind::Up(MouseButton::Left) => {
            if let Some(identity) = front.pointer_press.take() {
                let window = window_lines(&front.state);
                if let Some((row, _)) = body_hit(&front.state, &window, mouse.column, mouse.row)
                    && front.state.tool_identity_at(row) == Some(identity)
                    && front.state.toggle_tool_at_row(row)
                {
                    return true;
                }
            }
            // Release copies at once and confirms with a header toast that
            // fades on its own; the transcript stays clean. The highlight
            // clears with the copy. An empty cover copies nothing.
            let text = match selection_text(&front.state) {
                Some(text) if !text.is_empty() => text,
                _ => return false,
            };
            if !front.state.settings().input.copy_on_select {
                return true;
            }
            let copied = (front.clipboard_writer)(&text, front.state.settings().input.clipboard);
            if !copied {
                return true;
            }
            front.state.clear_text_selection();
            front
                .state
                .set_toast(format!("copied {} chars", text.chars().count()), TOAST_TTL);
            true
        }
        _ => false,
    }
}

/// Outcome of one bounded keyboard batch.
struct KeyBatch {
    handled: usize,
    quit: bool,
}

/// Handles at most `limit` input events, so a paste, autorepeat burst, or
/// mouse wheel flurry cannot starve event application or redraws; remaining
/// input is picked up on later ticks. Returns true when the TUI should exit.
async fn handle_key_batch(
    front: &mut Frontend,
    backend: &BackendSession,
    mut next: impl FnMut() -> io::Result<Option<Input>>,
    limit: usize,
) -> io::Result<KeyBatch> {
    let mut handled = 0;
    for _ in 0..limit {
        let Some(input) = next()? else { break };
        match input {
            Input::Paste(text) => {
                front.paste(&text);
                handled += 1;
            }
            Input::Mouse(mouse) => {
                if front.connect.is_none() && handle_mouse(front, mouse) {
                    handled += 1;
                }
            }
            Input::Key(key) => {
                if key.kind != KeyEventKind::Press {
                    continue;
                }
                handled += 1;
                if handle_key(front, backend, key).await {
                    return Ok(KeyBatch {
                        handled,
                        quit: true,
                    });
                }
            }
        }
    }
    Ok(KeyBatch {
        handled,
        quit: false,
    })
}

/// Resolves the Skills dialog text through the child when it advertises
/// `skills-catalog`; otherwise the local catalog remains authoritative when
/// the in-process implementation is linked.
fn skills_document(front: &Frontend, id: Option<&str>) -> Result<(String, String), &'static str> {
    if let Some(client) = &front.stdio_skills {
        return match id {
            Some(id) => client
                .skill_preview(id)
                .map(|preview| (preview.title, preview.text))
                .map_err(|error| match error {
                    CatalogOpFailure::InvalidSkill => "Usage: :skills [user:<name>]",
                    CatalogOpFailure::UnknownSkill => "This local user Skill could not be read.",
                    CatalogOpFailure::Unavailable => "stdio backend Skills are unavailable.",
                }),
            None => client
                .skill_list()
                .map(|list| {
                    (
                        "Skills".to_owned(),
                        skill_list_text(
                            list.entries
                                .iter()
                                .map(|entry| (entry.id.as_str(), entry.description.as_str())),
                        ),
                    )
                })
                .map_err(|_| "stdio backend Skills are unavailable."),
        };
    }
    #[cfg(feature = "in-process")]
    {
        let path = front
            .user_config
            .lock()
            .expect("user configuration lockable")
            .path
            .clone();
        nxa_tui_local::local_skill_document(path.as_deref(), id)
    }
    #[cfg(not(feature = "in-process"))]
    {
        let _ = (front, id);
        Err("Skills require a paired nxa-headless with the skills-catalog capability")
    }
}

/// Executes a local desktop command. Returns true only when the loop must
/// exit (`:quit`); everything else answers inline or opens a dialog and keeps the session
/// alive. Model switches reuse the same admission-order selection as the
/// `m` key, so both paths always agree on what is active. Session commands
/// borrow the registry; every other command answers on the active front.
fn handle_slash(front: &mut Frontend, command: SlashCommand) -> bool {
    match command {
        SlashCommand::Queue(action) => {
            front.queue_command(&action);
            false
        }
        #[cfg(feature = "session-tasks-internal")]
        SlashCommand::Tasks => {
            front.tasks.open(&mut front.state);
            false
        }
        SlashCommand::Connect => {
            connect::open(front);
            false
        }
        SlashCommand::Help => {
            front.state.open_help();
            false
        }
        SlashCommand::Model(None) => {
            // Bare `:model` opens the searchable picker; the exact-name
            // form below stays for direct switches.
            front.open_model_picker();
            false
        }
        SlashCommand::Model(Some(name)) => {
            front.select_model(&name);
            false
        }
        SlashCommand::Usage => {
            match front.state.last_usage() {
                Some(usage) => front.state.notice(&format!(
                    "tokens in:{} out:{}",
                    usage
                        .input_tokens()
                        .map(|value| value.to_string())
                        .unwrap_or_else(|| "?".to_owned()),
                    usage
                        .output_tokens()
                        .map(|value| value.to_string())
                        .unwrap_or_else(|| "?".to_owned()),
                )),
                None => front.state.notice("no usage observed yet"),
            }
            false
        }
        SlashCommand::Skills(id) => {
            if id.as_deref() == Some("clear") {
                front.draft_skill = None;
                front.state.notice("Skill removed from the next task.");
                return false;
            }
            if let Some(id) = id.as_deref().and_then(|value| value.strip_prefix("use ")) {
                match SkillId::parse(id.trim()) {
                    Ok(id) if id.is_user() => {
                        front.state.notice(&format!(
                            "Skill {id} selected for the next task. Use :skills clear to remove it."
                        ));
                        front.draft_skill = Some(id);
                    }
                    _ => front.state.notice("Usage: :skills use user:<name>"),
                }
                return false;
            }
            match skills_document(front, id.as_deref()) {
                Ok((title, text)) => front.state.open_local_document(&title, &text),
                Err(message) => front.state.notice(message),
            }
            false
        }
        SlashCommand::Quit => true,
        SlashCommand::Unknown(word) => {
            front
                .state
                .notice(&format!("unknown command :{word} — type :help"));
            false
        }
        SlashCommand::Session(args) => {
            // Registry-owned work (create/switch/list) cannot run on a bare
            // front: queue the intent and let the loop execute it against
            // the registry after the batch. Usage answers inline.
            if args == SessionArgs::Usage {
                front.state.notice(SessionArgs::usage_text());
            } else {
                front.pending_session_cmds.push(args);
            }
            false
        }
    }
}

/// Maximum live conversation slots in one TUI process. Each slot owns a
/// runtime plus bounded presentation state; the cap keeps slot creation
/// from growing either without bound.
const MAX_SESSIONS: usize = 16;

/// Executes a `:session` command against the registry. Returns true only
/// when the loop must exit (never for session commands: they always answer
/// inline and keep every session alive).
fn handle_session_command(sessions: &mut SessionRegistry, args: &SessionArgs) -> bool {
    match args {
        SessionArgs::Pick => {
            let choices = live_session_choices(sessions);
            sessions
                .active_mut()
                .front
                .state
                .open_session_picker(choices);
            false
        }
        SessionArgs::Show => {
            let line = {
                let active = sessions.active();
                format!(
                    "session {} ({}) — {} ({} of {})",
                    active.label,
                    active.front.session.as_str(),
                    active.front.state.status(),
                    sessions.active + 1,
                    sessions.len(),
                )
            };
            sessions.active_mut().front.state.notice(&line);
            false
        }
        SessionArgs::New => {
            if sessions.len() >= MAX_SESSIONS {
                sessions
                    .active_mut()
                    .front
                    .state
                    .notice("session limit reached (16 live sessions)");
                return false;
            }
            match sessions.create() {
                Ok(_) => false,
                Err(error) => {
                    let label = sessions.active().label.clone();
                    sessions.active_mut().front.state.notice(&format!(
                        "session creation failed ({error}); still on {label}"
                    ));
                    false
                }
            }
        }
        SessionArgs::List => {
            for line in sessions.describe() {
                sessions.active_mut().front.state.notice(&line);
            }
            false
        }
        SessionArgs::Restore(_) => {
            sessions
                .active_mut()
                .front
                .state
                .notice("restore requires the persistent interactive session store");
            false
        }
        SessionArgs::Delete(_) => {
            sessions
                .active_mut()
                .front
                .state
                .notice("delete requires the persistent interactive session store");
            false
        }
        SessionArgs::Switch(target) => match sessions.resolve_target(target) {
            None => {
                sessions
                    .active_mut()
                    .front
                    .state
                    .notice(&format!("unknown session {target} — type :session list"));
                false
            }
            Some(index) => {
                if sessions.switch(index) {
                    let label = sessions.active().label.clone();
                    let position = sessions.active + 1;
                    let total = sessions.len();
                    sessions.active_mut().front.state.notice(&format!(
                        "switched to session {label} ({position} of {total})"
                    ));
                } else {
                    let label = sessions.active().label.clone();
                    sessions
                        .active_mut()
                        .front
                        .state
                        .notice(&format!("already on session {label}"));
                }
                false
            }
        },
        SessionArgs::Usage => {
            sessions
                .active_mut()
                .front
                .state
                .notice(SessionArgs::usage_text());
            false
        }
    }
}

fn saved_listing_failure(error: Option<&nxa_core::AgentError>, suffix: &str) -> String {
    match error {
        Some(error) => format!("saved session listing failed: {}{suffix}", error.message()),
        None => format!("saved session listing failed{suffix}"),
    }
}

fn delete_failure_notice(id: &str, error: &nxa_core::AgentError) -> String {
    if error.category() == nxa_core::ErrorCategory::StorageFailure {
        format!(
            "could not delete saved session {id}: {error}; restart the TUI to reconcile storage before retrying"
        )
    } else {
        format!("could not delete saved session {id}: {error}")
    }
}

fn live_session_choices(sessions: &SessionRegistry) -> Vec<nxa_tui::state::SessionChoice> {
    sessions
        .slots
        .iter()
        .enumerate()
        .map(|(index, slot)| nxa_tui::state::SessionChoice {
            id: slot.front.session.as_str().to_owned(),
            label: format!(
                "{}{} · {}",
                slot.label,
                if index == sessions.active {
                    " [active]"
                } else {
                    ""
                },
                slot.front.state.status()
            ),
            saved: false,
        })
        .collect()
}

const PARTIAL_HISTORY_NOTICE: &str = "Shared history is incomplete. Check the shared store, its project bindings and session.shared_projects.";

async fn execute_session_command(sessions: &mut SessionRegistry, args: &SessionArgs) {
    sessions.poll_maintenance();
    if sessions.maintenance.is_some()
        && matches!(
            args,
            SessionArgs::Delete(_)
                | SessionArgs::List
                | SessionArgs::Restore(_)
                | SessionArgs::Pick
        )
    {
        sessions.active_mut().front.state.notice("session maintenance is still running; no additional storage command was started; quitting does not roll it back");
        return;
    }
    match args {
        SessionArgs::Pick => {
            let mut choices = live_session_choices(sessions);
            if sessions.backend.has_store() {
                let request = sessions.active_mut().front.next_request();
                let reply = sessions
                    .active()
                    .backend
                    .handle(nxa_core::Command::ListSessions(
                        ListSessionsCommand::new(request, nxa_core::commands::MAX_LIST_LIMIT)
                            .expect("finite session list bound is valid"),
                    ))
                    .await;
                if reply.reply() == CommandReply::Accepted && reply.has_sessions() {
                    if reply.shared_history_unavailable() {
                        sessions
                            .active_mut()
                            .front
                            .state
                            .notice(PARTIAL_HISTORY_NOTICE);
                    }
                    let titles = reply.session_titles();
                    for entry in reply.sessions() {
                        if choices
                            .iter()
                            .any(|choice| choice.id == entry.session.as_str())
                        {
                            continue;
                        }
                        choices.push(nxa_tui::state::SessionChoice {
                            id: entry.session.as_str().to_owned(),
                            label: titles
                                .get(&entry.session)
                                .filter(|title| !title.is_empty())
                                .cloned()
                                .unwrap_or_else(|| "Saved session".to_owned()),
                            saved: true,
                        });
                    }
                } else {
                    let notice =
                        saved_listing_failure(reply.error(), "; showing live sessions only");
                    sessions.active_mut().front.state.notice(&notice);
                }
            }
            sessions
                .active_mut()
                .front
                .state
                .open_session_picker(choices);
        }
        SessionArgs::Delete(id) if sessions.backend.is_stdio() && sessions.backend.has_store() => {
            let active = sessions
                .slots
                .iter()
                .any(|slot| slot.front.session.as_str() == id);
            if active {
                sessions.active_mut().front.state.notice(
                    "cannot delete a session open in this TUI; restart the TUI before deleting it",
                );
                return;
            }
            let session = match SessionId::new(id.clone()) {
                Ok(session) => session,
                Err(_) => {
                    sessions
                        .active_mut()
                        .front
                        .state
                        .notice("invalid session id");
                    return;
                }
            };
            let message = match sessions.backend.delete_session_async(&session).await {
                Ok(()) => format!("deleted saved session {id}"),
                Err(error) => delete_failure_notice(id, &error),
            };
            sessions.active_mut().front.state.notice(&message);
        }
        SessionArgs::Delete(id) if sessions.backend.has_store() => {
            let active = sessions
                .slots
                .iter()
                .any(|slot| slot.front.session.as_str() == id);
            if active {
                sessions.active_mut().front.state.notice(
                    "cannot delete a session open in this TUI; restart the TUI before deleting it",
                );
                return;
            }
            let session = match SessionId::new(id.clone()) {
                Ok(session) => session,
                Err(_) => {
                    sessions
                        .active_mut()
                        .front
                        .state
                        .notice("invalid session id");
                    return;
                }
            };
            let backend = sessions.backend.clone();
            let (sender, receiver) = tokio::sync::oneshot::channel();
            sessions.maintenance = Some((sessions.active().front.session.clone(), receiver));
            sessions.active_mut().front.state.notice(
                "deleting saved session in background; quitting does not roll back this operation",
            );
            let id = id.clone();
            tokio::task::spawn_blocking(move || {
                let message = match backend.delete_session(&session) {
                    Ok(()) => format!("deleted saved session {id}"),
                    Err(error) => delete_failure_notice(&id, &error),
                };
                let _ = sender.send(message);
            });
        }
        SessionArgs::List if sessions.backend.has_store() => {
            for line in sessions.describe() {
                sessions.active_mut().front.state.notice(&line);
            }
            let request = sessions.active_mut().front.next_request();
            let reply = sessions
                .active()
                .backend
                .handle(nxa_core::Command::ListSessions(
                    ListSessionsCommand::new(request, nxa_core::commands::MAX_LIST_LIMIT)
                        .expect("finite session list bound is valid"),
                ))
                .await;
            if reply.reply() == CommandReply::Accepted && reply.has_sessions() {
                if reply.shared_history_unavailable() {
                    sessions
                        .active_mut()
                        .front
                        .state
                        .notice(PARTIAL_HISTORY_NOTICE);
                }
                if reply.sessions().is_empty() {
                    sessions.active_mut().front.state.notice(
                        if reply.shared_history_unavailable() {
                            "no verified sessions available for this project"
                        } else {
                            "no saved sessions"
                        },
                    );
                } else {
                    let titles = reply.session_titles();
                    for entry in reply.sessions() {
                        if sessions
                            .slots
                            .iter()
                            .any(|slot| slot.front.session == entry.session)
                        {
                            continue;
                        }
                        let label = titles
                            .get(&entry.session)
                            .filter(|title| !title.is_empty())
                            .map(String::as_str)
                            .unwrap_or("Saved session");
                        sessions.active_mut().front.state.notice(&format!(
                            "saved {} (revision {})",
                            label, entry.logical_revision
                        ));
                    }
                }
            } else {
                let notice = saved_listing_failure(reply.error(), "");
                sessions.active_mut().front.state.notice(&notice);
            }
        }
        SessionArgs::Restore(id) => restore_persisted_session(sessions, id).await,
        _ => {
            handle_session_command(sessions, args);
        }
    }
}

async fn restore_persisted_session(sessions: &mut SessionRegistry, id: &str) {
    if let Some(index) = sessions.resolve_target(id) {
        if sessions.switch(index) {
            let label = sessions.active().label.clone();
            sessions
                .active_mut()
                .front
                .state
                .notice(&format!("switched to already loaded session {label}"));
        }
        return;
    }
    if !sessions.backend.has_store() {
        sessions
            .active_mut()
            .front
            .state
            .notice("persistent session storage is unavailable");
        return;
    }
    if sessions.len() >= MAX_SESSIONS {
        sessions
            .active_mut()
            .front
            .state
            .notice("session limit reached (16 live sessions)");
        return;
    }
    let session = match SessionId::new(id) {
        Ok(session) => session,
        Err(_) => {
            sessions
                .active_mut()
                .front
                .state
                .notice("saved session id is invalid");
            return;
        }
    };
    let config = sessions.backend.template().clone();
    let (backend_session, streams, adopted, reply) = if sessions.backend.is_stdio() {
        if !sessions.backend.supports_stdio_restore() {
            sessions.active_mut().front.state.notice(
                "session restore is unavailable with this stdio backend; update nxa-headless",
            );
            return;
        }
        match sessions
            .backend
            .restore_stdio_session(&session, &config)
            .await
        {
            Ok(restored) => restored,
            Err(error) => {
                sessions
                    .active_mut()
                    .front
                    .state
                    .notice(&format!("saved session could not be restored: {error}"));
                return;
            }
        }
    } else {
        let (backend_session, streams) = match sessions.backend.create_session(&config) {
            Ok(session) => session,
            Err(_) => {
                sessions
                    .active_mut()
                    .front
                    .state
                    .notice("session runtime could not be created");
                return;
            }
        };
        let request = RequestId::new(format!(
            "req-restore-{}",
            SESSION_NONCE.fetch_add(1, Ordering::SeqCst)
        ));
        let Ok(request) = request else {
            sessions
                .active_mut()
                .front
                .state
                .notice("session restore request could not be created");
            return;
        };
        let reply = backend_session
            .handle(nxa_core::Command::RestoreSession(RestoreSessionCommand {
                request,
                session: session.clone(),
            }))
            .await;
        if reply.reply() != CommandReply::Accepted {
            let notice = match reply.error() {
                Some(error) => {
                    format!("saved session could not be restored: {}", error.message())
                }
                None => "saved session could not be restored".to_owned(),
            };
            sessions.active_mut().front.state.notice(&notice);
            return;
        }
        (backend_session, streams, session, reply)
    };
    let number = sessions.slots.len() + 1;
    let label = format!("s{number}");
    let mut front = Frontend::with_config(adopted, config.clone());
    attach_backend_capabilities(&mut front, &sessions.backend);
    front.state.set_session_label(&label);
    front
        .state
        .record_restored_history(reply.restored_history());
    front.attach_live(
        backend_session.selection(),
        config.tools_root.as_deref(),
        config.execution,
    );
    if reply.restored_omitted_items() > 0 {
        front.state.notice(&format!(
            "restored recent history; {} older context items omitted",
            reply.restored_omitted_items()
        ));
    }
    front.state.notice(
        "saved history is loaded into model context; interrupted calls remain uncertain and are not replayed",
    );
    sessions.slots.push(SessionSlot {
        label,
        backend: backend_session,
        streams,
        front,
    });
    sessions.active = sessions.slots.len() - 1;
}
/// Applies a submit reply to the frontend. Only `Accepted` adopts the run
/// identity and records the draft; `Busy`/rejections keep the draft and
/// report the reply. Returns true when the draft was accepted.
fn settle_submit(
    front: &mut Frontend,
    draft: &str,
    reply: &CommandResponse,
    owns_pending_selection: bool,
) -> bool {
    if !front.adopt_accepted(reply) {
        front.clear_unaccepted_selection(owns_pending_selection);
        front.state.notice(&format!(
            "submit not accepted ({:?}); draft preserved",
            reply.reply()
        ));
        return false;
    }
    if owns_pending_selection && let Some(run) = reply.run() {
        front.bind_pending_selection(run);
    }
    if let Some(run) = reply.run() {
        let model = if front.backend_is_stdio && front.stdio_submit_model {
            reply.run_model().map(str::to_owned)
        } else {
            front.active_model.clone()
        };
        if let Some(model) = model {
            front.run_models.insert(run.clone(), model);
        }
    }
    front.state.record_submitted(draft);
    true
}

/// Routes one key event to the open modal dialog. Every key is consumed
/// by the dialog, so composer, viewport, and approval shortcuts cannot
/// fire behind it. `Esc` dismisses without applying. (`Ctrl+C` never
/// reaches here: the caller falls through to the normal cancel path so
/// cancellation stays responsive while a dialog is open.)
fn handle_overlay_key(front: &mut Frontend, key: KeyEvent) -> bool {
    use crossterm::event::KeyCode;
    if key.kind != KeyEventKind::Press {
        return false;
    }
    if !key.modifiers.is_empty() {
        return false;
    }
    if front.state.help_open() {
        #[cfg(feature = "session-tasks-internal")]
        if front.tasks.key(&mut front.state, key.code) {
            return false;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Enter => front.state.dismiss_overlay(),
            KeyCode::Up | KeyCode::Char('k') => front.state.scroll_help(-1),
            KeyCode::Down | KeyCode::Char('j') => front.state.scroll_help(1),
            KeyCode::PageUp => front.state.scroll_help(-10),
            KeyCode::PageDown => front.state.scroll_help(10),
            _ => {}
        }
        return false;
    }
    match key.code {
        KeyCode::Esc => front.state.dismiss_overlay(),
        KeyCode::Enter if front.state.session_picker_open() => {
            let matches = front.state.picker_matches();
            let choice = front
                .state
                .picker_confirm(matches.len())
                .and_then(|cursor| matches.get(cursor))
                .and_then(|index| front.state.session_choices().get(*index))
                .cloned();
            front.state.dismiss_overlay();
            if let Some(choice) = choice {
                front.pending_session_cmds.push(if choice.saved {
                    SessionArgs::Restore(choice.id)
                } else {
                    SessionArgs::Switch(choice.id)
                });
            }
        }
        KeyCode::Enter => confirm_model_picker(front),
        KeyCode::Up => move_picker(front, -1),
        KeyCode::Down => move_picker(front, 1),
        KeyCode::PageUp => {
            let rows = front.state.picker_page_rows() as isize;
            move_picker(front, -rows);
        }
        KeyCode::PageDown => {
            let rows = front.state.picker_page_rows() as isize;
            move_picker(front, rows);
        }
        KeyCode::Home => {
            let count = front.state.picker_matches().len();
            front.state.picker_move(isize::MIN, count);
        }
        KeyCode::End => {
            let count = front.state.picker_matches().len();
            front.state.picker_move(isize::MAX, count);
        }
        KeyCode::Backspace => front.state.picker_backspace(),
        KeyCode::Char(char) => front.state.picker_push(char),
        _ => {}
    }
    false
}

/// Moves the picker cursor; the match count is re-derived so navigation
/// always agrees with what rendering shows.
fn move_picker(front: &mut Frontend, delta: isize) {
    let count = front.state.picker_matches().len();
    front.state.picker_move(delta, count);
}

/// Confirms the highlighted picker row: maps the cursor through the live
/// filtered matches onto the snapshot id, then runs the same exact-id
/// selection as `:model set <name>`. An empty match list just dismisses.
fn confirm_model_picker(front: &mut Frontend) {
    let matches = front.state.picker_matches();
    let id = front
        .state
        .picker_confirm(matches.len())
        .and_then(|cursor| matches.get(cursor))
        .and_then(|index| front.state.model_choices().get(*index))
        .map(|choice| choice.id.clone());
    front.state.dismiss_overlay();
    if let Some(id) = id {
        front.select_model(&id);
    }
}

/// Whether the key is a `Ctrl+C` press: the one key that bypasses an open
/// dialog so cancellation never waits behind it.
fn is_overlay_cancel(key: KeyEvent) -> bool {
    key.kind == KeyEventKind::Press
        && key
            .modifiers
            .contains(crossterm::event::KeyModifiers::CONTROL)
        && matches!(key.code, crossterm::event::KeyCode::Char('c'))
}

/// Viewport-only Vim navigation. `None` leaves the key to the ordinary
/// focus map; `Some` means it was consumed.
fn handle_vim_viewport_key(front: &mut Frontend, key: KeyEvent) -> Option<bool> {
    if front.focus != Focus::Viewport || key.kind != KeyEventKind::Press {
        front.g_pending = false;
        return None;
    }
    let height = front.state.viewport_height().max(1);
    if key
        .modifiers
        .contains(crossterm::event::KeyModifiers::CONTROL)
    {
        front.g_pending = false;
        return match key.code {
            crossterm::event::KeyCode::Char('f') => {
                front.state.scroll_down(height);
                Some(false)
            }
            crossterm::event::KeyCode::Char('b') => {
                front.state.scroll_up(height);
                Some(false)
            }
            crossterm::event::KeyCode::Char('d') => {
                front.state.scroll_down((height / 2).max(1));
                Some(false)
            }
            crossterm::event::KeyCode::Char('u') => {
                front.state.scroll_up((height / 2).max(1));
                Some(false)
            }
            _ => None,
        };
    }
    let shift_only = key.modifiers == crossterm::event::KeyModifiers::SHIFT;
    if !key.modifiers.is_empty() && !shift_only {
        front.g_pending = false;
        return None;
    }
    let code = key.code;
    if front.g_pending {
        front.g_pending = false;
        if code == crossterm::event::KeyCode::Char('g') {
            front.state.scroll_landmark(nxa_tui::ViewportLandmark::Top);
            return Some(false);
        }
    }
    match code {
        crossterm::event::KeyCode::Char('g') => {
            front.g_pending = true;
            Some(false)
        }
        crossterm::event::KeyCode::Char('G') => {
            front
                .state
                .scroll_landmark(nxa_tui::ViewportLandmark::Bottom);
            Some(false)
        }
        crossterm::event::KeyCode::Char('H') => {
            front.state.scroll_landmark(nxa_tui::ViewportLandmark::Top);
            Some(false)
        }
        crossterm::event::KeyCode::Char('M') => {
            front
                .state
                .scroll_landmark(nxa_tui::ViewportLandmark::Middle);
            Some(false)
        }
        crossterm::event::KeyCode::Char('L') => {
            front
                .state
                .scroll_landmark(nxa_tui::ViewportLandmark::Bottom);
            Some(false)
        }
        _ => None,
    }
}

/// Handles one key event. Returns true when the TUI should exit.
async fn handle_key(front: &mut Frontend, backend: &BackendSession, key: KeyEvent) -> bool {
    handle_key_with_runtime(front, Some(backend), key).await
}

async fn handle_key_with_runtime(
    front: &mut Frontend,
    backend: Option<&BackendSession>,
    key: KeyEvent,
) -> bool {
    if front.connect.is_some() {
        return connect::key(front, key);
    }
    if key.kind == KeyEventKind::Press
        && key
            .modifiers
            .contains(crossterm::event::KeyModifiers::CONTROL)
        && key.code == crossterm::event::KeyCode::Char('s')
        && !front.state.overlay_open()
    {
        front.pending_session_cmds.push(SessionArgs::Pick);
        return false;
    }
    if !front.state.colon_pending()
        && !front.state.overlay_open()
        && let Some(quit) = handle_vim_viewport_key(front, key)
    {
        return quit;
    }
    // The viewport command line owns input until Enter executes or Esc
    // dismisses it. No command has side effects while being typed.
    if front.state.colon_pending() {
        if key.kind != KeyEventKind::Press {
            return false;
        }
        if key
            .modifiers
            .contains(crossterm::event::KeyModifiers::CONTROL)
            && key.code == crossterm::event::KeyCode::Char('c')
        {
            front.state.clear_colon();
            return false;
        }
        if key.code == crossterm::event::KeyCode::Esc && !front.state.completions().is_empty() {
            front.state.clear_completions();
            return false;
        }
        if !key.modifiers.is_empty() {
            return false;
        }
        match key.code {
            crossterm::event::KeyCode::Esc => front.state.clear_colon(),
            crossterm::event::KeyCode::Backspace => {
                front.state.command_line_backspace();
                front.refresh_command_completions();
            }
            crossterm::event::KeyCode::Char(char) => {
                front.state.command_line_push(char);
                front.refresh_command_completions();
            }
            crossterm::event::KeyCode::Up => front.state.move_completion(-1),
            crossterm::event::KeyCode::Down => front.state.move_completion(1),
            crossterm::event::KeyCode::Tab => front.accept_completion(),
            crossterm::event::KeyCode::Enter => {
                if !front.state.completions().is_empty() {
                    let command_is_complete =
                        front.state.selected_completion().is_some_and(|candidate| {
                            Some(candidate.insert.as_str()) == front.state.command_line()
                        });
                    if !command_is_complete {
                        front.accept_completion();
                        return false;
                    }
                }
                let command = front.state.take_command_line().unwrap_or_default();
                let input = format!(":{command}");
                if let Some(command) = SlashCommand::parse(&input) {
                    return handle_slash(front, command);
                }
            }
            _ => {}
        }
        return false;
    }
    if !front.state.completions().is_empty() {
        match key.code {
            crossterm::event::KeyCode::Up if front.focus == Focus::Composer => {
                front.state.move_completion(-1);
                return false;
            }
            crossterm::event::KeyCode::Down if front.focus == Focus::Composer => {
                front.state.move_completion(1);
                return false;
            }
            crossterm::event::KeyCode::Tab if front.focus == Focus::Composer => {
                front.accept_completion();
                return false;
            }
            crossterm::event::KeyCode::Enter
                if front.focus == Focus::Composer && key.modifiers.is_empty() =>
            {
                front.accept_completion();
                return false;
            }
            crossterm::event::KeyCode::Esc => {
                front.state.clear_completions();
                return false;
            }
            _ => {}
        }
    }
    // A modal dialog owns the keyboard: nothing falls through to the
    // composer, viewport, or approval shortcuts while it is open, except
    // `Ctrl+C`, which dismisses the dialog and continues into the normal
    // cancel path.
    if front.state.overlay_open() && !is_overlay_cancel(key) {
        return handle_overlay_key(front, key);
    }
    if is_overlay_cancel(key) {
        front.state.dismiss_overlay();
        front.state.clear_colon();
    }
    if front.focus == Focus::Viewport
        && front.state.pending_approval().is_some()
        && key.kind == KeyEventKind::Press
        && key.modifiers.is_empty()
        && matches!(key.code, crossterm::event::KeyCode::Char('a' | 'd'))
    {
        front.focus = Focus::ApprovalCard;
        front
            .state
            .notice("approval focused; press a or d again to decide");
        return false;
    }
    let directory_approval = front.focus == Focus::ApprovalCard
        && key.kind == KeyEventKind::Press
        && key.modifiers.is_empty()
        && key.code == crossterm::event::KeyCode::Char('s');
    let action = if directory_approval {
        Some(Action::ApproveOnce)
    } else {
        map_key(front.focus, key)
    };
    let Some(action) = action else {
        return false;
    };
    match action {
        Action::Submit | Action::Queue => {
            #[cfg(feature = "session-tasks-internal")]
            if front.state.composer().trim() == "/tasks" {
                front.state.composer_take();
                return handle_slash(front, SlashCommand::Tasks);
            }
            // The normal UI is available during container preparation, but
            // no task may be dispatched until its real backend is ready.
            let Some(backend) = backend else {
                return false;
            };
            if front.storage_busy {
                front.state.notice("session maintenance is still running; draft preserved; submit after it completes");
                return false;
            }
            if front.state.composer().trim().is_empty() {
                return false;
            }
            if let Some(run) = front.merger.active_run().cloned()
                && !front.merger.is_finalized()
            {
                if action == Action::Queue {
                    front.enqueue_prompt(&run);
                } else {
                    front.steer_prompt(backend, &run).await;
                }
                return false;
            }
            if front.state.queued_prompts != 0 {
                front
                    .state
                    .notice("Waiting prompts: :queue to inspect, :queue resume or :queue clear.");
                return false;
            }
            if front.merger.active_run().is_some_and(|run| {
                !front.merger.is_finalized() || front.checked_run.as_ref() != Some(run)
            }) {
                front.state.notice(
                    "previous run is still being reconciled; draft preserved; submit again shortly",
                );
                return false;
            }
            if front.state.composer().trim() == "/connect" {
                front.state.composer_take();
                connect::open(front);
                return false;
            }
            if front.catalog.is_some() && front.active_model.is_none() {
                connect::open(front);
                return false;
            }
            let request = front.next_request();
            let read_only = front.state.mode().read_only;
            match submit_command(
                request,
                front.session.clone(),
                front.state.composer(),
                DEMO_PROFILE,
                read_only,
            ) {
                Ok(command) => {
                    let draft = front.state.composer().to_owned();
                    if front
                        .dispatch_prompt(backend, command, front.draft_skill.clone())
                        .await
                    {
                        front.draft_skill = None;
                        let stashed = front.state.composer_take();
                        debug_assert_eq!(stashed, draft);
                    }
                }
                Err(_) => front.state.notice("submit rejected: input invalid"),
            }
        }
        Action::Newline => {
            front.state.composer_newline();
            front.cancel_file_completions();
        }
        Action::Type(char) => {
            front.state.composer_type(char);
            front.refresh_file_completions();
        }
        Action::Backspace => {
            front.state.composer_backspace();
            front.refresh_file_completions();
        }
        Action::CaretLeft => {
            front.state.caret_left();
            front.refresh_file_completions();
        }
        Action::CaretRight => {
            front.state.caret_right();
            front.refresh_file_completions();
        }
        Action::FocusSwitch => {
            front.state.clear_colon();
            let pending = front.state.pending_approval().is_some();
            front.focus = next_focus(front.focus, pending);
        }
        Action::CycleMode => {
            // Composer-only binding: the mode gates the next submit. No
            // transcript entry is added; the composer border and title
            // already report the switch where the user is looking.
            let was_read_only = front.state.mode().read_only;
            front.state.cycle_mode();
            if front.execution == ExecutionMode::Container
                && was_read_only != front.state.mode().read_only
            {
                front
                    .state
                    .notice("The next task will switch container access mode and discard container-local caches if the mode changed.");
            }
        }
        Action::ParkFocus => {
            front.state.clear_text_selection();
            front.state.clear_colon();
            // Step back one rung, never cancelling or deciding: an open
            // detail just closes (the card keeps focus so allow/deny stay
            // one keypress away), the composer returns to normal mode in
            // the viewport, and leaving approval also returns to normal
            // mode. Esc never enters composer edit mode.
            if front.state.approval_detail_open() {
                front.state.close_approval_detail();
            } else {
                front.focus = match front.focus {
                    Focus::Composer => Focus::Viewport,
                    Focus::Viewport | Focus::ApprovalCard => Focus::Viewport,
                };
            }
        }
        Action::InspectApproval => {
            if front.state.approval_detail_open() {
                front.state.close_approval_detail();
            } else {
                front.state.open_approval_detail();
            }
        }
        Action::ScrollUp => {
            if front.state.approval_detail_open() {
                front.state.approval_detail_scroll(-1);
            } else if front.focus == Focus::Composer {
                // Previous submitted input, shown right in the composer so
                // it is always visible. Free scrolling belongs to the mouse
                // wheel and the Viewport paging keys.
                front.state.recall_prev();
            } else {
                // Previous message, selection-anchored.
                front.state.move_selection(-1);
            }
        }
        Action::ScrollDown => {
            if front.state.approval_detail_open() {
                front.state.approval_detail_scroll(1);
            } else if front.focus == Focus::Composer {
                // Next submitted input (or back to the live draft).
                front.state.recall_next();
            } else {
                // Next message (or back to the live tail).
                front.state.move_selection(1);
            }
        }
        Action::PageUp => {
            if front.state.approval_detail_open() {
                front.state.approval_detail_page(-1);
            } else {
                front.state.scroll_up(front.state.viewport_height());
            }
        }
        Action::PageDown => {
            if front.state.approval_detail_open() {
                front.state.approval_detail_page(1);
            } else {
                front.state.scroll_down(front.state.viewport_height());
            }
        }
        Action::CycleModel => front.cycle_model(),
        Action::Insert => {
            front.state.clear_colon();
            front.focus = Focus::Composer;
        }
        Action::OpenLine => {
            front.state.clear_colon();
            front.focus = Focus::Composer;
            front.state.composer_newline();
        }
        Action::Colon => {
            front.state.arm_colon();
            front.refresh_command_completions();
        }
        Action::CycleVariant => {
            // Display-only: the title names the new variant at once.
            front.state.cycle_variant();
        }
        Action::ToggleReasoning => front.toggle_reasoning(),
        Action::ApproveOnce | Action::Deny => {
            let Some(backend) = backend else {
                return false;
            };
            let Some((run, notice)) = front.live_approval.clone() else {
                front.state.notice("no live approval to decide");
                return false;
            };
            if action == Action::ApproveOnce && !front.state.approval_decision_allowed() {
                front.state.notice(
                    "allow-once locked: press i to inspect the full runtime detail (deny is available)",
                );
                return false;
            }
            if directory_approval && notice.session_directory.is_none() {
                front
                    .state
                    .notice("no session directory grant is offered for this approval");
                return false;
            }
            let request = front.next_request();
            let command = if action == Action::ApproveOnce {
                if directory_approval {
                    nxa_tui::decisions::approve_session_directory_command(request, &run, &notice)
                } else {
                    approve_notice_command(request, &run, &notice)
                }
            } else {
                deny_notice_command(request, &run, &notice)
            };
            let reply = backend.handle(command).await;
            front
                .state
                .notice(&format!("decision reply: {:?}", reply.reply()));
            if matches!(
                reply.reply(),
                nxa_core::CommandReply::Rejected | nxa_core::CommandReply::Busy
            ) {
                return false;
            }
            front.state.resolve_approval();
            front.live_approval = None;
            // The card is gone: hand the keyboard back to the composer so
            // the next task can be typed without a Tab round-trip.
            front.focus = Focus::Composer;
        }
        Action::Cancel => {
            // A live selection copies first, silently: the highlight
            // clears as the only feedback, and the draft below survives
            // untouched. An empty cover (a bare click) is dropped so the
            // press falls through instead of swallowing it.
            match selection_text(&front.state) {
                Some(text) if !text.is_empty() => {
                    let copied =
                        (front.clipboard_writer)(&text, front.state.settings().input.clipboard);
                    front.state.clear_text_selection();
                    if copied {
                        front
                            .state
                            .set_toast(format!("copied {} chars", text.chars().count()), TOAST_TTL);
                    }
                    return false;
                }
                _ => front.state.clear_text_selection(),
            }
            // A non-empty draft goes next: the press clears it (and leaves
            // recall mode) instead of cancelling or quitting. The next press
            // then cancels a live run, or quits when there is nothing to
            // cancel, so quitting always takes two deliberate presses.
            if !front.state.composer().is_empty() {
                front.state.composer_take();
                return false;
            }
            if !front.state.can_cancel() {
                return true;
            }
            match front.state.active_run().cloned() {
                Some(run) => {
                    let Some(backend) = backend else {
                        return false;
                    };
                    let reply = backend
                        .handle(cancel_command(front.next_request(), &run))
                        .await;
                    front
                        .state
                        .notice(&format!("cancel reply: {:?}", reply.reply()));
                }
                None => front.state.notice("nothing cancellable"),
            }
        }
    }
    false
}

/// Result of one interactive session, consumed after terminal restoration so
/// diagnostics land on the restored screen.
struct InteractiveReport {
    result: io::Result<()>,
    unresolved_blocking: bool,
    close_warnings: Vec<(String, &'static str)>,
}

/// Run the interactive session registry until quit or disconnect.
async fn interactive(
    mut session_config: SessionConfig,
    stdio: Option<StdioLaunch>,
    session_source: crate::session_source::ResolvedSessionSource,
    catalog: Option<Catalog>,
) -> io::Result<InteractiveReport> {
    // The stdio child opens the runtime log itself; opening it here too would
    // create a second sink the child never writes to.
    if stdio.is_none() {
        session_config.diagnostics = Some(diagnostics::DiagnosticLog::open_default()?);
    }
    let terminal_backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(terminal_backend).map_err(io::Error::other)?;
    let workspace_added = Arc::new(AtomicBool::new(false));
    let process_backend = match &stdio {
        Some(launch) => {
            let mut options = nxa_wire::SpawnOptions::default();
            session_source.apply_stdio_env(&mut options);
            let added = Arc::clone(&workspace_added);
            let stderr_is_terminal = io::stderr().is_terminal();
            options.stderr = Some(Box::new(move |line| {
                if line == nxa_config::TUI_WORKSPACE_ADDED_MARKER {
                    added.store(true, Ordering::Relaxed);
                } else if !stderr_is_terminal {
                    // Preserve the default sink for redirected stderr while a
                    // terminal UI never paints child diagnostics over itself.
                    eprintln!("nxa-headless: {line}");
                }
            }));
            let (client, ready) = nxa_wire::StdioClient::spawn_with_options(
                &launch.child,
                &stdio_child_args(launch),
                options,
            )
            .map_err(|error| io::Error::other(format!("stdio backend failed to start: {error}")))?;
            backend::validate_ready_execution(
                &session_config,
                launch.execution_set || launch.permission_mode.is_some(),
                &ready,
            )
            .map_err(|message| io::Error::new(io::ErrorKind::InvalidData, message))?;
            InProcessBackend::stdio(Arc::new(client), ready, session_config.clone())
        }
        None => {
            #[cfg(feature = "in-process")]
            {
                let (store, added) = if session_source.scoped {
                    nxa_tui_local::application_session_store_with_source_and_onboarding(
                        &session_config,
                        session_source.shared_store,
                        session_source.projects_path,
                        session_source.default_project_root,
                    )?
                } else {
                    (nxa_tui_local::application_session_store()?, false)
                };
                workspace_added.store(added, Ordering::Relaxed);
                InProcessBackend::new(session_config.clone(), Some(store))
            }
            #[cfg(not(feature = "in-process"))]
            {
                return Err(io::Error::other(
                    "the in-process backend is unavailable in this build; launch with --backend stdio",
                ));
            }
        }
    };
    let session = new_tui_session_id()?;
    let mut front = Frontend::with_config(session, session_config.clone());
    front.execution = session_config.execution;
    attach_backend_capabilities(&mut front, &process_backend);
    if let Some(config) = process_backend.config_client() {
        front.stdio_config = Some(config.clone());
        match config.get() {
            Ok(snapshot) => {
                front.use_config_snapshot(snapshot, true);
                // The first child session, and later snapshots, inherit the
                // child-owned document rather than the startup local copy.
                session_config.user_config = Arc::clone(&front.user_config);
                session_config.active_model = front.active_model.clone();
            }
            Err(_) => front
                .state
                .notice("stdio backend configuration is unavailable"),
        }
    }
    front.state.set_session_label("s1");
    if stdio.is_some() {
        front.state.notice(
            "experimental stdio backend: the conversation runs in the sibling nxa-headless child",
        );
    }
    #[cfg(feature = "container")]
    let (backend_session, streams) =
        if session_config.execution == ExecutionMode::Container && stdio.is_none() {
            let Some((built, resolved_config)) = prepare_live_runtime_with_progress(
                session_config.clone(),
                process_backend.clone(),
                &mut terminal,
                &mut front,
            )
            .await?
            else {
                return Ok(InteractiveReport {
                    result: Ok(()),
                    unresolved_blocking: false,
                    close_warnings: Vec::new(),
                });
            };
            session_config = resolved_config;
            session_config.active_model = front.active_model.clone();
            front
                .state
                .set_toast("Container ready".to_owned(), TOAST_TTL);
            built
        } else {
            process_backend.create_session(&session_config)?
        };
    #[cfg(not(feature = "container"))]
    let (backend_session, streams) = process_backend.create_session(&session_config)?;
    if let Some(session) = backend_session.issued_id() {
        front.session = session.clone();
    }
    let process_backend = process_backend.with_template(session_config.clone());
    front.attach_live(
        backend_session.selection(),
        session_config.tools_root.as_deref(),
        session_config.execution,
    );
    let mut sessions = SessionRegistry::with_backend(
        SessionSlot {
            label: "s1".to_owned(),
            backend: backend_session,
            streams,
            front,
        },
        process_backend,
    );
    sessions.shared_history = session_source.scoped;
    sessions.catalog = catalog;
    sessions.workspace_added = workspace_added;
    if sessions.catalog.is_some() && sessions.active().front.active_model.is_none() {
        sessions.active_mut().front.catalog = sessions.catalog;
        connect::open(&mut sessions.active_mut().front);
    }
    let mut gate = RefreshGate::new(Duration::from_millis(
        sessions
            .active()
            .front
            .state
            .settings()
            .render
            .redraw_interval_ms,
    ));
    let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + TICK, TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    gate.request();

    let result = interactive_loop(&mut sessions, &mut gate, &mut terminal, &mut interval).await;

    // Quit, terminal, and error exits all pass through here: every slot
    // with no terminal outcome cancels and reconciles within a bounded
    // window before the terminal is restored.
    sessions.poll_maintenance();
    let mut unresolved_blocking = sessions.maintenance.is_some();
    let cancel_unknown = cancel_slots_before_reconcile(&mut sessions.slots).await;
    for slot in &mut sessions.slots {
        unresolved_blocking |=
            reconcile_events_after_stop(&slot.backend, &mut slot.streams, &mut slot.front).await;
    }
    let mut close_warnings: Vec<_> = sessions
        .slots
        .iter()
        .filter_map(|slot| exit_warning(&slot.front).map(|warning| (slot.label.clone(), warning)))
        .collect();
    for (slot, unknown) in sessions.slots.iter().zip(cancel_unknown) {
        if unknown {
            close_warnings.push((
                slot.label.clone(),
                "cancel outcome is unknown; do not blindly retry",
            ));
            unresolved_blocking = true;
        }
    }
    let report = InteractiveReport {
        result,
        unresolved_blocking,
        close_warnings,
    };
    // Close stdin, wait briefly, then kill and reap the child. Dropping the
    // slots first removes every session receiver and backend session clone.
    let backend = std::mem::replace(
        &mut sessions.backend,
        InProcessBackend::shutdown_placeholder(session_config.clone()),
    );
    drop(sessions);
    backend.shutdown(Duration::from_secs(5));
    Ok(report)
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

#[cfg(feature = "container")]
async fn startup_read_input(front: &mut Frontend) -> io::Result<bool> {
    // Drain queued startup keys before readiness is checked so an Enter
    // pressed during preparation cannot become a submission after handoff.
    while poll(Duration::ZERO)? {
        match read()? {
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                if handle_key_with_runtime(front, None, key).await {
                    return Ok(true);
                }
            }
            Event::Mouse(mouse) => {
                handle_mouse(front, mouse);
            }
            Event::Paste(text) => front.paste(&text),
            _ => {}
        }
    }
    Ok(false)
}

async fn interactive_loop(
    sessions: &mut SessionRegistry,
    gate: &mut RefreshGate,
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    interval: &mut tokio::time::Interval,
) -> io::Result<()> {
    let mut event_since_tick = false;
    let mut input_interval =
        tokio::time::interval_at(tokio::time::Instant::now() + INPUT_POLL, INPUT_POLL);
    input_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut input_ready = match InputReady::new() {
        Ok(input_ready) => input_ready,
        Err(_) => {
            sessions
                .active_mut()
                .front
                .state
                .notice("native input readiness unavailable; using periodic terminal polling");
            InputReady::default()
        }
    };
    loop {
        let mut dirty = false;
        #[cfg(feature = "session-tasks-internal")]
        {
            let slot = sessions.active_mut();
            dirty |= slot.front.tasks.poll(&mut slot.front.state, &slot.backend);
        }
        if sessions.workspace_added.swap(false, Ordering::Relaxed) {
            sessions
                .active_mut()
                .front
                .state
                .notice(crate::session_source::TUI_WORKSPACE_ADDED_NOTICE);
            dirty = true;
        }
        if let Some(notice) = sessions.active().backend.take_backend_notice() {
            sessions.active_mut().front.state.notice(&notice);
            dirty = true;
        }
        if sessions
            .backend
            .template()
            .diagnostics
            .as_ref()
            .is_some_and(|log| log.take_failure())
        {
            sessions.active_mut().front.state.notice(
                "local runtime diagnostic write failed; diagnostics may be missing (redirected stderr remains a fallback)",
            );
            dirty = true;
        }
        // Only the active slot is polled and drawn; background slots keep
        // buffering in their bounded channels until switched back to. The
        // borrow ends before the step is handled so a session switch inside
        // key handling can move the active index freely.
        draw_pending(gate, Instant::now(), || {
            draw(terminal, &mut sessions.active_mut().front)
        })?;
        let step = {
            let slot = sessions.active_mut();
            next_interactive_step(
                interval,
                &mut input_interval,
                &mut slot.streams.data,
                &mut slot.streams.control,
                &mut input_ready,
            )
            .await?
        };
        match step {
            // Both channels have reached their final closure.
            Some(LoopStep::Closed) => {
                let slot = sessions.active_mut();
                if let Some(notice) = slot.backend.take_backend_notice() {
                    slot.front.state.notice(&notice);
                }
                let drained = drain_available(
                    &mut slot.streams.data,
                    &mut slot.streams.control,
                    &mut slot.front.merger,
                );
                slot.front.apply_events(drained);
                let flushed = slot.front.merger.flush();
                slot.front.apply_events(flushed);
                slot.front.report_merger();
                slot.front.check_finalized(&slot.backend).await;
                let (result, warning) = closed_stream_outcome(&slot.front);
                slot.front.close_warning = warning;
                result?;
                draw(terminal, &mut slot.front)?;
                return Ok(());
            }
            Some(LoopStep::Event(event)) => {
                event_since_tick = true;
                // A terminal outcome stays on screen and the loop keeps
                // serving: the next `Accepted` submit adopts a new run.
                // Only quit, close, or an I/O error ends the loop. Stream
                // updates render through the gate at the end of the
                // iteration: drawing here as well would paint terminal
                // outcomes twice in one pass under output load.
                let slot = sessions.active_mut();
                if absorb(&mut slot.front, *event, &mut slot.streams) {
                    gate.request_terminal();
                }
                dirty = true;
            }
            None => {
                dirty |= sessions.poll_maintenance();
                let storage_busy = sessions.maintenance.is_some();
                let catalog = sessions.catalog;
                let batch = {
                    let slot = sessions.active_mut();
                    slot.front.catalog = catalog;
                    slot.front.storage_busy = storage_busy;
                    handle_key_batch(
                        &mut slot.front,
                        &slot.backend,
                        read_input,
                        MAX_KEYS_PER_TICK,
                    )
                    .await?
                };
                if batch.quit {
                    return Ok(());
                }
                if batch.handled > 0 {
                    dirty = true;
                    gate.request_input();
                    input_ready.defer(&mut input_interval);
                }
                dirty |= sessions.active_mut().front.poll_file_completions();
                let cmds = sessions.active_mut().front.take_session_cmds();
                for cmd in &cmds {
                    execute_session_command(sessions, cmd).await;
                    dirty = true;
                }
            }
            Some(LoopStep::Tick) => {
                dirty |= connect::poll(&mut sessions.active_mut().front);
                dirty |= sessions.poll_maintenance();
                dirty |= sessions.active_mut().front.poll_file_completions();
                // A just-expired copy toast needs one last frame to vanish;
                // without input the loop would otherwise hold it forever.
                dirty |= sessions.active_mut().front.state.poll_toast_expired();
                dirty |= sessions.active_mut().front.state.tick_tool_animation();
                dirty |= sessions.active_mut().front.state.tick_caret();
                let slot = sessions.active_mut();
                if !event_since_tick && slot.front.merger.has_pending() {
                    let flushed = slot.front.merger.flush();
                    slot.front.report_merger();
                    if !flushed.is_empty() {
                        // As above: leave the actual frame to the gate so a
                        // terminal outcome behind a reorder gap is painted
                        // once, not twice.
                        let terminal = slot.front.apply_events(flushed);
                        if terminal {
                            gate.request_terminal();
                        }
                        dirty = true;
                    }
                }
                event_since_tick = false;
            }
        }
        let slot = sessions.active_mut();
        if slot.front.check_finalized(&slot.backend).await {
            slot.front.finish_prompts();
            dirty = true;
        }
        dirty |= slot.front.drain_prompt(&slot.backend).await;
        if dirty {
            gate.request();
        }
        draw_pending(gate, Instant::now(), || {
            draw(terminal, &mut sessions.active_mut().front)
        })?;
    }
}

fn draw_pending(
    gate: &mut RefreshGate,
    now: Instant,
    draw_frame: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    if gate.ready(now) {
        draw_frame()?;
        gate.mark_drawn(now);
    }
    Ok(())
}

#[cfg(all(test, feature = "in-process"))]
mod refresh_loop_tests {
    use super::*;

    #[tokio::test]
    async fn input_poll_is_independent_of_maintenance_tick() {
        let (_data_tx, mut data) = mpsc::channel(1);
        let (_control_tx, mut control) = mpsc::channel(1);
        let mut maintenance = tokio::time::interval_at(tokio::time::Instant::now() + TICK, TICK);
        let mut input = tokio::time::interval(INPUT_POLL);
        let mut input_ready = InputReady::default();
        assert!(
            next_interactive_step(
                &mut maintenance,
                &mut input,
                &mut data,
                &mut control,
                &mut input_ready
            )
            .await
            .unwrap()
            .is_none()
        );
        assert!(INPUT_POLL < TICK);
    }

    #[tokio::test]
    async fn maintenance_tick_does_not_wait_for_input_poll() {
        let mut input_ready = InputReady::default();
        let (_data_tx, mut data) = mpsc::channel(1);
        let (_control_tx, mut control) = mpsc::channel(1);
        let mut maintenance = tokio::time::interval(TICK);
        let mut input = tokio::time::interval_at(
            tokio::time::Instant::now() + Duration::from_secs(60),
            INPUT_POLL,
        );
        assert!(matches!(
            tokio::time::timeout(
                Duration::from_secs(1),
                next_interactive_step(
                    &mut maintenance,
                    &mut input,
                    &mut data,
                    &mut control,
                    &mut input_ready
                )
            )
            .await,
            Ok(Ok(Some(LoopStep::Tick)))
        ));
    }

    #[test]
    fn initial_frame_is_immediate_and_later_frames_are_coalesced() {
        let now = Instant::now();
        let mut gate = RefreshGate::new(Duration::from_millis(33));
        let mut frames = 0;
        gate.request();
        draw_pending(&mut gate, now, || {
            frames += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(frames, 1);
        gate.request();
        draw_pending(&mut gate, now + Duration::from_millis(5), || {
            frames += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(frames, 1);
        draw_pending(&mut gate, now + Duration::from_millis(33), || {
            frames += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(frames, 2);
    }

    #[test]
    fn failed_frame_remains_pending() {
        let now = Instant::now();
        let mut gate = RefreshGate::new(TICK);
        gate.request();
        assert!(draw_pending(&mut gate, now, || Err(io::Error::other("draw failed"))).is_err());
        assert!(gate.ready(now));
    }

    #[test]
    fn input_frame_is_immediate_and_restarts_the_streaming_budget() {
        let now = Instant::now();
        let interval = Duration::from_millis(33);
        let mut gate = RefreshGate::new(interval);
        let mut frames = 0;
        gate.request();
        draw_pending(&mut gate, now, || {
            frames += 1;
            Ok(())
        })
        .unwrap();

        let input_at = now + INPUT_POLL;
        gate.request();
        assert!(!gate.ready(input_at), "stream updates remain coalesced");
        gate.request_input();
        gate.request();
        draw_pending(&mut gate, input_at, || {
            frames += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(frames, 2);
        assert!(
            !gate.ready(input_at),
            "input never leaves a duplicate frame"
        );

        gate.request();
        assert!(!gate.ready(now + interval));
        assert!(gate.ready(input_at + interval));
    }

    #[test]
    fn terminal_feedback_does_not_wait_for_the_preceding_input_frame() {
        let start = Instant::now();
        let mut gate = RefreshGate::new(Duration::from_millis(33));
        gate.request_input();
        draw_pending(&mut gate, start, || Ok(())).unwrap();
        let terminal_at = start + Duration::from_millis(1);
        gate.request_terminal();
        gate.request();
        assert!(
            draw_pending(&mut gate, terminal_at, || Err(io::Error::other(
                "draw failed"
            )))
            .is_err()
        );
        assert!(
            gate.ready(terminal_at),
            "failed terminal frames remain urgent"
        );
        let mut frames = 0;
        draw_pending(&mut gate, terminal_at, || {
            frames += 1;
            Ok(())
        })
        .unwrap();
        draw_pending(&mut gate, terminal_at, || {
            frames += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(frames, 1, "terminal outcomes draw once");
        gate.request();
        assert!(!gate.ready(terminal_at + Duration::from_millis(32)));
        assert!(gate.ready(terminal_at + Duration::from_millis(33)));
    }

    #[test]
    fn sustained_input_and_output_do_not_duplicate_frames() {
        let start = Instant::now();
        let mut gate = RefreshGate::new(Duration::from_millis(33));
        let mut frames = Vec::new();
        // Model one stream update per millisecond and a processed input batch
        // at each poll. This checks frame coalescing, not scheduler timing.
        for ms in 0..=1000 {
            gate.request();
            if ms % INPUT_POLL.as_millis() as u64 == 0 {
                gate.request_input();
            }
            let now = start + Duration::from_millis(ms);
            draw_pending(&mut gate, now, || {
                frames.push(ms);
                Ok(())
            })
            .unwrap();
            assert!(!gate.ready(now));
        }
        assert_eq!(frames, (0..=1000).step_by(20).collect::<Vec<_>>());

        // Once input stops, pending streaming updates resume the normal budget.
        gate.request();
        assert!(!gate.ready(start + Duration::from_millis(1032)));
        assert!(gate.ready(start + Duration::from_millis(1033)));
    }

    #[test]
    fn failed_input_frame_remains_immediate_until_drawn() {
        let now = Instant::now();
        let mut gate = RefreshGate::new(TICK);
        gate.mark_drawn(now);
        gate.request_input();
        let input_at = now + INPUT_POLL;
        assert!(
            draw_pending(&mut gate, input_at, || Err(io::Error::other("draw failed"))).is_err()
        );
        assert!(gate.ready(input_at));
        draw_pending(&mut gate, input_at, || Ok(())).unwrap();
        assert!(!gate.ready(input_at));
        gate.request();
        assert!(!gate.ready(input_at + INPUT_POLL));
    }
}

/// Merges one received event; when the terminal outcome is pending behind a
/// reorder gap, drains the remaining channel traffic first (every earlier
/// send is already queued), force-flushes missing sequences as counted gaps,
/// and applies the run's preceding text in order before the final outcome.
/// Returns true when the terminal was applied.
fn absorb(front: &mut Frontend, event: RunEvent, streams: &mut EventStreams) -> bool {
    let pushed = front.merger.push(event);
    let mut terminal = front.apply_events(pushed);
    if front.merger.has_terminal() {
        let drained = drain_available(&mut streams.data, &mut streams.control, &mut front.merger);
        terminal |= front.apply_events(drained);
        let flushed = front.merger.flush();
        terminal |= front.apply_events(flushed);
    }
    front.report_merger();
    terminal
}

/// Non-blocking drain of everything currently queued on both channels. The
/// runtime sends every event before the terminal outcome, so once the
/// terminal is observed this collects all preceding sends (or the channel
/// drops that created the gap).
fn drain_available(
    data: &mut mpsc::Receiver<RunEvent>,
    control: &mut mpsc::Receiver<RunEvent>,
    merger: &mut EventMerger,
) -> Vec<RunEvent> {
    let mut ready = Vec::new();
    while let Ok(event) = data.try_recv() {
        ready.extend(merger.push(event));
    }
    while let Ok(event) = control.try_recv() {
        ready.extend(merger.push(event));
    }
    ready
}

/// Cancels the live run (if any) and waits a bounded window for its terminal
/// outcome, applying merged events in order. Returns true when the run still
/// has no terminal outcome: native provider/tool work may still be running,
/// and no rollback or cleanup is claimed.
#[cfg(all(test, feature = "in-process"))]
async fn reconcile_after_stop(
    backend: &BackendSession,
    streams: &mut EventStreams,
    front: &mut Frontend,
    reason: &str,
) -> bool {
    let cancel_unknown = if let Some(command) = stop_cancel_command(front) {
        match tokio::time::timeout(RECONCILE_TIMEOUT, backend.handle(command)).await {
            Ok(reply) => {
                front
                    .state
                    .notice(&format!("{reason}: cancel reply {:?}", reply.reply()));
                false
            }
            Err(_) => {
                front.state.notice(&format!(
                    "{reason}: cancel outcome is unknown; do not blindly retry"
                ));
                true
            }
        }
    } else {
        false
    };
    cancel_unknown | reconcile_events_after_stop(backend, streams, front).await
}

fn stop_cancel_command(front: &mut Frontend) -> Option<nxa_core::Command> {
    if front.merger.is_finalized() {
        return None;
    }
    let run = front
        .merger
        .active_run()
        .cloned()
        .or_else(|| front.state.active_run().cloned())?;
    Some(cancel_command(front.next_request(), &run))
}

async fn reconcile_events_after_stop(
    backend: &BackendSession,
    streams: &mut EventStreams,
    front: &mut Frontend,
) -> bool {
    if front.merger.is_finalized() {
        front.check_finalized(backend).await;
        return false;
    }
    if front.merger.active_run().is_none() && front.state.active_run().is_none() {
        return false;
    }
    let deadline = Instant::now() + RECONCILE_TIMEOUT;
    let mut data_done = false;
    let mut control_done = false;
    while !front.merger.is_finalized() {
        if data_done && control_done {
            break;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        tokio::select! {
            biased;
            () = tokio::time::sleep(remaining) => break,
            result = async {
                tokio::select! {
                    event = streams.data.recv(), if !data_done => (true, event),
                    event = streams.control.recv(), if !control_done => (false, event),
                }
            } => match result {
                (_, Some(event)) => { let _ = absorb(front, event, streams); }
                (true, None) => data_done = true,
                (false, None) => control_done = true,
            }
        }
    }
    if !front.merger.is_finalized() {
        let flushed = front.merger.flush();
        front.report_merger();
        let _ = front.apply_events(flushed);
    }
    front.check_finalized(backend).await;
    !front.merger.is_finalized()
}

fn draw(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    front: &mut Frontend,
) -> io::Result<()> {
    let focus = front.focus;
    terminal
        .draw(|frame| {
            if let Some(dialog) = &front.connect {
                dialog.draw(frame, &front.state.settings().theme);
            } else {
                render(&mut front.state, frame.size(), frame.buffer_mut(), focus);
            }
        })
        .map_err(io::Error::other)?;
    Ok(())
}

fn exit_warning(front: &Frontend) -> Option<&'static str> {
    if let Some(warning) = front.close_warning {
        return Some(warning);
    }
    let current = front.merger.active_run().and_then(|run| {
        let completeness = if front.merger.is_finalized() && front.checked_run.as_ref() == Some(run)
        {
            front.snapshot_completeness
        } else {
            SnapshotCompleteness::Unknown
        };
        completeness_warning(completeness)
    });
    current.or(front
        .incomplete_run_seen
        .then_some("one or more run transcripts may be incomplete"))
}

/// Non-terminal fallback: drains the scripted run, denies any approval
/// (no user can confirm it), and prints the sanitized presentation
/// transcript with no escape codes. Deliberately demo-only wiring: this
/// path fires without a user present, so it must never resolve a live
/// adapter or touch the network. Callers pass [`build_runtime`], never
/// [`build_live_runtime`].
#[cfg(all(test, feature = "in-process"))]
async fn headless(
    backend: BackendSession,
    mut streams: EventStreams,
    session_config: SessionConfig,
) -> io::Result<()> {
    let session =
        SessionId::new(DEMO_SESSION).map_err(|_| io::Error::other("demo session id rejected"))?;
    let mut front = Frontend::with_config(session, session_config);
    let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + TICK, TICK);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let submit = submit_command(
        front.next_request(),
        front.session.clone(),
        DEMO_INPUT,
        DEMO_PROFILE,
        false,
    )
    .map_err(io::Error::other)?;
    let owns_pending_selection = front.prepare_run_selection();
    let reply = backend.handle(submit).await;
    settle_submit(&mut front, DEMO_INPUT, &reply, owns_pending_selection);

    let timed_out = tokio::time::timeout(HEADLESS_TIMEOUT, async {
        let mut event_since_tick = false;
        loop {
            match next_loop_step(&mut interval, &mut streams.data, &mut streams.control).await {
                LoopStep::Closed => {
                    let drained =
                        drain_available(&mut streams.data, &mut streams.control, &mut front.merger);
                    apply_headless(&backend, &mut front, drained).await;
                    let flushed = front.merger.flush();
                    apply_headless(&backend, &mut front, flushed).await;
                    front.report_merger();
                    break;
                }
                LoopStep::Event(event) => {
                    event_since_tick = true;
                    let pushed = front.merger.push(*event);
                    if apply_headless(&backend, &mut front, pushed).await {
                        break;
                    }
                    if front.merger.has_terminal() {
                        let drained = drain_available(
                            &mut streams.data,
                            &mut streams.control,
                            &mut front.merger,
                        );
                        if apply_headless(&backend, &mut front, drained).await {
                            break;
                        }
                        let flushed = front.merger.flush();
                        front.report_merger();
                        if apply_headless(&backend, &mut front, flushed).await {
                            break;
                        }
                    } else {
                        front.report_merger();
                    }
                }
                LoopStep::Tick => {
                    if !event_since_tick && front.merger.has_pending() {
                        let flushed = front.merger.flush();
                        front.report_merger();
                        if apply_headless(&backend, &mut front, flushed).await {
                            break;
                        }
                    }
                    event_since_tick = false;
                }
            }
        }
    })
    .await;

    let mut unresolved = false;
    if timed_out.is_err() {
        front.state.notice("headless drain timed out");
        unresolved =
            reconcile_after_stop(&backend, &mut streams, &mut front, "headless timeout").await;
    }
    ensure_headless_completeness(&mut front);
    if unresolved {
        eprintln!(
            "nxa-tui headless: run did not reconcile after cancellation; native provider/tool \
             work may still be running (no rollback claim)"
        );
    }
    println!("TEST-ONLY transcript (non-terminal fallback; approvals denied):");
    for line in front.state.transcript() {
        println!("{line}");
    }
    Ok(())
}

#[cfg(all(test, feature = "in-process"))]
fn ensure_headless_completeness(front: &mut Frontend) {
    if !front.merger.is_finalized()
        || front
            .merger
            .active_run()
            .is_none_or(|run| front.checked_run.as_ref() != Some(run))
    {
        front
            .state
            .notice("runtime content completeness is unknown; transcript may be incomplete");
    }
}

/// Applies merged headless events in order. Approvals are denied through the
/// runtime command path (no user can confirm them); returns true when the
/// terminal outcome was applied.
#[cfg(all(test, feature = "in-process"))]
async fn apply_headless(
    backend: &BackendSession,
    front: &mut Frontend,
    events: Vec<RunEvent>,
) -> bool {
    for event in events {
        if let EventPayload::ApprovalRequired(notice) = event.payload() {
            let reply = backend
                .handle(deny_notice_command(
                    front.next_request(),
                    event.run(),
                    notice,
                ))
                .await;
            front
                .state
                .notice(&format!("approval denied (no user): {:?}", reply.reply()));
        }
        let terminal = event.is_terminal();
        front.note_approval(&event);
        if !front.state.apply_event(&event) {
            front.state_rejected += 1;
        } else if let EventPayload::RunFinished(finished) = event.payload() {
            front.terminal_outcome = Some((event.run().clone(), finished.outcome()));
        }
        if terminal {
            front.record_model_use(event.run());
            front.report_merger();
            front.check_finalized(backend).await;
            return true;
        }
    }
    false
}

#[cfg(all(test, feature = "in-process"))]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyModifiers};
    use nxa_core::{AssistantText, PersistenceState, RunFinished, RunOutcome, TurnId};

    fn session() -> SessionId {
        SessionId::new("sess-test").expect("valid")
    }

    fn run_id(id: &str) -> RunId {
        RunId::new(id).expect("valid")
    }

    fn request(id: &str) -> RequestId {
        RequestId::new(id).expect("valid")
    }

    fn started(run: &RunId, seq: u64) -> RunEvent {
        RunEvent::new(
            session(),
            run.clone(),
            seq,
            EventPayload::RunStarted {
                request: request("req-test"),
            },
        )
    }

    fn text(run: &RunId, seq: u64, body: &str) -> RunEvent {
        RunEvent::new(
            session(),
            run.clone(),
            seq,
            EventPayload::AssistantTextDelta(
                AssistantText::new(TurnId::new("t1-0").expect("valid"), "item-0", body)
                    .expect("fragment builds"),
            ),
        )
    }

    fn finished(run: &RunId, seq: u64) -> RunEvent {
        RunEvent::new(
            session(),
            run.clone(),
            seq,
            EventPayload::RunFinished(
                RunFinished::new(RunOutcome::Completed, PersistenceState::Ephemeral, None)
                    .expect("terminal record builds"),
            ),
        )
    }

    fn interval() -> tokio::time::Interval {
        let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + TICK, TICK);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        interval
    }

    #[tokio::test]
    async fn shutdown_cancels_each_slot_before_waiting_for_events() {
        let mut slots = Vec::new();
        for index in 0..2 {
            let (runtime, streams) = build_runtime().unwrap();
            let run = run_id(&format!("orphan-{index}"));
            let mut front = Frontend::new(session());
            front.merger.adopt(&run);
            match stop_cancel_command(&mut front).unwrap() {
                nxa_core::Command::Cancel(command) => assert_eq!(command.run, run),
                _ => panic!("expected cancellation"),
            }
            slots.push(SessionSlot {
                label: format!("s{index}"),
                backend: runtime,
                streams,
                front,
            });
        }
        let unknown = tokio::time::timeout(
            RECONCILE_TIMEOUT * 2,
            cancel_slots_before_reconcile(&mut slots),
        )
        .await
        .expect("cancellation phase does not wait for terminal events");
        assert_eq!(unknown, vec![false, false]);
        for slot in slots {
            assert!(
                slot.front
                    .state
                    .transcript()
                    .iter()
                    .any(|line| line.contains("exit: cancel reply"))
            );
            assert!(!slot.front.merger.is_finalized());
        }
    }

    #[test]
    fn closed_stream_reports_run_completeness() {
        let mut front = Frontend::new(session());
        let (result, warning) = closed_stream_outcome(&front);
        assert!(result.is_ok());
        assert!(warning.is_none());

        let run = run_id("run-close-outcome");
        front.merger.adopt(&run);
        let (result, warning) = closed_stream_outcome(&front);
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("completeness is unknown")
        );
        assert!(warning.is_none());

        let events = front.merger.push(started(&run, 0));
        front.apply_events(events);
        let events = front.merger.push(finished(&run, 1));
        front.apply_events(events);
        let (result, warning) = closed_stream_outcome(&front);
        assert!(result.is_ok());
        assert!(warning.unwrap().contains("completeness is unknown"));

        front.checked_run = Some(run);
        front.snapshot_completeness = SnapshotCompleteness::Clean;
        let (result, warning) = closed_stream_outcome(&front);
        assert!(result.is_ok());
        assert!(warning.is_none());
        front.snapshot_completeness = SnapshotCompleteness::Truncated;
        assert!(
            closed_stream_outcome(&front)
                .1
                .unwrap()
                .contains("truncated")
        );
    }

    #[test]
    fn exit_and_headless_report_unpresented_or_unchecked_runs() {
        let run = run_id("run-exit");
        let mut front = Frontend::new(session());
        assert!(exit_warning(&front).is_none());
        front.merger.adopt(&run);
        assert!(exit_warning(&front).unwrap().contains("unknown"));
        let events = front.merger.push(started(&run, 0));
        front.apply_events(events);
        let events = front.merger.push(finished(&run, 1));
        front.apply_events(events);
        ensure_headless_completeness(&mut front);
        assert!(
            front
                .state
                .transcript()
                .iter()
                .any(|line| line.contains("completeness is unknown"))
        );
        front.checked_run = Some(run.clone());
        front.snapshot_completeness = SnapshotCompleteness::Truncated;
        assert!(exit_warning(&front).unwrap().contains("truncated"));
        // A drawn frame does not prove the notice was visible in the viewport.
        front.incomplete_run_seen = true;
        front.snapshot_completeness = SnapshotCompleteness::Clean;
        assert!(exit_warning(&front).unwrap().contains("run transcripts"));
        front.close_warning = Some("closed warning");
        assert_eq!(exit_warning(&front), Some("closed warning"));
    }

    #[test]
    fn presentation_gap_remains_visible_at_exit_after_a_later_clean_run() {
        let first = run_id("run-gap");
        let second = run_id("run-clean");
        let mut front = Frontend::new(session());
        front.merger.adopt(&first);
        let events = front.merger.push(started(&first, 0));
        front.apply_events(events);
        let events = front.merger.push(finished(&first, 2));
        front.apply_events(events);
        let events = front.merger.flush();
        front.apply_events(events);
        front.report_merger();
        assert!(front.incomplete_run_seen);

        front.merger.adopt(&second);
        let events = front.merger.push(started(&second, 0));
        front.apply_events(events);
        let events = front.merger.push(finished(&second, 1));
        front.apply_events(events);
        front.checked_run = Some(second);
        front.snapshot_completeness = SnapshotCompleteness::Clean;
        assert!(exit_warning(&front).unwrap().contains("run transcripts"));
    }

    #[tokio::test]
    async fn finalized_snapshot_reports_real_queue_saturation_once() {
        use nxa_core::{FinishReason, TurnFinished, Usage, UsageFinality};
        let mut limits = Limits::m0_test();
        limits.event_data_capacity = 1;
        let mut script = (0..20)
            .map(|index| ProviderEvent::TextDelta {
                item_key: format!("item-{index}"),
                text: "x".into(),
            })
            .collect::<Vec<_>>();
        script.push(ProviderEvent::TurnFinished(TurnFinished::new(
            FinishReason::Stop,
            Usage::new(None, None, UsageFinality::Final),
            None,
        )));
        let config = RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: true,
        };
        let (runtime, mut streams) =
            Runtime::try_new(config, Arc::new(FakeProvider::new(vec![script])), vec![]).unwrap();
        let runtime = BackendSession::from_runtime(runtime);
        let mut front = Frontend::new(session());
        let command = submit_command(
            front.next_request(),
            front.session.clone(),
            "task",
            DEMO_PROFILE,
            false,
        )
        .unwrap();
        let reply = runtime.handle(command).await;
        assert!(front.adopt_accepted(&reply));
        let terminal = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let event = streams.control.recv().await.unwrap();
                if event.is_terminal() {
                    break event;
                }
                absorb(&mut front, event, &mut streams);
            }
        })
        .await
        .unwrap();
        absorb(&mut front, terminal, &mut streams);
        assert!(front.merger.is_finalized());
        assert!(front.check_finalized(&runtime).await);
        assert!(
            front
                .state
                .transcript()
                .iter()
                .any(|line| line.contains("runtime content was truncated"))
        );
        assert!(!front.check_finalized(&runtime).await);
    }

    #[tokio::test]
    async fn real_control_outbox_exhaustion_shows_limit_and_truncation() {
        use nxa_core::{CallCandidate, FinishReason, TurnFinished, Usage, UsageFinality};
        let mut limits = Limits::m0_test();
        limits.event_control_capacity = 4;
        let mut script = (0..8)
            .map(|index| {
                ProviderEvent::ToolCallReady(
                    CallCandidate::new(
                        format!("item-{index}"),
                        format!("prov-ref-{index}"),
                        "host_read",
                        r#"{"path":"src"}"#,
                    )
                    .unwrap(),
                )
            })
            .collect::<Vec<_>>();
        script.push(ProviderEvent::TurnFinished(TurnFinished::new(
            FinishReason::ToolCalls,
            Usage::new(None, None, UsageFinality::Final),
            None,
        )));
        let config = RuntimeConfig {
            limits,
            policy: Policy::m0_test(),
            has_approval_handler: true,
        };
        let tools = vec![ToolRegistration::read(Arc::new(FakeTool::oversized(
            "host_read",
            4 * Limits::M0_TEST_TOOL_OUTPUT_BYTES,
        )))];
        let (runtime, mut streams) =
            Runtime::try_new(config, Arc::new(FakeProvider::new(vec![script])), tools).unwrap();
        let runtime = BackendSession::from_runtime(runtime);
        let mut front = Frontend::new(session());
        let command = submit_command(
            front.next_request(),
            front.session.clone(),
            "task",
            DEMO_PROFILE,
            false,
        )
        .unwrap();
        let reply = runtime.handle(command).await;
        assert!(front.adopt_accepted(&reply));
        let run = reply.run().unwrap().clone();
        // The frontend is paused (e.g. a background slot) until the run ends.
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let (_, snapshot) = runtime
                    .get_snapshot(GetSnapshotCommand {
                        request: front.next_request(),
                        run: run.clone(),
                    })
                    .await;
                if snapshot.is_some_and(|s| s.lifecycle() != RunLifecycle::Active) {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let event = streams.control.recv().await.unwrap();
                if absorb(&mut front, event, &mut streams) {
                    break;
                }
            }
        })
        .await
        .unwrap();
        assert!(front.merger.is_finalized());
        assert!(front.check_finalized(&runtime).await);
        let transcript = front.state.transcript().join("\n");
        assert!(transcript.contains("LimitReached"), "{transcript}");
        assert!(transcript.contains("runtime content was truncated"));
        assert!(exit_warning(&front).unwrap().contains("truncated"));
    }

    #[tokio::test]
    async fn multiline_paste_and_shift_enter_are_draft_edits_only() {
        let (backend, _streams) = build_runtime().unwrap();
        let mut front = Frontend::new(session());
        front.focus = Focus::Composer;
        let mut input = [
            Input::Paste("first\r\nsecond\rthird\n/quit\n".into()),
            Input::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::SHIFT)),
            Input::Paste("文字\tend\u{1b}\u{202e}".into()),
        ]
        .into_iter();
        let batch = handle_key_batch(&mut front, &backend, || Ok(input.next()), 8)
            .await
            .unwrap();
        assert!(!batch.quit);
        assert!(front.merger.active_run().is_none());
        assert_eq!(
            front.state.composer(),
            "first\nsecond\nthird\n/quit\n\n文字    end"
        );
        front.state.caret_left();
        front.paste("a\nb");
        assert!(front.state.composer().ends_with("ena\nbd"));
        let before = front.state.composer().to_owned();
        front.paste(&"x".repeat(nxa_core::commands::MAX_INPUT_BYTES));
        assert_eq!(front.state.composer(), before);
    }

    #[tokio::test]
    async fn queue_waits_for_reconciliation_and_keeps_new_draft() {
        let (backend, _streams) = build_runtime().unwrap();
        let mut front = Frontend::new(session());
        front.focus = Focus::Composer;
        let run = run_id("previous");
        front.merger.adopt(&run);
        let events = front.merger.push(started(&run, 0));
        front.apply_events(events);
        for (modifier, text) in [
            (KeyModifiers::SUPER, "first"),
            (KeyModifiers::CONTROL, "second"),
        ] {
            front.paste(text);
            handle_key(
                &mut front,
                &backend,
                KeyEvent::new(KeyCode::Enter, modifier),
            )
            .await;
            assert_eq!(front.state.composer(), "");
        }
        assert_eq!(front.state.queued_prompts, 2);
        front.paste("unsent");
        let events = front.merger.push(finished(&run, 1));
        front.apply_events(events);
        assert!(!front.drain_prompt(&backend).await);
        front.checked_run = Some(run);
        front.snapshot_completeness = SnapshotCompleteness::Unknown;
        front.finish_prompts();
        assert!(!front.drain_prompt(&backend).await);
        front.queue_command("resume");
        assert!(front.drain_prompt(&backend).await);
        assert_eq!(front.state.queued_prompts, 1);
        assert_eq!(front.state.composer(), "unsent");
        assert!(!front.drain_prompt(&backend).await);
        front.queue_command("");
        let (_, body) = front.state.local_document().unwrap();
        assert!(body.contains("second") && !body.contains("first"));
        front.queue_command("clear");
        assert_eq!(front.state.queued_prompts, 0);
    }

    #[tokio::test]
    async fn submit_preserves_draft_until_finalized_snapshot_checked() {
        let (runtime, _) = build_runtime().unwrap();
        let mut front = Frontend::new(session());
        let run = run_id("run-unknown");
        front.merger.adopt(&run);
        for c in "next task".chars() {
            front.state.composer_type(c);
        }
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        handle_key(&mut front, &runtime, enter).await;
        assert_eq!(front.state.composer(), "next task");
        let events = front.merger.push(started(&run, 0));
        front.apply_events(events);
        let events = front.merger.push(finished(&run, 1));
        front.apply_events(events);
        handle_key(&mut front, &runtime, enter).await;
        assert_eq!(front.state.composer(), "next task");
        assert!(front.check_finalized(&runtime).await);
        assert!(
            front
                .state
                .transcript()
                .iter()
                .any(|line| line.contains("completeness is unknown"))
        );
        assert!(!front.check_finalized(&runtime).await);
        handle_key(&mut front, &runtime, enter).await;
        assert_eq!(front.state.composer(), "");
    }

    #[tokio::test]
    async fn clean_finalized_snapshot_has_no_completeness_warning() {
        use nxa_core::{FinishReason, TurnFinished, Usage, UsageFinality};
        let provider =
            FakeProvider::new(vec![vec![ProviderEvent::TurnFinished(TurnFinished::new(
                FinishReason::Stop,
                Usage::new(None, None, UsageFinality::Final),
                None,
            ))]]);
        let config = RuntimeConfig {
            limits: Limits::m0_test(),
            policy: Policy::m0_test(),
            has_approval_handler: true,
        };
        let (runtime, mut streams) = Runtime::try_new(config, Arc::new(provider), vec![]).unwrap();
        let runtime = BackendSession::from_runtime(runtime);
        let mut front = Frontend::new(session());
        let command = submit_command(
            front.next_request(),
            front.session.clone(),
            "task",
            DEMO_PROFILE,
            false,
        )
        .unwrap();
        let reply = runtime.handle(command).await;
        assert!(front.adopt_accepted(&reply));
        let event = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let event = streams.control.recv().await.unwrap();
                if event.is_terminal() {
                    break event;
                }
                absorb(&mut front, event, &mut streams);
            }
        })
        .await
        .unwrap();
        absorb(&mut front, event, &mut streams);
        let mut mismatch = Frontend::new(session());
        let run = front.merger.active_run().unwrap().clone();
        mismatch.merger.adopt(&run);
        let events = mismatch.merger.push(started(&run, 0));
        mismatch.apply_events(events);
        let event = RunEvent::new(
            session(),
            run.clone(),
            1,
            EventPayload::RunFinished(
                RunFinished::new(RunOutcome::Cancelled, PersistenceState::Ephemeral, None).unwrap(),
            ),
        );
        let events = mismatch.merger.push(event);
        mismatch.apply_events(events);
        assert!(mismatch.check_finalized(&runtime).await);
        assert_eq!(
            mismatch.snapshot_completeness,
            SnapshotCompleteness::Unknown
        );
        assert!(front.check_finalized(&runtime).await);
        assert!(
            !front
                .state
                .transcript()
                .iter()
                .any(|line| line.contains("runtime content"))
        );
    }

    #[test]
    fn merger_yields_cross_channel_order_and_rejects_old_and_duplicate() {
        let run = run_id("run-1");
        let mut merger = EventMerger::new();
        merger.adopt(&run);
        // Cross-channel arrival order is arbitrary: terminal first, then a
        // buffered duplicate, a middle fragment, and the opening events.
        let arrivals = vec![
            finished(&run, 3),
            finished(&run, 3),
            text(&run, 2, " second"),
            started(&run, 0),
            text(&run, 1, "first"),
        ];
        let mut emitted = Vec::new();
        for event in arrivals {
            emitted.extend(merger.push(event));
        }
        let seqs: Vec<u64> = emitted.iter().map(|event| event.seq()).collect();
        assert_eq!(seqs, vec![0, 1, 2, 3], "contiguous cross-channel order");
        assert!(merger.is_finalized());
        assert_eq!(merger.gaps(), 0);

        // Older runs, duplicates, and post-terminal events never reopen it.
        assert!(merger.push(text(&run_id("run-0"), 0, "old")).is_empty());
        assert!(merger.push(text(&run, 2, "dup")).is_empty());
        assert!(merger.push(text(&run, 4, "late")).is_empty());
        assert_eq!(
            merger.rejected(),
            4,
            "buffered duplicate, old run, duplicate, and post-final"
        );
        assert_eq!(
            merger.push(finished(&run, 5)).len(),
            0,
            "terminal cannot repeat"
        );
    }

    #[test]
    fn force_flush_counts_gaps_without_reordering() {
        let run = run_id("run-2");
        let mut merger = EventMerger::new();
        merger.adopt(&run);
        assert_eq!(merger.push(text(&run, 0, "a")).len(), 1);
        assert!(
            merger.push(text(&run, 2, "c")).is_empty(),
            "seq 1 missing: held in the finite buffer"
        );
        assert!(merger.has_pending());
        let flushed = merger.flush();
        let seqs: Vec<u64> = flushed.iter().map(|event| event.seq()).collect();
        assert_eq!(seqs, vec![2]);
        assert_eq!(merger.gaps(), 1);
        // The missing sequence arriving late is rejected, never reordered in.
        assert!(merger.push(text(&run, 1, "b")).is_empty());
        assert_eq!(merger.rejected(), 1);
    }

    #[test]
    fn reorder_buffer_holds_a_full_runtime_backlog_without_skipping_gaps() {
        let run = run_id("run-3");
        let mut merger = EventMerger::new();
        merger.adopt(&run);
        let mut emitted = Vec::new();
        for seq in 1..=MAX_REORDER_EVENTS as u64 {
            emitted.extend(merger.push(text(&run, seq, "x")));
        }
        assert_eq!(merger.pending_len(), MAX_REORDER_EVENTS);
        emitted.extend(merger.push(text(&run, 0, "first")));
        assert_eq!(merger.gaps(), 0, "a delayed predecessor is not a gap");
        let seqs: Vec<u64> = emitted.iter().map(|event| event.seq()).collect();
        assert_eq!(seqs.len(), MAX_REORDER_EVENTS + 1);
        assert_eq!(seqs.first(), Some(&0));
        assert!(
            seqs.windows(2).all(|pair| pair[0] < pair[1]),
            "emission order is strictly increasing"
        );
        let flushed = merger.flush();
        let mut all = seqs;
        all.extend(flushed.iter().map(|event| event.seq()));
        assert!(all.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[tokio::test]
    async fn terminal_drains_preceding_text_before_final_outcome() {
        let run = run_id("run-4");
        let (data_tx, data_rx) = mpsc::channel(8);
        let (control_tx, control_rx) = mpsc::channel(8);
        let mut streams = EventStreams {
            data: data_rx,
            control: control_rx,
        };
        let mut front = Frontend::new(session());
        front.merger.adopt(&run);
        // The preceding sends are still queued when the terminal is received.
        data_tx.try_send(started(&run, 0)).expect("capacity");
        data_tx
            .try_send(text(&run, 1, "before terminal"))
            .expect("capacity");
        control_tx.try_send(finished(&run, 2)).expect("capacity");

        let terminal_event = streams.control.recv().await.expect("terminal queued");
        assert!(absorb(&mut front, terminal_event, &mut streams));
        assert!(front.merger.is_finalized());
        assert_eq!(front.state.last_seq(), Some(2));

        let transcript = front.state.transcript().join("\n");
        let before = transcript
            .find("before terminal")
            .expect("preceding text presented");
        let finish = transcript
            .find("finished: Completed")
            .expect("terminal outcome presented");
        assert!(
            before < finish,
            "preceding text is applied before the final outcome"
        );

        // A finalized run never reopens on late traffic.
        assert!(front.merger.push(text(&run, 3, "late")).is_empty());
        assert!(front.state.is_finished());
        assert_eq!(front.state.last_seq(), Some(2));
    }

    #[tokio::test]
    async fn persistent_interval_ticks_under_continuously_ready_events() {
        let (data_tx, data_rx) = mpsc::channel(4);
        let (control_tx, control_rx) = mpsc::channel(4);
        let data_task = tokio::spawn(async move {
            loop {
                if data_tx
                    .send(started(&run_id("synthetic"), 0))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        let control_task = tokio::spawn(async move {
            loop {
                if control_tx
                    .send(started(&run_id("synthetic"), 0))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut interval = interval();
        let observed = tokio::time::timeout(Duration::from_secs(2), async move {
            let mut data = data_rx;
            let mut control = control_rx;
            loop {
                if matches!(
                    next_loop_step(&mut interval, &mut data, &mut control).await,
                    LoopStep::Tick
                ) {
                    return true;
                }
            }
        })
        .await;
        data_task.abort();
        control_task.abort();
        assert_eq!(
            observed,
            Ok(true),
            "a persistent interval must not be starved by ready events"
        );
    }

    #[tokio::test]
    async fn key_batches_are_bounded_and_stop_on_quit() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        let keys: Vec<KeyEvent> = (0..100)
            .map(|_| KeyEvent::new(KeyCode::F(1), KeyModifiers::empty()))
            .collect();
        let mut index = 0;
        let batch = handle_key_batch(
            &mut front,
            &runtime,
            || {
                if index >= keys.len() {
                    return Ok(None);
                }
                let key = keys[index];
                index += 1;
                Ok(Some(Input::Key(key)))
            },
            MAX_KEYS_PER_TICK,
        )
        .await
        .expect("key source never fails");
        assert_eq!(batch.handled, MAX_KEYS_PER_TICK);
        assert!(!batch.quit);
        assert_eq!(index, MAX_KEYS_PER_TICK, "the batch stops at the bound");

        // The vim `:q` sequence ends the batch at once.
        front.focus = Focus::Viewport;
        let quit_keys = [
            KeyEvent::new(KeyCode::Char(':'), KeyModifiers::empty()),
            KeyEvent::new(KeyCode::Char('q'), KeyModifiers::empty()),
            KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
            KeyEvent::new(KeyCode::F(1), KeyModifiers::empty()),
        ];
        let mut index = 0;
        let batch = handle_key_batch(
            &mut front,
            &runtime,
            || {
                if index >= quit_keys.len() {
                    return Ok(None);
                }
                let key = quit_keys[index];
                index += 1;
                Ok(Some(Input::Key(key)))
            },
            MAX_KEYS_PER_TICK,
        )
        .await
        .expect("key source never fails");
        assert!(batch.quit);
        assert_eq!(batch.handled, 3);
    }

    #[tokio::test]
    async fn closed_channels_surface_as_closed_step() {
        let (data_tx, mut data_rx) = mpsc::channel::<RunEvent>(1);
        let (control_tx, mut control_rx) = mpsc::channel::<RunEvent>(1);
        drop(data_tx);
        drop(control_tx);
        let mut interval = interval();
        let step = next_loop_step(&mut interval, &mut data_rx, &mut control_rx).await;
        assert!(matches!(step, LoopStep::Closed));
    }

    #[tokio::test]
    async fn closed_data_waits_for_delayed_control_terminal_and_permit() {
        let (data_tx, mut data) = mpsc::channel(1);
        let (control_tx, mut control) = mpsc::channel(1);
        let permit = control_tx.reserve().await.expect("capacity");
        drop(data_tx);
        control.close();
        let mut interval = interval();
        let mut pending = Box::pin(next_loop_step(&mut interval, &mut data, &mut control));
        let is_pending = std::future::poll_fn(|cx| {
            std::task::Poll::Ready(std::future::Future::poll(pending.as_mut(), cx).is_pending())
        })
        .await;
        assert!(is_pending, "outstanding permits must keep the channel open");
        drop(pending);
        let run = run_id("permit-terminal");
        permit.send(finished(&run, 0));
        assert!(matches!(
            next_loop_step(&mut interval, &mut data, &mut control).await,
            LoopStep::Event(_)
        ));
        assert!(matches!(
            next_loop_step(&mut interval, &mut data, &mut control).await,
            LoopStep::Closed
        ));
    }

    #[tokio::test]
    async fn both_channels_make_progress_with_competing_traffic() {
        for terminal_on_data in [true, false] {
            let (data_tx, mut data) = mpsc::channel(32);
            let (control_tx, mut control) = mpsc::channel(32);
            let run = run_id("fair-channels");
            let (terminal_tx, busy_tx) = if terminal_on_data {
                (&data_tx, &control_tx)
            } else {
                (&control_tx, &data_tx)
            };
            terminal_tx.try_send(finished(&run, 0)).expect("capacity");
            for seq in 1..=16 {
                busy_tx.try_send(text(&run, seq, "busy")).expect("capacity");
            }
            let mut interval = interval();
            tokio::time::timeout(Duration::from_secs(1), async {
                loop {
                    match next_loop_step(&mut interval, &mut data, &mut control).await {
                        LoopStep::Event(event)
                            if matches!(event.payload(), EventPayload::RunFinished(_)) =>
                        {
                            break;
                        }
                        LoopStep::Closed => panic!("terminal lost"),
                        _ => {}
                    }
                }
            })
            .await
            .expect("terminal is not starved");
        }
    }

    #[test]
    fn busy_submit_keeps_draft_and_accepted_adopts_run() {
        let mut front = Frontend::new(session());
        front.state.composer_type('h');
        front.state.composer_type('i');
        let busy = CommandResponse::new(
            request("req-busy"),
            CommandReply::Busy,
            Some(run_id("run-1")),
        );
        assert!(!settle_submit(&mut front, "hi", &busy, false));
        assert_eq!(front.state.composer(), "hi", "Busy preserves the draft");
        assert!(front.merger.active_run().is_none(), "Busy adopts nothing");
        assert!(
            front
                .state
                .transcript()
                .iter()
                .all(|line| !line.starts_with("[User]")),
            "Busy records no submission"
        );

        let accepted = CommandResponse::new(
            request("req-ok"),
            CommandReply::Accepted,
            Some(run_id("run-2")),
        );
        assert!(settle_submit(&mut front, "hi", &accepted, false));
        assert_eq!(front.merger.active_run(), Some(&run_id("run-2")));
        assert!(
            front
                .state
                .transcript()
                .iter()
                .any(|line| line.starts_with("[User]")),
            "Accepted records the draft"
        );
    }

    #[tokio::test]
    async fn quit_while_approval_awaits_reconciles() {
        let (runtime, mut streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        let submit = submit_command(
            front.next_request(),
            front.session.clone(),
            DEMO_INPUT,
            DEMO_PROFILE,
            false,
        )
        .expect("valid submit builds");
        let reply = runtime.handle(submit).await;
        assert!(settle_submit(&mut front, DEMO_INPUT, &reply, false));

        let mut interval = interval();
        let deadline = Instant::now() + Duration::from_secs(5);
        while front.live_approval.is_none() && Instant::now() < deadline {
            match next_loop_step(&mut interval, &mut streams.data, &mut streams.control).await {
                LoopStep::Closed => break,
                LoopStep::Event(event) => {
                    let pushed = front.merger.push(*event);
                    front.apply_events(pushed);
                }
                LoopStep::Tick => {}
            }
        }
        assert!(
            front.live_approval.is_some(),
            "the scripted mutation reaches an approval"
        );

        let unresolved = reconcile_after_stop(&runtime, &mut streams, &mut front, "quit").await;
        assert!(
            !unresolved,
            "cancellation reconciles while an approval awaits"
        );
        assert!(front.merger.is_finalized());
    }

    #[tokio::test]
    async fn quit_path_cancels_and_reconciles_within_the_bound() {
        let (runtime, mut streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        let submit = submit_command(
            front.next_request(),
            front.session.clone(),
            DEMO_INPUT,
            DEMO_PROFILE,
            false,
        )
        .expect("valid submit builds");
        let reply = runtime.handle(submit).await;
        assert!(settle_submit(&mut front, DEMO_INPUT, &reply, false));
        let unresolved = reconcile_after_stop(&runtime, &mut streams, &mut front, "quit").await;
        assert!(
            !unresolved,
            "cancellation reconciles while the run awaits approval"
        );
        assert!(front.merger.is_finalized());
        assert!(front.state.is_finished());
    }
}

/// Coverage for the binary's private loop internals.
///
/// [`EventMerger`], the persistent tick, key batching, and quit
/// reconciliation live in this binary target and are therefore unreachable
/// from the library or integration tests. Each case below asserts the
/// documented invariant directly, reads private merger state where the
/// bound itself is the claim, and waits only inside an explicit bound.
#[cfg(all(test, feature = "in-process"))]
mod cov_main_private {
    use super::*;
    use crossterm::event::{KeyCode, KeyModifiers};
    use nxa_core::{AssistantText, PersistenceState, RunFinished, RunOutcome, TurnId};

    fn session() -> SessionId {
        SessionId::new("sess-cov").expect("valid")
    }

    fn run_id(id: &str) -> RunId {
        RunId::new(id).expect("valid")
    }

    fn request(id: &str) -> RequestId {
        RequestId::new(id).expect("valid")
    }

    fn started(run: &RunId, seq: u64) -> RunEvent {
        RunEvent::new(
            session(),
            run.clone(),
            seq,
            EventPayload::RunStarted {
                request: request("req-cov"),
            },
        )
    }

    fn text(run: &RunId, seq: u64, body: &str) -> RunEvent {
        RunEvent::new(
            session(),
            run.clone(),
            seq,
            EventPayload::AssistantTextDelta(
                AssistantText::new(TurnId::new("t1-0").expect("valid"), "item-0", body)
                    .expect("fragment builds"),
            ),
        )
    }

    fn finished(run: &RunId, seq: u64) -> RunEvent {
        RunEvent::new(
            session(),
            run.clone(),
            seq,
            EventPayload::RunFinished(
                RunFinished::new(RunOutcome::Completed, PersistenceState::Ephemeral, None)
                    .expect("terminal record builds"),
            ),
        )
    }

    fn seqs(events: &[RunEvent]) -> Vec<u64> {
        events.iter().map(|event| event.seq()).collect()
    }

    fn interval() -> tokio::time::Interval {
        let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + TICK, TICK);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        interval
    }

    /// Receivers whose senders are already gone: every read reports closed.
    fn closed_streams() -> EventStreams {
        let (data_tx, data_rx) = mpsc::channel::<RunEvent>(1);
        let (control_tx, control_rx) = mpsc::channel::<RunEvent>(1);
        drop(data_tx);
        drop(control_tx);
        EventStreams {
            data: data_rx,
            control: control_rx,
        }
    }

    /// A frontend holding a run the runtime never issued, so cancellation can
    /// never produce a terminal outcome for it.
    fn adopted_orphan() -> (RunId, Frontend) {
        let run = run_id("run-orphan");
        let mut front = Frontend::new(session());
        front.merger.adopt(&run);
        (run, front)
    }

    fn user_line_count(front: &Frontend) -> usize {
        front
            .state
            .transcript()
            .iter()
            .filter(|line| line.starts_with("[User]"))
            .count()
    }

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::empty())
    }

    #[test]
    fn merger_emits_reversed_cross_channel_traffic_once() {
        let run = run_id("run-reversed");
        let mut merger = EventMerger::new();
        merger.adopt(&run);

        // Fully reversed arrival, as two channels with no shared ordering can
        // deliver it: nothing is emitted until the head sequence shows up.
        let mut emitted = Vec::new();
        for seq in [4, 3, 2, 1, 0] {
            emitted.extend(merger.push(match seq {
                4 => finished(&run, seq),
                _ => text(&run, seq, "fragment"),
            }));
        }

        assert_eq!(seqs(&emitted), vec![0, 1, 2, 3, 4], "contiguous order");
        assert_eq!(
            emitted.iter().filter(|event| event.is_terminal()).count(),
            1,
            "the outcome is emitted exactly once"
        );
        assert_eq!(
            *emitted.last().expect("outcome emitted"),
            finished(&run, 4),
            "the terminal outcome is always last"
        );
        assert_eq!(merger.gaps(), 0);
        assert_eq!(merger.rejected(), 0);
        assert!(merger.is_finalized());
        assert!(!merger.has_pending());
        assert!(!merger.has_terminal());
    }

    #[test]
    fn merger_rejects_pre_adoption_old_duplicate_and_post_terminal_traffic() {
        let run = run_id("run-guard");
        let stale = run_id("run-previous");
        let mut merger = EventMerger::new();

        // Nothing is adopted yet: events are rejected, never guessed into a run.
        assert!(merger.push(started(&run, 0)).is_empty());
        assert_eq!(merger.rejected(), 1);
        assert!(merger.active_run().is_none());
        assert!(!merger.is_finalized());

        merger.adopt(&run);
        assert_eq!(merger.push(started(&run, 0)).len(), 1);
        assert!(merger.push(started(&stale, 1)).is_empty(), "no other run");
        assert!(
            merger.push(text(&run, 0, "older")).is_empty(),
            "an older sequence never reopens the stream"
        );
        assert!(merger.push(text(&run, 2, "held")).is_empty());
        assert!(
            merger.push(text(&run, 2, "duplicate")).is_empty(),
            "a duplicate inside the window is counted, not merged"
        );
        assert_eq!(
            seqs(&merger.push(started(&run, 1))),
            vec![1, 2],
            "the window drains contiguously"
        );
        assert_eq!(merger.gaps(), 0);
        assert_eq!(
            merger.rejected(),
            4,
            "pre-adoption, other run, older sequence, duplicate"
        );

        assert_eq!(merger.push(finished(&run, 3)).len(), 1);
        assert!(merger.is_finalized());
        assert!(merger.push(finished(&run, 4)).is_empty(), "one outcome");
        assert!(
            merger.push(text(&run, 4, "late")).is_empty(),
            "post-terminal text is rejected"
        );
        assert!(
            merger.push(started(&stale, 5)).is_empty(),
            "a next run is adopted explicitly, never implicitly"
        );
        assert_eq!(merger.rejected(), 7);
        assert!(!merger.has_pending());
        assert_eq!(
            merger.push(started(&stale, 5)).len(),
            0,
            "the rejection is stable, not a retry"
        );
        assert_eq!(merger.rejected(), 8);
    }

    #[test]
    fn adopt_resets_a_held_window_for_the_next_accepted_run() {
        let first = run_id("run-first");
        let second = run_id("run-second");
        let mut merger = EventMerger::new();
        merger.adopt(&first);
        assert_eq!(merger.push(text(&first, 0, "head")).len(), 1);
        assert!(merger.push(text(&first, 2, "held")).is_empty());
        assert!(merger.has_pending());

        merger.adopt(&second);
        assert_eq!(merger.active_run(), Some(&second));
        assert!(!merger.has_pending(), "the reorder window is dropped");
        assert!(!merger.has_terminal());
        assert!(!merger.is_finalized(), "a new accepted run reopens it");
        assert!(
            merger.push(text(&first, 1, "stray")).is_empty(),
            "the previous run can no longer merge"
        );
        assert_eq!(
            merger.push(started(&second, 0)).len(),
            1,
            "the next run starts at sequence 0"
        );
        assert_eq!(merger.gaps(), 0, "a discarded window is not a gap");
    }

    #[test]
    fn flush_counts_missing_sequences_without_reordering() {
        let run = run_id("run-gap");
        let mut merger = EventMerger::new();
        merger.adopt(&run);
        assert_eq!(seqs(&merger.push(text(&run, 0, "head"))), vec![0]);
        assert!(
            merger.push(text(&run, 3, "tail")).is_empty(),
            "sequences 1 and 2 never arrived"
        );
        assert!(merger.has_pending());

        let flushed = merger.flush();
        assert_eq!(
            seqs(&flushed),
            vec![3],
            "only what arrived is emitted, in sequence order"
        );
        assert_eq!(merger.gaps(), 2, "each missing sequence is counted");
        assert!(!merger.has_pending());
        assert!(merger.flush().is_empty(), "an empty flush is a no-op");
        assert_eq!(merger.gaps(), 2, "an empty flush counts nothing");

        // The missing sequences arriving late are rejected, never reordered in.
        assert!(merger.push(text(&run, 1, "late")).is_empty());
        assert!(merger.push(text(&run, 2, "late")).is_empty());
        assert_eq!(merger.rejected(), 2);
        assert_eq!(merger.gaps(), 2, "rejection never rewrites the count");

        // A window whose head is contiguous counts only the real head gap.
        let mut contiguous = EventMerger::new();
        contiguous.adopt(&run);
        assert!(contiguous.push(text(&run, 5, "x")).is_empty());
        assert!(contiguous.push(text(&run, 6, "y")).is_empty());
        assert_eq!(seqs(&contiguous.flush()), vec![5, 6]);
        assert_eq!(contiguous.gaps(), 5, "sequences 0 through 4 never arrived");
        assert!(!contiguous.has_pending());
    }

    #[test]
    fn saturated_presentation_window_counts_gaps_and_rejects_late_predecessors() {
        let run = run_id("run-saturated");
        let mut merger = EventMerger(OrderedEventConsumer::new(2));
        merger.adopt(&run);
        assert!(merger.push(text(&run, 1, "one")).is_empty());
        assert!(merger.push(text(&run, 2, "two")).is_empty());

        assert_eq!(seqs(&merger.push(finished(&run, 3))), vec![1, 2, 3]);
        assert_eq!(merger.gaps(), 1);
        assert!(merger.is_finalized());
        assert!(!merger.has_pending());
        assert!(merger.push(text(&run, 0, "late predecessor")).is_empty());
        assert_eq!(merger.rejected(), 1);
        assert_eq!(merger.gaps(), 1);
    }

    #[test]
    fn reorder_window_holds_the_runtime_backlog_until_the_gap_arrives() {
        let run = run_id("run-window");
        let mut merger = EventMerger::new();
        merger.adopt(&run);

        for seq in 1..=MAX_REORDER_EVENTS as u64 {
            assert!(merger.push(text(&run, seq, "x")).is_empty());
            assert!(
                merger.pending_len() <= MAX_REORDER_EVENTS,
                "the reorder window is finite"
            );
        }
        assert_eq!(
            merger.pending_len(),
            MAX_REORDER_EVENTS,
            "a full window still holds every buffered event"
        );

        // A full reorder buffer is not evidence that the gap is lost: a
        // predecessor may still be queued on the other bounded channel.
        let emitted = seqs(&merger.push(text(&run, 0, "first")));
        assert_eq!(emitted.len(), MAX_REORDER_EVENTS + 1);
        assert_eq!(emitted.first(), Some(&0));
        assert_eq!(emitted.last(), Some(&(MAX_REORDER_EVENTS as u64)));
        assert!(
            emitted.windows(2).all(|pair| pair[0] < pair[1]),
            "emission stays strictly ordered when the gap is filled"
        );
        assert_eq!(merger.gaps(), 0);
        assert!(!merger.has_pending());
    }

    #[tokio::test]
    async fn absorb_drains_preceding_text_before_the_terminal_outcome() {
        let run = run_id("run-absorb");
        let (data_tx, data_rx) = mpsc::channel(8);
        let (control_tx, control_rx) = mpsc::channel(8);
        let mut streams = EventStreams {
            data: data_rx,
            control: control_rx,
        };
        let mut front = Frontend::new(session());
        front.merger.adopt(&run);

        // The control channel delivers the outcome first; every earlier send is
        // still queued, and sequence 3 is dropped by the data channel.
        data_tx.try_send(started(&run, 0)).expect("capacity");
        data_tx.try_send(text(&run, 1, "alpha")).expect("capacity");
        data_tx.try_send(text(&run, 2, "omega")).expect("capacity");
        control_tx.try_send(finished(&run, 4)).expect("capacity");

        let outcome = streams.control.recv().await.expect("outcome queued");
        assert!(absorb(&mut front, outcome, &mut streams));

        assert!(front.merger.is_finalized());
        assert!(!front.merger.has_terminal(), "the pending outcome drained");
        assert!(!front.merger.has_pending());
        assert_eq!(front.merger.gaps(), 1, "only sequence 3 was missing");
        assert_eq!(front.state.last_seq(), Some(4));
        assert!(front.state.is_finished());
        assert_eq!(
            front.state_rejected, 0,
            "every drained event belonged to the adopted run"
        );

        // Same-item fragments may coalesce into one entry, so ordering is
        // asserted on the presented byte stream rather than per line.
        let transcript = front.state.transcript().join("\n");
        let at = |needle: &str| {
            transcript
                .find(needle)
                .unwrap_or_else(|| panic!("{needle} is presented"))
        };
        assert!(at("alpha") < at("omega"), "channel order is restored");
        assert!(
            at("omega") < at("finished: Completed"),
            "preceding text is applied before the final outcome"
        );
        assert!(
            transcript.contains("presentation gap: 1 event(s) missing"),
            "a dropped sequence is reported, not hidden"
        );

        // A finalized run never reopens on late traffic.
        let before = front.state.transcript().len();
        assert!(!absorb(&mut front, text(&run, 5, "late"), &mut streams));
        assert!(front.merger.is_finalized());
        assert_eq!(front.state.last_seq(), Some(4), "the run is not extended");
        assert_eq!(
            front.state.transcript().len() - before,
            2,
            "one notice entry records the rejection"
        );
        assert!(
            front
                .state
                .transcript()
                .iter()
                .any(|line| line.contains("1 old, duplicate, or post-terminal event(s) rejected")),
            "the rejection is surfaced explicitly"
        );
    }

    #[tokio::test]
    async fn accepted_submit_adopts_the_run_and_takes_the_draft() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        front.state.composer_type('h');
        front.state.composer_type('i');

        let first = front.next_request();
        assert_eq!(first.as_str(), "req-tui-1", "requests are per frontend");
        let command = submit_command(
            first,
            front.session.clone(),
            front.state.composer(),
            DEMO_PROFILE,
            false,
        )
        .expect("valid submit builds");
        let reply = runtime.handle(command).await;
        assert_eq!(reply.reply(), CommandReply::Accepted);
        assert!(settle_submit(&mut front, "hi", &reply, false));
        assert_eq!(front.merger.active_run(), reply.run());
        assert_eq!(user_line_count(&front), 1, "the accepted draft is recorded");

        let stashed = front.state.composer_take();
        assert_eq!(stashed, "hi", "the recorded draft is the cleared draft");

        // An `Accepted` reply carrying no run identity records the draft but
        // adopts nothing, so no event can be attributed to it.
        front.state.composer_type('?');
        let orphan = CommandResponse::new(front.next_request(), CommandReply::Accepted, None);
        assert!(settle_submit(&mut front, "?", &orphan, false));
        assert_eq!(
            front.merger.active_run(),
            reply.run(),
            "no run identity is invented"
        );
        assert_eq!(user_line_count(&front), 2);
        assert_eq!(front.state.composer(), "?", "the caller owns the clear");
    }

    #[tokio::test]
    async fn busy_and_rejected_submits_preserve_the_draft() {
        let mut front = Frontend::new(session());
        front.state.composer_type('h');
        front.state.composer_type('i');
        let draft = front.state.composer().to_owned();
        let live = run_id("run-live");

        let busy =
            CommandResponse::new(front.next_request(), CommandReply::Busy, Some(live.clone()));
        assert!(!settle_submit(&mut front, &draft, &busy, false));
        assert_eq!(front.state.composer(), "hi", "Busy preserves the draft");
        assert!(
            front.merger.active_run().is_none(),
            "Busy adopts nothing, even with a run attached"
        );
        assert_eq!(user_line_count(&front), 0, "Busy records no submission");
        assert!(
            front
                .state
                .transcript()
                .iter()
                .any(|line| line.contains("submit not accepted (Busy); draft preserved")),
            "the refusal is reported with the preserved draft"
        );

        let rejected = CommandResponse::new(
            front.next_request(),
            CommandReply::Rejected,
            Some(live.clone()),
        );
        assert!(!settle_submit(&mut front, &draft, &rejected, false));
        assert_eq!(front.state.composer(), "hi", "a refusal preserves it too");
        assert!(front.merger.active_run().is_none());
        assert_eq!(user_line_count(&front), 0);
        assert_eq!(
            front.request_counter, 2,
            "each submit attempt has its own request identity"
        );

        // Retyping after a refusal keeps the same draft: only the accepted
        // reply records it, and clearing it stays the caller's job.
        front.state.composer_backspace();
        let retried = front.state.composer().to_owned();
        assert_eq!(retried, "h", "editing after a refusal stays local");
        assert!(!front.adopt_accepted(&busy), "a refusal is not retried");
        let accepted = CommandResponse::new(
            front.next_request(),
            CommandReply::Accepted,
            Some(live.clone()),
        );
        assert!(settle_submit(&mut front, &retried, &accepted, false));
        assert_eq!(front.merger.active_run(), Some(&live));
        assert_eq!(user_line_count(&front), 1, "recorded exactly once");
        assert_eq!(front.state.composer(), "h", "the draft is untouched");
        assert_eq!(front.state.composer_take(), "h");
    }

    #[tokio::test]
    async fn blank_submit_never_reaches_the_runtime_and_quit_keys_exit() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        for _ in 0..3 {
            front.state.composer_type(' ');
        }
        let enter = press(KeyCode::Enter);

        assert!(!handle_key(&mut front, &runtime, enter).await);
        assert_eq!(front.state.composer(), "   ", "a blank draft is untouched");
        assert_eq!(
            front.request_counter, 0,
            "no command is built for a blank draft"
        );
        assert!(front.merger.active_run().is_none());
        assert_eq!(user_line_count(&front), 0);

        // The vim `:q` sequence leaves the loop from the viewport.
        front.focus = Focus::Viewport;
        assert!(
            !handle_key(&mut front, &runtime, press(KeyCode::Char(':'))).await,
            "arming consumes the colon"
        );
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('q'))).await);
        assert!(handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);

        // `Ctrl+C` with a non-empty draft clears it first instead of
        // cancelling or quitting; the next press exits when idle.
        assert!(
            !handle_key(
                &mut front,
                &runtime,
                KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
            )
            .await
        );
        assert_eq!(front.state.composer(), "", "the draft is cleared first");
        assert!(!front.state.can_cancel());
        assert!(
            handle_key(
                &mut front,
                &runtime,
                KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)
            )
            .await
        );
        assert_eq!(
            front.request_counter, 0,
            "neither quit path issues a runtime command"
        );
    }

    #[tokio::test]
    async fn persistent_ticks_fire_while_one_channel_stays_permanently_ready() {
        let (data_tx, data_rx) = mpsc::channel(4);
        // Held open and never written, so the control channel stays a pending
        // (never closed, never ready) branch of the select.
        let (_control_tx, control_rx) = mpsc::channel::<RunEvent>(4);
        let run = run_id("run-pressure");
        let flood = tokio::spawn(async move {
            while data_tx.send(text(&run, 0, "flood")).await.is_ok() {
                // Keep the channel permanently ready.
            }
        });

        let mut interval = interval();
        let observed = tokio::time::timeout(Duration::from_secs(3), async move {
            let mut data = data_rx;
            let mut control = control_rx;
            let mut ticks = 0usize;
            let mut events = 0usize;
            // The control channel stays open and empty: only data is ever ready.
            while ticks < 3 {
                match next_loop_step(&mut interval, &mut data, &mut control).await {
                    LoopStep::Tick => ticks += 1,
                    LoopStep::Event(_) => events += 1,
                    LoopStep::Closed => break,
                }
            }
            (ticks, events)
        })
        .await;
        flood.abort();

        let (ticks, events) = observed.expect("the tick deadline keeps arriving");
        assert_eq!(ticks, 3, "a ready channel never starves the tick");
        assert!(events > 0, "events are still applied between ticks");
    }

    #[tokio::test]
    async fn key_batches_stop_at_their_bound_and_skip_non_press_kinds() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());

        // A zero bound never polls the key source at all.
        let mut reads = 0;
        let batch = handle_key_batch(
            &mut front,
            &runtime,
            || {
                reads += 1;
                Ok(Some(Input::Key(press(KeyCode::F(1)))))
            },
            0,
        )
        .await
        .expect("key source never fails");
        assert_eq!(batch.handled, 0);
        assert!(!batch.quit);
        assert_eq!(reads, 0, "a zero bound reads nothing");

        // A burst longer than the bound stops reading and leaves the rest for
        // a later tick.
        let mut index = 0;
        let batch = handle_key_batch(
            &mut front,
            &runtime,
            || {
                index += 1;
                Ok(Some(Input::Key(press(KeyCode::F(1)))))
            },
            4,
        )
        .await
        .expect("key source never fails");
        assert_eq!(batch.handled, 4);
        assert!(!batch.quit);
        assert_eq!(index, 4, "the unread remainder stays queued");

        // Release and autorepeat consume a slot but produce no action.
        let kinds = [
            KeyEvent::new_with_kind(KeyCode::F(2), KeyModifiers::empty(), KeyEventKind::Release),
            KeyEvent::new_with_kind(KeyCode::F(2), KeyModifiers::empty(), KeyEventKind::Repeat),
            press(KeyCode::F(5)),
        ];
        let mut index = 0;
        let batch = handle_key_batch(
            &mut front,
            &runtime,
            || {
                let key = kinds.get(index).copied().map(Input::Key);
                index += 1;
                Ok(key)
            },
            3,
        )
        .await
        .expect("key source never fails");
        assert_eq!(index, 3, "the batch still stops at its bound");
        assert_eq!(batch.handled, 1, "only presses are handled");
        assert!(!batch.quit);

        // A quit ends the batch at once: the rest of the burst is unread.
        front.focus = Focus::Viewport;
        let burst = [
            press(KeyCode::Char(':')),
            press(KeyCode::Char('q')),
            press(KeyCode::Enter),
            press(KeyCode::F(1)),
        ];
        let mut index = 0;
        let batch = handle_key_batch(
            &mut front,
            &runtime,
            || {
                let key = burst.get(index).copied().map(Input::Key);
                index += 1;
                Ok(key)
            },
            8,
        )
        .await
        .expect("key source never fails");
        assert!(batch.quit, "the loop exits on the quit key");
        assert_eq!(batch.handled, 3);
        assert_eq!(index, 3, "no key after the quit is handled");

        // A failing key source surfaces as an error, never a silent empty batch.
        let failed = handle_key_batch(
            &mut front,
            &runtime,
            || Err(io::Error::other("key source failed")),
            4,
        )
        .await;
        let error = match failed {
            Ok(_) => panic!("a failing key source is never an empty batch"),
            Err(error) => error,
        };
        assert_eq!(error.to_string(), "key source failed");
    }

    #[tokio::test]
    async fn quit_key_exits_the_batch_then_reconciles_the_live_run() {
        let (runtime, mut streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        let submit = submit_command(
            front.next_request(),
            front.session.clone(),
            DEMO_INPUT,
            DEMO_PROFILE,
            false,
        )
        .expect("valid submit builds");
        let reply = runtime.handle(submit).await;
        assert!(settle_submit(&mut front, DEMO_INPUT, &reply, false));
        assert!(front.merger.active_run().is_some());

        // The user quits before any event has been merged.
        front.focus = Focus::Viewport;
        let quit_keys = [
            KeyEvent::new(KeyCode::Char(':'), KeyModifiers::empty()),
            KeyEvent::new(KeyCode::Char('q'), KeyModifiers::empty()),
            KeyEvent::new(KeyCode::Enter, KeyModifiers::empty()),
        ];
        let mut index = 0;
        let batch = handle_key_batch(
            &mut front,
            &runtime,
            || {
                let key = quit_keys.get(index).copied().map(Input::Key);
                index += 1;
                Ok(key)
            },
            MAX_KEYS_PER_TICK,
        )
        .await
        .expect("key source never fails");
        assert!(batch.quit);
        assert_eq!(batch.handled, 3);
        assert!(
            !front.merger.is_finalized(),
            "quitting early leaves the run live"
        );

        let unresolved = reconcile_after_stop(&runtime, &mut streams, &mut front, "quit").await;
        assert!(!unresolved, "the bounded window reconciles the run");
        assert!(front.merger.is_finalized());
        assert!(front.state.is_finished());
        assert!(
            front
                .state
                .transcript()
                .iter()
                .any(|line| line.starts_with("quit: cancel reply")),
            "the reconcile records the cancel reply on the transcript"
        );
    }

    #[tokio::test]
    async fn reconcile_is_skipped_for_a_finalized_or_absent_run() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");

        // A finalized run needs no cancellation, but its snapshot is checked.
        let done_run = run_id("run-done");
        let mut done = Frontend::new(session());
        done.merger.adopt(&done_run);
        assert_eq!(done.merger.push(started(&done_run, 0)).len(), 1);
        assert_eq!(done.merger.push(finished(&done_run, 1)).len(), 1);
        assert!(done.merger.is_finalized());
        let mut streams = closed_streams();
        assert!(
            !reconcile_after_stop(&runtime, &mut streams, &mut done, "quit").await,
            "an already finalized run needs no cancellation"
        );
        assert!(
            done.state
                .transcript()
                .iter()
                .any(|line| line.contains("completeness is unknown"))
        );
        assert!(
            !done
                .state
                .transcript()
                .iter()
                .any(|line| line.contains("cancel reply"))
        );
        assert!(done.merger.is_finalized());

        // No run was ever adopted and none is live in the state: nothing to
        // cancel, so the stop path reports no outstanding work.
        let mut idle = Frontend::new(session());
        assert!(idle.merger.active_run().is_none());
        assert!(idle.state.active_run().is_none());
        assert!(!idle.state.can_cancel());
        assert!(!reconcile_after_stop(&runtime, &mut streams, &mut idle, "quit").await);
        assert_eq!(
            idle.state.transcript().len(),
            0,
            "an idle session records nothing"
        );
    }

    #[tokio::test]
    async fn reconcile_reports_unresolved_when_no_terminal_outcome_arrives() {
        let (runtime, mut streams) = build_runtime().expect("demo wiring is valid");

        // Closed channels stop the wait at once; the run is still live, so
        // unresolved work is reported instead of claimed clean.
        let (_run, mut front) = adopted_orphan();
        let mut closed = closed_streams();
        let started = Instant::now();
        assert!(
            reconcile_after_stop(&runtime, &mut closed, &mut front, "quit").await,
            "a run with no terminal outcome is reported, not hidden"
        );
        assert!(!front.merger.is_finalized());
        assert!(started.elapsed() < RECONCILE_TIMEOUT, "no window is wasted");
        assert!(
            front
                .state
                .transcript()
                .iter()
                .any(|line| line.starts_with("quit: cancel reply")),
            "the attempted cancellation is still recorded"
        );

        // Open but silent channels wait out the bound, then report unresolved.
        let (_run, mut stalled) = adopted_orphan();
        let started = Instant::now();
        assert!(
            reconcile_after_stop(&runtime, &mut streams, &mut stalled, "quit").await,
            "the reconcile never claims a rollback it did not observe"
        );
        let waited = started.elapsed();
        assert!(
            waited >= RECONCILE_TIMEOUT,
            "the cancellation window is bounded from below, got {waited:?}"
        );
        assert!(
            waited < RECONCILE_TIMEOUT * 4,
            "the window is a bound, not a hang, got {waited:?}"
        );
        assert!(!stalled.merger.is_finalized());
        assert!(!stalled.state.is_finished(), "no outcome is fabricated");
    }
}

#[cfg(all(test, feature = "container"))]
mod container_startup_tests {
    use super::*;
    use std::future::{Future, poll_fn};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::task::Poll;

    #[tokio::test]
    async fn readiness_preserves_the_frontend_and_enables_explicit_submit() {
        use crossterm::event::{KeyCode, KeyModifiers};

        let (release_prepare, prepare_gate) = std::sync::mpsc::channel();
        let mut release_prepare = Some(release_prepare);
        let mut front = Frontend::new(SessionId::new("startup-ui").unwrap());
        let mut typed = false;
        let prepared = prepare_container_with_progress(
            move || {
                prepare_gate.recv_timeout(Duration::from_secs(5)).unwrap();
                build_runtime()
            },
            &mut front,
            async |front| {
                if !typed {
                    typed = true;
                    for code in [KeyCode::Char('q'), KeyCode::Char('u'), KeyCode::Enter] {
                        assert!(
                            !handle_key_with_runtime(
                                front,
                                None,
                                KeyEvent::new(code, KeyModifiers::NONE)
                            )
                            .await
                        );
                    }
                    front.state.caret_left();
                    front.state.open_help();
                }
                Ok(false)
            },
            |front, message| {
                assert!(front.state.help_open());
                assert_eq!(front.state.composer(), "qu");
                front.state.set_toast(message.to_owned(), TOAST_TTL);
                let area = ratatui::layout::Rect::new(0, 0, 100, 30);
                let mut buffer = ratatui::buffer::Buffer::empty(area);
                render(&mut front.state, area, &mut buffer, front.focus);
                let text: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
                assert!(text.contains("nxa"));
                assert!(!text.contains("Container startup"));
                if let Some(release) = release_prepare.take() {
                    release.send(()).unwrap();
                }
                Ok(())
            },
        )
        .await
        .unwrap();
        let (runtime, _streams) = prepared.expect("preparation succeeds without quitting");
        assert_eq!(front.state.composer(), "qu");
        assert!(front.state.help_open());
        assert_eq!(front.focus, Focus::Composer);
        assert_eq!(front.request_counter, 0, "readiness never auto-submits");
        assert!(front.state.active_run().is_none());
        front.state.dismiss_overlay();
        front.state.composer_type('x');
        assert_eq!(front.state.composer(), "qxu", "caret position is retained");
        assert!(
            !handle_key(
                &mut front,
                &runtime,
                KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
            )
            .await
        );
        assert_eq!(front.request_counter, 1);
        assert!(front.state.composer().is_empty());
    }

    struct Resource {
        cleanup_started: Option<tokio::sync::oneshot::Sender<()>>,
        release_cleanup: std::sync::mpsc::Receiver<()>,
        cleaned: Arc<AtomicBool>,
    }

    impl Drop for Resource {
        fn drop(&mut self) {
            let _ = self.cleanup_started.take().unwrap().send(());
            self.release_cleanup
                .recv_timeout(Duration::from_secs(5))
                .expect("test must release cleanup");
            self.cleaned.store(true, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn startup_io_failures_wait_for_preparation_and_cleanup() {
        for fail_input in [true, false] {
            let (release_prepare, prepare_gate) = std::sync::mpsc::channel();
            let (cleanup_started, cleanup_observed) = tokio::sync::oneshot::channel();
            let (release_cleanup, cleanup_gate) = std::sync::mpsc::channel();
            let cleaned = Arc::new(AtomicBool::new(false));
            let resource = Resource {
                cleanup_started: Some(cleanup_started),
                release_cleanup: cleanup_gate,
                cleaned: Arc::clone(&cleaned),
            };
            let mut input_calls = 0;
            let mut draw_calls = 0;
            let mut ui = ();
            let mut startup = Box::pin(prepare_container_with_progress(
                move || {
                    prepare_gate.recv_timeout(Duration::from_secs(5)).unwrap();
                    Ok(resource)
                },
                &mut ui,
                async |_| {
                    input_calls += 1;
                    assert_eq!(input_calls, 1, "input stops after terminal failure");
                    if fail_input {
                        Err(io::Error::other("input failed"))
                    } else {
                        Ok(false)
                    }
                },
                |_, _| {
                    draw_calls += 1;
                    assert_eq!(draw_calls, 1, "drawing stops after terminal failure");
                    Err(io::Error::other("draw failed"))
                },
            ));

            poll_fn(|cx| {
                assert!(startup.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
            assert!(!cleaned.load(Ordering::SeqCst));
            release_prepare.send(()).unwrap();
            tokio::select! {
                _ = &mut startup => panic!("startup returned before cleanup completed"),
                started = cleanup_observed => started.unwrap(),
            }
            poll_fn(|cx| {
                assert!(startup.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
            assert!(!cleaned.load(Ordering::SeqCst));
            release_cleanup.send(()).unwrap();
            let error = match startup.await {
                Err(error) => error,
                Ok(_) => panic!("terminal error was lost"),
            };
            assert_eq!(
                error.to_string(),
                if fail_input {
                    "input failed"
                } else {
                    "draw failed"
                }
            );
            assert!(cleaned.load(Ordering::SeqCst));
            assert_eq!(draw_calls, usize::from(!fail_input));
        }
    }

    #[tokio::test]
    async fn cleanup_draw_failure_still_waits_for_resource_drop() {
        let (cleanup_started, cleanup_observed) = tokio::sync::oneshot::channel();
        let (release_cleanup, cleanup_gate) = std::sync::mpsc::channel();
        let (draw_failed, failure_observed) = tokio::sync::oneshot::channel();
        let mut draw_failed = Some(draw_failed);
        let cleaned = Arc::new(AtomicBool::new(false));
        let resource = Resource {
            cleanup_started: Some(cleanup_started),
            release_cleanup: cleanup_gate,
            cleaned: Arc::clone(&cleaned),
        };
        let mut ui = ();
        let mut startup = Box::pin(prepare_container_with_progress(
            move || Ok(resource),
            &mut ui,
            async |_| Ok(true),
            |_, message| {
                assert!(draw_failed.is_some(), "drawing stops after failure");
                if message.contains("Cleaning up") {
                    draw_failed.take().unwrap().send(()).unwrap();
                    Err(io::Error::other("cleanup draw failed"))
                } else {
                    Ok(())
                }
            },
        ));
        tokio::select! {
            _ = &mut startup => panic!("startup returned before cleanup completed"),
            failed = failure_observed => failed.unwrap(),
        }
        cleanup_observed.await.unwrap();
        poll_fn(|cx| {
            assert!(startup.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        assert!(!cleaned.load(Ordering::SeqCst));
        release_cleanup.send(()).unwrap();
        match startup.await {
            Err(error) => assert_eq!(error.to_string(), "cleanup draw failed"),
            Ok(_) => panic!("terminal error was lost"),
        }
        assert!(cleaned.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn startup_failure_after_input_failure_preserves_both_errors() {
        let (release_prepare, prepare_gate) = std::sync::mpsc::channel();
        let mut ui = ();
        let mut startup = Box::pin(prepare_container_with_progress::<(), _>(
            move || {
                prepare_gate.recv_timeout(Duration::from_secs(5)).unwrap();
                Err(io::Error::new(io::ErrorKind::NotFound, "image missing"))
            },
            &mut ui,
            async |_| Err(io::Error::other("input failed")),
            |_, _| panic!("must not draw after input failure"),
        ));
        poll_fn(|cx| {
            assert!(startup.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        release_prepare.send(()).unwrap();
        let error = startup.await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(
            error.to_string(),
            "image missing; terminal I/O also failed: input failed"
        );
    }
}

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
mod cov_main_topup {
    use super::*;
    use crate::state::ApprovalGeometry;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind};
    use nxa_core::{
        ApprovalId, AssistantText, CallId, PersistenceState, RunFinished, RunOutcome, TurnId,
    };
    use ratatui::layout::Rect;
    use ratatui::{TerminalOptions, Viewport};

    #[cfg(feature = "container")]
    #[tokio::test]
    async fn container_startup_uses_normal_keys_but_cannot_submit() {
        let mut front = Frontend::new(session());
        front.execution = ExecutionMode::Container;
        for code in [KeyCode::Char('q'), KeyCode::Char('u'), KeyCode::Enter] {
            assert!(
                !handle_key_with_runtime(&mut front, None, KeyEvent::new(code, KeyModifiers::NONE))
                    .await
            );
        }
        assert_eq!(front.state.composer(), "qu");
        assert_eq!(front.request_counter, 0);
        assert!(front.state.active_run().is_none());
        assert!(front.selection.is_none());
        assert!(front.state.transcript().is_empty());

        assert!(
            !handle_key_with_runtime(
                &mut front,
                None,
                KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT)
            )
            .await
        );
        assert_eq!(front.state.composer(), "qu\n");
        assert!(
            !handle_key_with_runtime(
                &mut front,
                None,
                KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)
            )
            .await
        );
        assert_eq!(front.focus, Focus::Viewport);
        for code in [
            KeyCode::Char(':'),
            KeyCode::Char('h'),
            KeyCode::Char('e'),
            KeyCode::Char('l'),
            KeyCode::Char('p'),
            KeyCode::Enter,
        ] {
            assert!(
                !handle_key_with_runtime(&mut front, None, KeyEvent::new(code, KeyModifiers::NONE))
                    .await
            );
        }
        assert!(front.state.help_open());
        assert_eq!(front.state.composer(), "qu\n");
    }

    #[cfg(feature = "container")]
    #[test]
    fn container_startup_failure_keeps_terminal_io_context() {
        let error = startup_error_with_terminal_context(
            Some(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "terminal draw failed",
            )),
            io::Error::new(io::ErrorKind::NotFound, "image missing"),
        );
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(
            error.to_string(),
            "image missing; terminal I/O also failed: terminal draw failed"
        );

        let startup_only = startup_error_with_terminal_context(
            None,
            io::Error::new(io::ErrorKind::NotFound, "image missing"),
        );
        assert_eq!(startup_only.to_string(), "image missing");
    }

    #[test]
    fn interactive_runtime_raises_model_turns_and_run_budget() {
        let limits = tui_runtime_limits();
        assert_eq!(limits.max_model_turns_per_run, 500);
        assert_eq!(limits.max_tool_calls_per_run, 4096);
        assert_eq!(limits.max_tool_calls_per_turn, 64);
        assert_eq!(limits.run_duration, Duration::from_secs(86_400));
        assert_eq!(limits.per_tool_timeout, Duration::from_secs(3_600));
        assert_eq!(limits.retained_context_items, 8192);
        limits
            .validate()
            .expect("interactive limits remain finite and valid");
    }

    fn session() -> SessionId {
        SessionId::new("sess-topup").expect("valid")
    }

    fn run_id(id: &str) -> RunId {
        RunId::new(id).expect("valid")
    }

    fn request(id: &str) -> RequestId {
        RequestId::new(id).expect("valid")
    }

    fn started(run: &RunId, seq: u64) -> RunEvent {
        RunEvent::new(
            session(),
            run.clone(),
            seq,
            EventPayload::RunStarted {
                request: request("req-topup"),
            },
        )
    }

    fn text(run: &RunId, seq: u64, body: &str) -> RunEvent {
        RunEvent::new(
            session(),
            run.clone(),
            seq,
            EventPayload::AssistantTextDelta(
                AssistantText::new(TurnId::new("t1-0").expect("valid"), "item-0", body)
                    .expect("fragment builds"),
            ),
        )
    }

    fn finished(run: &RunId, seq: u64) -> RunEvent {
        RunEvent::new(
            session(),
            run.clone(),
            seq,
            EventPayload::RunFinished(
                RunFinished::new(RunOutcome::Completed, PersistenceState::Ephemeral, None)
                    .expect("terminal record builds"),
            ),
        )
    }

    /// Exact runtime approval request published on the control channel.
    fn approval(run: &RunId, seq: u64, call: &str) -> RunEvent {
        let notice = ApprovalNotice::new(
            ApprovalId::new("a1-0").expect("valid approval id"),
            CallId::new(call).expect("valid call id"),
            "run tool host_write",
            "project scope",
            Duration::from_secs(120),
        )
        .expect("notice builds");
        RunEvent::new(
            session(),
            run.clone(),
            seq,
            EventPayload::ApprovalRequired(notice),
        )
    }

    fn interval() -> tokio::time::Interval {
        let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + TICK, TICK);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        interval
    }

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::empty())
    }

    fn ctrl(char: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(char), KeyModifiers::CONTROL)
    }

    /// Streams whose senders are already gone: every read reports closed.
    fn closed_streams() -> EventStreams {
        let (data_tx, data_rx) = mpsc::channel::<RunEvent>(1);
        let (control_tx, control_rx) = mpsc::channel::<RunEvent>(1);
        drop(data_tx);
        drop(control_tx);
        EventStreams {
            data: data_rx,
            control: control_rx,
        }
    }

    /// A frontend holding a run the runtime never issued, so a cancel reply
    /// can never produce a terminal outcome for it.
    fn adopted_orphan() -> (RunId, Frontend) {
        let run = run_id("run-orphan-topup");
        let mut front = Frontend::new(session());
        front.merger.adopt(&run);
        (run, front)
    }

    /// One fixed-size terminal over the real stdout backend. `Viewport::Fixed`
    /// skips the backend size query, so no real terminal is needed and the
    /// frame size is the same on every run.
    fn fixed_terminal() -> Terminal<CrosstermBackend<io::Stdout>> {
        Terminal::with_options(
            CrosstermBackend::new(io::stdout()),
            TerminalOptions {
                viewport: Viewport::Fixed(Rect::new(0, 0, 80, 24)),
            },
        )
        .expect("a fixed viewport needs no terminal size")
    }

    fn user_line_count(front: &Frontend) -> usize {
        front
            .state
            .transcript()
            .iter()
            .filter(|line| line.starts_with("[User]"))
            .count()
    }

    fn transcript(front: &Frontend) -> String {
        front.state.transcript().join("\n")
    }

    /// An empty startup configuration with no write-back path, for tests that
    /// exercise the loop rather than persistence.
    fn defaults_config() -> SessionConfig {
        SessionConfig {
            diagnostics: None,
            user_config: shared_user_config(UserConfig::default_config(), None),
            settings: nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[])
                .unwrap(),
            active_model: None,
            tools_root: None,
            demo: false,
            strict_tools: true,
            execution: ExecutionMode::Local,
            gateway_image: None,
            workload_image: None,
        }
    }

    /// A configuration with `count` models named `m0`.. in admission order and
    /// an optional pre-set `recent`/`favourites` list, plus the path to write
    /// back to. The provider profile is minimal but valid so model entries
    /// resolve.
    fn configured(count: usize, recent: &[&str], favourites: &[&str]) -> SessionConfig {
        let mut config = UserConfig::default_config();
        let profile = nxa_config::ProviderProfile::new(
            "demo-provider",
            "Demo provider",
            nxa_config::AdapterKind::Direct,
            Some("https://example.invalid".to_owned()),
            nxa_config::CredentialRef::env_var("NXA_TUI_TEST_KEY")
                .expect("credential reference is valid"),
            "demo-model",
        )
        .expect("test provider profile is valid");
        config.add_provider(profile).expect("provider admits");
        for index in 0..count {
            let entry =
                nxa_config::ModelEntry::new(format!("m{index}"), "demo-provider", "demo-model")
                    .expect("test model entry is valid");
            config.add_model(entry).expect("model admits");
        }
        for id in favourites {
            config
                .add_favourite(id)
                .expect("favourite is a known model");
        }
        for id in recent {
            config.record_use(id).expect("recent is a known model");
        }
        let active_model = boot_model(&config);
        SessionConfig {
            diagnostics: None,
            user_config: shared_user_config(config, None),
            settings: nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[])
                .unwrap(),
            active_model,
            tools_root: None,
            demo: false,
            strict_tools: true,
            execution: ExecutionMode::Local,
            gateway_image: None,
            workload_image: None,
        }
    }

    /// A frontend over `config`, with its state owned by an adopted run so a
    /// terminal outcome can be applied.
    fn frontend_with(config: SessionConfig) -> (RunId, Frontend) {
        let run = run_id("run-config");
        let mut front = Frontend::with_config(session(), config);
        front.merger.adopt(&run);
        (run, front)
    }

    #[tokio::test]
    async fn free_connect_requires_consent_and_never_saves_a_profile() {
        let mut front = Frontend::with_config(session(), defaults_config());
        front.catalog = Some(|preset, key| {
            assert_eq!(preset.id, "@free");
            assert!(key.is_empty());
            Ok(vec![
                "free/unknown".into(),
                "free/OVHcloud/gpt-oss-20b".into(),
                "free/Kilo/kilo-auto/free".into(),
                "free/Vireonix/auto".into(),
            ])
        });
        connect::open(&mut front);
        connect::key(&mut front, press(KeyCode::Enter));
        assert!(!connect::poll(&mut front));
        assert!(front.active_model.is_none());
        connect::key(&mut front, press(KeyCode::Enter));
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while !connect::poll(&mut front) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            front.active_model.as_deref(),
            Some("free/Kilo/kilo-auto/free")
        );
        assert_eq!(front.free_alternatives, ["free/Vireonix/auto"]);
        assert!(front.config_snapshot().providers().is_empty());
        assert!(front.config_snapshot().models().is_empty());
    }

    #[test]
    fn free_rate_limit_switches_only_the_next_selection_without_recording_use() {
        let (run, mut front) = frontend_with(defaults_config());
        let model = "free/Kilo/kilo-auto/free".to_owned();
        front.active_model = Some(model.clone());
        front.run_models.insert(run.clone(), model);
        front.free_alternatives.push("free/Vireonix/auto".into());
        let error = nxa_core::AgentError::new(
            nxa_core::ErrorCategory::RateLimited,
            "provider rate limit reached",
            nxa_core::RetryGuidance::RetryAfterBackoff,
        )
        .unwrap();
        let failed = RunEvent::new(
            session(),
            run.clone(),
            1,
            EventPayload::RunFinished(
                RunFinished::new(RunOutcome::Failed, PersistenceState::Ephemeral, None)
                    .unwrap()
                    .with_error(error),
            ),
        );
        assert!(front.apply_events([started(&run, 0), failed]));
        assert_eq!(front.active_model.as_deref(), Some("free/Vireonix/auto"));
        assert!(front.config_snapshot().recent().is_empty());
        assert!(front.run_models.is_empty());
    }

    fn test_config_snapshot() -> nxa_wire::ConfigSnapshot {
        nxa_wire::ConfigSnapshot {
            models: vec![
                nxa_wire::ConfigModel {
                    id: "m0".to_owned(),
                    provider: "p1".to_owned(),
                    name: "demo-model".to_owned(),
                    context_window_tokens: Some(32768),
                    max_output_tokens: Some(2048),
                    task_reasoning_effort: Some("low".to_owned()),
                },
                nxa_wire::ConfigModel {
                    id: "m1".to_owned(),
                    provider: "p1".to_owned(),
                    name: "demo-model".to_owned(),
                    context_window_tokens: None,
                    max_output_tokens: None,
                    task_reasoning_effort: None,
                },
                nxa_wire::ConfigModel {
                    id: "m2".to_owned(),
                    provider: "p2".to_owned(),
                    name: "other-model".to_owned(),
                    context_window_tokens: None,
                    max_output_tokens: None,
                    task_reasoning_effort: None,
                },
            ],
            providers: vec![
                nxa_wire::ConfigProvider {
                    id: "p1".to_owned(),
                    display_name: "Provider One".to_owned(),
                    enabled: true,
                },
                nxa_wire::ConfigProvider {
                    id: "p2".to_owned(),
                    display_name: "Provider Two".to_owned(),
                    enabled: false,
                },
            ],
            favourites: vec!["m0".to_owned()],
            recent: vec!["m2".to_owned(), "m1".to_owned()],
            modes: vec![nxa_wire::ConfigMode {
                id: "review".to_owned(),
                label: "Review".to_owned(),
                read_only: true,
            }],
            default_mode: Some("review".to_owned()),
            show_reasoning: true,
            revision: 2,
        }
    }

    /// One registry slot over the demo wiring, labelled for the header.
    fn slot(label: &str, session: &str, template: &SessionConfig) -> SessionSlot {
        let (runtime, streams) = build_runtime().expect("demo wiring builds");
        let mut front = Frontend::with_config(
            SessionId::new(session).expect("test session id is valid"),
            template.clone(),
        );
        front.state.set_session_label(label);
        SessionSlot {
            label: label.to_owned(),
            backend: runtime,
            streams,
            front,
        }
    }

    /// Wraps one front+backend+streams triple into a single-slot registry so
    /// loop-level tests exercise the production entry point.
    fn registry_with(
        label: &str,
        front: Frontend,
        runtime: BackendSession,
        streams: EventStreams,
    ) -> SessionRegistry {
        SessionRegistry::with_backend(
            SessionSlot {
                label: label.to_owned(),
                backend: runtime,
                streams,
                front,
            },
            InProcessBackend::new(defaults_config(), None),
        )
    }

    /// Installs a session store on the registry's in-process backend.
    fn install_store(sessions: &mut SessionRegistry, store: SessionStoreHandle) {
        let template = sessions.backend.template().clone();
        sessions.backend = InProcessBackend::new(template, Some(store));
    }

    /// A one-slot registry over the empty startup document.
    fn registry() -> SessionRegistry {
        let template = defaults_config();
        let first = slot("s1", "sess-test-1", &template);
        SessionRegistry::new(first, template)
    }

    #[tokio::test]
    async fn backend_session_surface_drives_submit_cancel_and_snapshot() {
        let (backend, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        let submit = submit_command(
            front.next_request(),
            front.session.clone(),
            "backend-only task",
            DEMO_PROFILE,
            false,
        )
        .expect("valid submission");
        let reply = backend.handle(submit).await;
        assert!(front.adopt_accepted(&reply));
        let run = reply.run().cloned().expect("accepted run");

        let cancel = backend
            .handle(cancel_command(front.next_request(), &run))
            .await;
        assert_eq!(cancel.reply(), CommandReply::Accepted);

        let (snapshot_reply, snapshot) = backend
            .get_snapshot(GetSnapshotCommand {
                request: front.next_request(),
                run: run.clone(),
            })
            .await;
        assert_eq!(snapshot_reply.reply(), CommandReply::Accepted);
        assert!(snapshot.is_some());
        assert_eq!(snapshot.expect("snapshot exists").run(), &run);
    }

    #[tokio::test]
    async fn session_picker_shortcut_filters_and_switches_without_losing_drafts() {
        let mut sessions = registry();
        sessions.active_mut().front.state.composer_type('a');
        let index = sessions.create().unwrap();
        sessions.switch(index);
        sessions.active_mut().front.state.composer_type('b');
        let key = KeyEvent::new(
            crossterm::event::KeyCode::Char('s'),
            crossterm::event::KeyModifiers::CONTROL,
        );
        let slot = sessions.active_mut();
        assert!(!handle_key_with_runtime(&mut slot.front, Some(&slot.backend), key).await);
        assert_eq!(
            slot.front.pending_session_cmds.pop(),
            Some(SessionArgs::Pick)
        );
        execute_session_command(&mut sessions, &SessionArgs::Pick).await;
        let front = &mut sessions.active_mut().front;
        assert!(front.state.session_picker_open());
        assert_eq!(front.state.session_choices().len(), 2);
        front.state.picker_push('1');
        assert_eq!(front.state.picker_matches(), vec![0]);
        handle_overlay_key(
            front,
            KeyEvent::new(
                crossterm::event::KeyCode::Enter,
                crossterm::event::KeyModifiers::NONE,
            ),
        );
        let command = front.pending_session_cmds.pop().unwrap();
        assert_eq!(command, SessionArgs::Switch("sess-test-1".to_owned()));
        execute_session_command(&mut sessions, &command).await;
        assert_eq!(sessions.active, 0);
        assert_eq!(sessions.active().front.state.composer(), "a");
        assert_eq!(sessions.slots[1].front.state.composer(), "b");
    }

    fn session_store_test_directory() -> std::path::PathBuf {
        let nonce = SESSION_NONCE.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "nxa-tui-session-commands-{}-{nonce}",
            std::process::id()
        ))
    }

    fn saved_checkpoint(id: &str) -> nxa_core::SessionCheckpoint {
        nxa_core::SessionCheckpoint::new(
            SessionId::new(id).expect("valid saved session id"),
            nxa_core::STORE_FORMAT_REVISION,
            1,
            vec![nxa_core::store::StoredMessage {
                source: "user".to_owned(),
                text: "saved conversation".to_owned(),
                complete: true,
            }],
            DEMO_PROFILE,
        )
        .expect("valid saved checkpoint")
    }

    fn open_saved_store(
        directory: &std::path::Path,
        checkpoints: &[nxa_core::SessionCheckpoint],
    ) -> SessionStoreHandle {
        use nxa_core::SessionStore;
        let save = |store: &mut dyn SessionStore, checkpoint: &nxa_core::SessionCheckpoint| {
            store.initialize_session(checkpoint).expect("save history");
            let items: Vec<_> = checkpoint
                .messages()
                .iter()
                .filter(|message| message.complete && message.source == "user")
                .map(|message| {
                    nxa_core::provider::ModelContextItem::user_text(message.text.as_str())
                        .expect("valid saved message")
                })
                .collect();
            if !items.is_empty() {
                let run = nxa_core::RunId::new(format!("run-{}", checkpoint.session().as_str()))
                    .expect("valid saved run id");
                store
                    .append_source_items(checkpoint.session(), &run, &items)
                    .expect("save source history");
            }
        };
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            let mut store = nxa_session::DirectorySessionStore::open_unified(directory)
                .expect("store opens")
                .for_project("default")
                .expect("default project opens");
            for checkpoint in checkpoints {
                save(&mut store, checkpoint);
                store.close_session(checkpoint.session());
            }
            SessionStoreHandle::new(Box::new(store))
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let local = directory.join("local-app-data");
            let project = directory.join("project");
            std::fs::create_dir_all(&local).expect("local app data directory");
            std::fs::create_dir_all(&project).expect("project checkout directory");
            let mut store = nxa_session::WindowsManagedStore::open_at_for_tests(&local, &project)
                .expect("Windows revision-6 store opens");
            for checkpoint in checkpoints {
                save(&mut store, checkpoint);
                store.close_session(checkpoint.session());
            }
            SessionStoreHandle::new(Box::new(store))
        }
    }

    #[tokio::test]
    async fn session_picker_restores_saved_history_and_deduplicates_live_sessions() {
        let directory = session_store_test_directory();
        let checkpoint = saved_checkpoint("sess-saved-picker");
        let store = open_saved_store(&directory, std::slice::from_ref(&checkpoint));
        let mut sessions = registry();
        let (runtime, streams, _) =
            build_live_runtime_with_store(sessions.backend.template(), Some(store.clone()))
                .unwrap();
        sessions.slots[0].backend = BackendSession::from_runtime(runtime);
        sessions.slots[0].streams = streams;
        install_store(&mut sessions, store);
        execute_session_command(&mut sessions, &SessionArgs::Pick).await;
        let front = &mut sessions.active_mut().front;
        assert_eq!(front.state.session_choices().len(), 2);
        assert_eq!(front.state.session_choices()[1].label, "saved conversation");
        for character in "saved-picker".chars() {
            front.state.picker_push(character);
        }
        handle_overlay_key(
            front,
            KeyEvent::new(
                crossterm::event::KeyCode::Enter,
                crossterm::event::KeyModifiers::NONE,
            ),
        );
        let command = front.pending_session_cmds.pop().unwrap();
        assert_eq!(
            command,
            SessionArgs::Restore("sess-saved-picker".to_owned())
        );
        execute_session_command(&mut sessions, &command).await;
        assert_eq!(
            sessions.active().front.session,
            *checkpoint.session(),
            "{}",
            transcript(&sessions.active().front)
        );
        assert!(transcript(&sessions.active().front).contains("saved conversation"));
        execute_session_command(&mut sessions, &SessionArgs::Pick).await;
        let choices = sessions.active().front.state.session_choices();
        assert_eq!(choices.len(), 2);
        assert!(choices.iter().all(|choice| !choice.saved));
        drop(sessions);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn restored_saved_session_continues_into_the_shared_store() {
        let directory = session_store_test_directory();
        let checkpoint = saved_checkpoint("sess-tui-continue");
        let store = open_saved_store(&directory, std::slice::from_ref(&checkpoint));
        let mut config = defaults_config();
        config.demo = true;
        let template = config.clone();
        let (runtime, streams, _) =
            build_live_runtime_with_store(&config, Some(store.clone())).unwrap();
        let mut sessions = registry();
        sessions.slots[0].backend = BackendSession::from_runtime(runtime);
        sessions.slots[0].streams = streams;
        sessions.slots[0].front =
            Frontend::with_config(SessionId::new("sess-tui-new").unwrap(), config.clone());
        sessions.backend = InProcessBackend::new(template, Some(store));

        execute_session_command(
            &mut sessions,
            &SessionArgs::Restore(checkpoint.session().as_str().to_owned()),
        )
        .await;
        assert_eq!(sessions.active().front.session, *checkpoint.session());
        assert!(transcript(&sessions.active().front).contains("saved conversation"));

        let input = "continued from restored TUI";
        let slot = sessions.active_mut();
        let command = submit_command(
            slot.front.next_request(),
            slot.front.session.clone(),
            input,
            DEMO_PROFILE,
            false,
        )
        .expect("follow-up submit");
        let reply = slot.backend.handle(command).await;
        assert_eq!(reply.reply(), CommandReply::Accepted, "{reply:?}");
        assert!(settle_submit(&mut slot.front, input, &reply, false));
        assert!(
            !reconcile_after_stop(&slot.backend, &mut slot.streams, &mut slot.front, "test").await,
            "follow-up run must reconcile for cleanup"
        );
        drop(sessions);

        let reopened = open_saved_store(&directory, &[]);
        let records = reopened
            .load_source_records(checkpoint.session(), 0, 100)
            .expect("source history readable");
        let original = nxa_core::ModelContextItem::user_text("saved conversation").unwrap();
        let continued = nxa_core::ModelContextItem::user_text(input).unwrap();
        assert!(
            records.iter().any(|record| record.item() == &original),
            "saved history was lost: {records:?}"
        );
        assert!(
            records.iter().any(|record| record.item() == &continued),
            "TUI continuation was not persisted: {records:?}"
        );
        drop(reopened);
        std::fs::remove_dir_all(directory).unwrap();
    }

    async fn finish_maintenance(sessions: &mut SessionRegistry) {
        assert!(sessions.maintenance.is_some(), "operation started");
        tokio::time::timeout(Duration::from_secs(5), async {
            while !sessions.poll_maintenance() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("maintenance finishes");
    }

    struct BlockedMaintenanceStore {
        started: Option<tokio::sync::oneshot::Sender<()>>,
        release: std::sync::mpsc::Receiver<()>,
    }

    impl BlockedMaintenanceStore {
        fn wait(&mut self) -> Result<(), nxa_core::AgentError> {
            self.started
                .take()
                .expect("only one worker")
                .send(())
                .unwrap();
            let _ = self.release.recv();
            Err(nxa_core::AgentError::new(
                nxa_core::ErrorCategory::StorageFailure,
                "injected publication is uncertain; reopen required",
                nxa_core::RetryGuidance::DoNotRetry,
            )
            .unwrap())
        }
    }

    impl nxa_core::SessionStore for BlockedMaintenanceStore {
        fn delete_session(&mut self, _: &SessionId) -> Result<(), nxa_core::AgentError> {
            self.wait()
        }
        fn list_sessions(
            &self,
            _: usize,
        ) -> Result<Vec<nxa_core::SessionMetadata>, nxa_core::AgentError> {
            panic!("listing must not wait behind maintenance")
        }
        fn load_session(
            &self,
            _: &SessionId,
        ) -> Result<nxa_core::SessionCheckpoint, nxa_core::AgentError> {
            panic!("restore must not wait behind maintenance")
        }
        fn save_checkpoint(
            &mut self,
            _: &nxa_core::SessionCheckpoint,
        ) -> Result<(), nxa_core::AgentError> {
            unreachable!("maintenance test does not submit work")
        }
        fn record_intent(
            &mut self,
            _: &nxa_core::ToolIntentRecord,
        ) -> Result<(), nxa_core::AgentError> {
            unreachable!("maintenance test does not dispatch tools")
        }
        fn record_outcome(
            &mut self,
            _: &nxa_core::ToolOutcomeRecord,
        ) -> Result<(), nxa_core::AgentError> {
            unreachable!("maintenance test does not dispatch tools")
        }
    }

    #[tokio::test]
    async fn blocked_maintenance_keeps_input_responsive_and_reports_errors_to_origin() {
        for command in [SessionArgs::Delete("sess-old".to_owned())] {
            let mut sessions = registry();
            let (started, receiver) = tokio::sync::oneshot::channel();
            let (release, blocked) = std::sync::mpsc::channel();
            install_store(
                &mut sessions,
                SessionStoreHandle::new(Box::new(BlockedMaintenanceStore {
                    started: Some(started),
                    release: blocked,
                })),
            );
            tokio::time::timeout(
                Duration::from_secs(1),
                execute_session_command(&mut sessions, &command),
            )
            .await
            .expect("command must return before disk finishes");
            tokio::time::timeout(Duration::from_secs(1), receiver)
                .await
                .unwrap()
                .unwrap();
            assert!(!sessions.poll_maintenance(), "worker remains blocked");
            for duplicate in [
                command.clone(),
                SessionArgs::List,
                SessionArgs::Restore("sess-old".into()),
            ] {
                tokio::time::timeout(
                    Duration::from_secs(1),
                    execute_session_command(&mut sessions, &duplicate),
                )
                .await
                .expect("no command waits behind the store lock");
            }
            assert!(
                transcript(&sessions.active().front)
                    .contains("no additional storage command was started")
            );

            // Input still reaches the real key-batch handler while the store
            // worker is blocked, including the normal desktop quit sequence.
            let current = sessions.active_mut();
            current.front.storage_busy = true;
            current.front.focus = Focus::Composer;
            current.front.state.composer_type('x');
            assert!(!handle_key(&mut current.front, &current.backend, press(KeyCode::Enter)).await);
            assert_eq!(current.front.state.composer(), "x");
            assert!(transcript(&current.front).contains("draft preserved"));
            current.front.focus = Focus::Viewport;
            let mut keys = [
                press(KeyCode::Char(':')),
                press(KeyCode::Char('q')),
                press(KeyCode::Enter),
            ]
            .into_iter();
            let batch = tokio::time::timeout(
                Duration::from_secs(1),
                handle_key_batch(
                    &mut current.front,
                    &current.backend,
                    || Ok(keys.next().map(Input::Key)),
                    MAX_KEYS_PER_TICK,
                ),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(batch.quit);
            assert!(
                sessions.maintenance.is_some(),
                "quit does not imply rollback"
            );

            let second = slot("s2", "sess-test-2", sessions.backend.template());
            sessions.slots.push(second);
            sessions.active = 1;
            release.send(()).unwrap();
            finish_maintenance(&mut sessions).await;
            assert!(!transcript(&sessions.active().front).contains("injected publication"));
            let notices = transcript(&sessions.slots[0].front);
            assert!(notices.contains("injected publication is uncertain; reopen required"));
            assert!(notices.contains("restart the TUI to reconcile storage before retrying"));
            assert!(!notices.contains("deleted saved session sess-old"));
        }
    }

    #[test]
    fn maintenance_worker_disconnect_reports_uncertainty_without_success() {
        let mut sessions = registry();
        let (sender, receiver) = tokio::sync::oneshot::channel();
        sessions.maintenance = Some((sessions.active().front.session.clone(), receiver));
        drop(sender);
        assert!(sessions.poll_maintenance());
        assert!(sessions.maintenance.is_none());
        let notices = transcript(&sessions.active().front);
        assert!(notices.contains("worker failed"));
        assert!(notices.contains("do not blindly retry"));
    }

    #[tokio::test]
    async fn session_delete_command_refuses_active_and_background_live_slots() {
        let directory = session_store_test_directory();
        let mut sessions = registry();
        sessions
            .slots
            .push(slot("s2", "sess-test-2", sessions.backend.template()));
        let checkpoints = [
            saved_checkpoint("sess-test-1"),
            saved_checkpoint("sess-test-2"),
        ];
        install_store(&mut sessions, open_saved_store(&directory, &checkpoints));

        for checkpoint in &checkpoints {
            execute_session_command(
                &mut sessions,
                &SessionArgs::Delete(checkpoint.session().as_str().to_owned()),
            )
            .await;
        }

        let notices = transcript(&sessions.active().front);
        assert_eq!(
            notices
                .matches("cannot delete a session open in this TUI")
                .count(),
            2
        );
        assert!(!notices.contains("deleted saved session"));
        assert_eq!(sessions.len(), 2);
        assert_eq!(sessions.active, 0);
        drop(sessions);

        let store = open_saved_store(&directory, &[]);
        for checkpoint in checkpoints {
            assert_eq!(
                store
                    .load_session(checkpoint.session())
                    .expect("live history retained"),
                checkpoint
            );
        }
        drop(store);
        std::fs::remove_dir_all(directory).expect("remove test store");
    }

    #[tokio::test]
    async fn session_delete_command_removes_an_old_saved_session_only() {
        let directory = session_store_test_directory();
        let live = saved_checkpoint("sess-test-1");
        let old = saved_checkpoint("sess-old");
        let mut sessions = registry();
        install_store(
            &mut sessions,
            open_saved_store(&directory, &[live.clone(), old.clone()]),
        );

        execute_session_command(&mut sessions, &SessionArgs::Delete("sess-old".to_owned())).await;
        finish_maintenance(&mut sessions).await;

        assert!(transcript(&sessions.active().front).contains("deleted saved session sess-old"));
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions.active, 0);
        drop(sessions);

        let store = open_saved_store(&directory, &[]);
        let saved = store.list_sessions(10).expect("list remaining sessions");
        assert_eq!(saved.len(), 1);
        assert_eq!(&saved[0].session, live.session());
        assert!(store.load_session(old.session()).is_err());
        assert_eq!(
            store
                .load_session(live.session())
                .expect("live history retained"),
            live
        );
        drop(store);
        std::fs::remove_dir_all(directory).expect("remove test store");
    }

    #[test]
    fn session_targets_resolve_by_index_label_or_exact_id() {
        let sessions = registry();
        assert_eq!(sessions.resolve_target("1"), Some(0));
        assert_eq!(sessions.resolve_target("s1"), Some(0));
        assert_eq!(sessions.resolve_target("sess-test-1"), Some(0));
        for unknown in ["", "0", "2", "9", "s2", "sess-test-2", "S1", "s 1"] {
            assert_eq!(
                sessions.resolve_target(unknown),
                None,
                "{unknown:?} resolves to nothing, never a guess"
            );
        }
    }

    #[test]
    fn session_switch_moves_only_to_live_slots() {
        let mut sessions = registry();
        assert!(!sessions.switch(0), "the active slot is not re-entered");
        assert!(!sessions.switch(7), "out-of-range indices change nothing");
        assert_eq!(sessions.active, 0);

        let template = defaults_config();
        sessions.slots.push(slot("s2", "sess-test-2", &template));
        assert_eq!(sessions.resolve_target("2"), Some(1));
        assert_eq!(sessions.resolve_target("s2"), Some(1));
        assert!(sessions.switch(1));
        assert_eq!(sessions.active, 1);
        assert!(!sessions.switch(1));
        assert!(sessions.switch(0));
        assert_eq!(sessions.active, 0);
    }

    #[test]
    fn session_create_labels_switches_and_announces() {
        let mut sessions = registry();
        let index = sessions.create().expect("creation succeeds on demo wiring");
        assert_eq!(index, 1);
        assert_eq!(sessions.active, 1);
        assert_eq!(sessions.len(), 2);
        let active = sessions.active();
        assert_eq!(active.label, "s2");
        assert_eq!(active.front.session.as_str(), format!("{DEMO_SESSION}-2"));
        assert_eq!(active.front.state.session_label(), Some("s2"));
        assert!(
            transcript(&active.front).contains("new conversation · s2 · type a task below"),
            "the new slot announces itself in its own history"
        );
    }

    #[test]
    fn session_commands_answer_inline_without_quitting() {
        let mut sessions = registry();
        assert!(!handle_session_command(&mut sessions, &SessionArgs::Show));
        assert!(
            transcript(&sessions.active().front).contains("session s1 (sess-test-1)"),
            "show names the active session and its runtime id"
        );

        assert!(!handle_session_command(&mut sessions, &SessionArgs::Usage));
        assert!(
            transcript(&sessions.active().front).contains(":session new"),
            "usage explains instead of guessing"
        );

        assert!(!handle_session_command(
            &mut sessions,
            &SessionArgs::Switch("nope".to_owned())
        ));
        assert!(
            transcript(&sessions.active().front).contains("unknown session nope"),
            "unknown targets name themselves and hint at the list"
        );

        assert!(!handle_session_command(
            &mut sessions,
            &SessionArgs::Switch("1".to_owned())
        ));
        assert!(
            transcript(&sessions.active().front).contains("already on session s1"),
            "re-selecting the active slot is a no-op notice"
        );

        assert!(!handle_session_command(&mut sessions, &SessionArgs::New));
        assert_eq!(sessions.active, 1);
        assert!(!handle_session_command(&mut sessions, &SessionArgs::List));
        let listed = transcript(&sessions.active().front);
        assert!(
            listed.contains("s1 (sess-test-1)") && listed.contains("[active]"),
            "the list marks the active slot: {listed:?}"
        );

        assert!(!handle_session_command(
            &mut sessions,
            &SessionArgs::Switch("s1".to_owned())
        ));
        assert_eq!(sessions.active, 0);
        assert!(
            transcript(&sessions.active().front).contains("switched to session s1"),
            "switching announces the arrival in the target history"
        );
    }

    #[test]
    fn session_creation_stops_at_the_live_slot_cap() {
        let mut sessions = registry();
        while sessions.len() < MAX_SESSIONS {
            sessions.create().expect("slots admit up to the cap");
        }
        assert_eq!(sessions.len(), MAX_SESSIONS);
        assert!(!handle_session_command(&mut sessions, &SessionArgs::New));
        assert_eq!(sessions.len(), MAX_SESSIONS, "the cap holds");
        assert!(
            transcript(&sessions.active().front).contains("session limit reached"),
            "the refusal is explicit, never a silent drop"
        );
    }

    #[test]
    fn boot_model_prefers_recent_then_favourites_then_admission_order() {
        assert_eq!(boot_model(&UserConfig::default_config()), None);
        assert_eq!(
            boot_model(&user_config_snapshot(&configured(3, &[], &[]).user_config)).as_deref(),
            Some("m0"),
            "with nothing ranked, the first configured model boots"
        );
        assert_eq!(
            boot_model(&user_config_snapshot(
                &configured(3, &[], &["m2"]).user_config
            ))
            .as_deref(),
            Some("m2"),
            "a favourite beats admission order"
        );
        assert_eq!(
            boot_model(&user_config_snapshot(
                &configured(3, &["m1"], &["m2"]).user_config
            ))
            .as_deref(),
            Some("m1"),
            "recent beats favourites"
        );
    }

    #[test]
    fn runtime_capability_claim_is_explicit_and_current_adapters_match_it() {
        let declared = tui_provider_capabilities();
        assert_eq!(FakeProvider::demo_two_turn().capabilities(), declared);
        let config = user_config_snapshot(&configured(1, &[], &[]).user_config);
        let profile = config
            .provider("demo-provider")
            .expect("test provider exists");
        let openai = OpenAiProvider::from_profile(profile, "demo-model")
            .expect("current adapter config builds without network");
        assert_eq!(openai.capabilities(), declared);
        assert!(adapter_satisfies_tui_requirements(&openai.capabilities()));
        for protocol in [
            nxa_config::ProtocolKind::OpenAiResponses,
            nxa_config::ProtocolKind::AnthropicMessages,
        ] {
            let mut profile = profile.clone();
            profile.protocol = protocol;
            let adapter = OpenAiProvider::from_profile(&profile, "demo-model")
                .expect("configured protocol adapter builds without network");
            assert_eq!(adapter.capabilities(), declared);
            assert!(adapter_satisfies_tui_requirements(&adapter.capabilities()));
        }
    }

    #[test]
    fn limited_adapter_capabilities_are_refused_at_live_binding() {
        let mut limited = tui_provider_capabilities();
        limited.tool_calls = false;
        assert_eq!(
            admit_adapter((), &limited),
            Err(ErrorCategory::UnsupportedCapability)
        );

        limited = tui_provider_capabilities();
        limited.max_context_items = Some(1);
        assert_eq!(
            admit_adapter((), &limited),
            Err(ErrorCategory::UnsupportedCapability)
        );

        limited = tui_provider_capabilities();
        limited.max_output_bytes = Some(1);
        assert_eq!(
            admit_adapter((), &limited),
            Err(ErrorCategory::UnsupportedCapability)
        );

        let admitted = admit_adapter("bound", &tui_provider_capabilities())
            .expect("the current adapter contract is admitted");
        assert_eq!(admitted, "bound");
    }

    #[test]
    fn capability_failure_maps_to_unsupported_capability() {
        match live_resolve_for_session_error(
            nxa_bootstrap::session::SessionBuildErrorKind::UnsupportedCapability,
            "provider capabilities do not satisfy runtime requirements",
        ) {
            LiveResolve::Failed(ErrorCategory::UnsupportedCapability, message) => {
                assert_eq!(
                    message,
                    "provider capabilities do not satisfy TUI runtime requirements"
                );
            }
            _ => panic!("a capability failure must stay an unsupported-capability failure"),
        }
        match live_resolve_for_session_error(
            nxa_bootstrap::session::SessionBuildErrorKind::CredentialUnavailable,
            "provider credential is unavailable",
        ) {
            LiveResolve::Failed(ErrorCategory::Authentication, _) => {}
            _ => panic!("a missing credential must stay retryable"),
        }
    }

    #[test]
    #[cfg(unix)]
    fn slots_sharing_one_mutation_ownership_reject_a_concurrent_claim() {
        let root = temp_config_dir("shared-mutation-ownership");
        std::fs::write(root.join("target.txt"), "before").expect("target writes");
        let first = nxa_tools::EditProject::bind(&root, tui_mutation_ownership().clone())
            .expect("first slot");
        let second = nxa_tools::EditProject::bind(&root, tui_mutation_ownership().clone())
            .expect("second slot");
        let context = |scope: &str| {
            nxa_core::ToolContext::new(
                4096,
                Duration::ZERO,
                false,
                nxa_core::ApprovedScope::new(scope).expect("scope"),
            )
            .expect("tool context")
        };
        let (_, first_lease) = first
            .prepare(&["target.txt"], &context("helper:patch"))
            .expect("first lease prepares");
        let (_, second_lease) = second
            .prepare(&["target.txt"], &context("helper:patch"))
            .expect("second lease prepares");
        first_lease
            .activate(Instant::now() + Duration::from_secs(5))
            .expect("first claim");
        assert!(
            second_lease
                .activate(Instant::now() + Duration::from_secs(5))
                .is_err(),
            "a second slot must not mutate the same target concurrently"
        );
        first_lease.revoke();
        std::fs::remove_dir_all(root).expect("temporary directory removed");
    }

    #[test]
    fn project_dir_prefers_canonical_location_and_survives_loss() {
        let canonical = std::fs::canonicalize(".").expect("cwd canonicalizes");
        assert_eq!(
            project_dir_from(Ok(canonical.clone())),
            canonical.to_str().map(str::to_owned)
        );
        assert_eq!(
            project_dir_from(Ok(std::path::PathBuf::from("/nonexistent-nxa-dir-9f3a"))),
            Some("/nonexistent-nxa-dir-9f3a".to_owned()),
            "an unreadable directory still displays instead of hiding the scope"
        );
        assert_eq!(
            project_dir_from(Err(io::Error::new(io::ErrorKind::NotFound, "gone"))),
            None
        );
    }

    #[test]
    fn startup_frontend_records_the_project_directory() {
        let (_run, front) = frontend_with(configured(0, &[], &[]));
        assert!(
            front.state.project_dir().is_some(),
            "the header names the jail scope from the first frame"
        );
    }

    #[test]
    fn viewport_m_cycles_admission_order_and_reports_the_selection() {
        let (run, mut front) = frontend_with(configured(3, &[], &[]));
        front.focus = Focus::Viewport;
        assert_eq!(front.active_model.as_deref(), Some("m0"));

        front.cycle_model();
        assert_eq!(front.active_model.as_deref(), Some("m1"));
        assert!(transcript(&front).contains("model: m1"));

        front.cycle_model();
        front.cycle_model();
        assert_eq!(
            front.active_model.as_deref(),
            Some("m0"),
            "cycling wraps at the end of the admission order"
        );
        assert!(
            !front.state.is_finished(),
            "cycling is presentation only: {run} is untouched"
        );
    }

    #[test]
    fn model_display_follows_selection_and_clears_on_dangle() {
        let (_run, mut front) = frontend_with(configured(2, &[], &[]));
        assert_eq!(front.state.active_model(), Some("m0"));
        assert_eq!(front.state.active_provider(), Some("demo-provider"));
        front.focus = Focus::Viewport;
        front.cycle_model();
        assert_eq!(front.state.active_model(), Some("m1"));
        assert_eq!(front.state.active_provider(), Some("demo-provider"));
        // A selection that no longer resolves clears the display instead
        // of showing a stale name.
        front.active_model = Some("ghost".to_owned());
        front.sync_model_display();
        assert_eq!(front.state.active_model(), None);
        assert_eq!(front.state.active_provider(), None);
    }

    #[test]
    fn cycling_without_configured_models_notices_and_changes_nothing() {
        let mut front = Frontend::with_config(session(), defaults_config());
        front.focus = Focus::Viewport;
        assert!(front.active_model.is_none());

        front.cycle_model();
        assert!(front.active_model.is_none(), "no selection is invented");
        assert!(transcript(&front).contains("no configured models"));
    }

    #[test]
    fn terminal_outcome_records_the_model_bound_to_the_run_and_saves_the_document() {
        let directory = temp_config_dir("terminal-save");
        let path = directory.join("config.json");
        let config = configured(3, &[], &[]);
        config.user_config.lock().expect("config lockable").path = Some(path.clone());
        let (run, mut front) = frontend_with(config);
        front.run_models.insert(run.clone(), "m1".to_owned());
        front.active_model = Some("m2".to_owned());

        assert!(front.apply_events(vec![started(&run, 0), finished(&run, 1)]));
        assert_eq!(
            front.config_snapshot().recent().first().map(String::as_str),
            Some("m1"),
            "later picker changes do not alter run attribution"
        );
        let persisted = nxa_config::load(&path)
            .expect("the document is readable")
            .expect("it exists");
        assert_eq!(
            persisted.recent().first().map(String::as_str),
            Some("m1"),
            "the usage was written back to the file the session loaded"
        );
        std::fs::remove_dir_all(&directory).expect("temporary directory removed");
    }

    #[test]
    fn stdio_submit_carries_the_frozen_model_and_a_picker_change_affects_later_runs() {
        let mut front = Frontend::with_config(session(), configured(2, &[], &[]));
        let binding = Arc::new(Mutex::new(LiveSelection {
            config: front.config_snapshot(),
            config_path: None,
            provider_settings: Default::default(),
            active_model: Some("m0".to_owned()),
            demo: false,
            pending_run: None,
            pending_run_id: None,
        }));
        front.attach_live(
            RunSelection::from_handle(binding),
            None,
            ExecutionMode::Local,
        );

        assert!(front.prepare_run_selection());
        let selection = front
            .selection
            .as_ref()
            .expect("selection is attached")
            .clone();
        assert_eq!(
            frozen_submit_model(&selection, true).as_deref(),
            Some("m0"),
            "the stdio submit sends the selection frozen before dispatch"
        );
        front.select_model("m1");
        assert_eq!(
            frozen_submit_model(&selection, true).as_deref(),
            Some("m0"),
            "a picker change before acceptance does not rewrite the frozen model"
        );
        front.clear_unaccepted_selection(true);
        assert!(front.prepare_run_selection());
        assert_eq!(
            frozen_submit_model(&selection, true).as_deref(),
            Some("m1"),
            "the next run freezes the newly selected model"
        );
        assert_eq!(
            frozen_submit_model(&selection, false),
            None,
            "an older child receives no per-run field"
        );
    }

    #[test]
    fn stdio_run_models_and_recents_use_the_reply_model_exactly_once() {
        let directory = temp_config_dir("stdio-reply-model");
        let path = directory.join("config.json");
        let config = configured(3, &[], &[]);
        config.user_config.lock().expect("config lockable").path = Some(path.clone());
        let (run, mut front) = frontend_with(config);
        front.backend_is_stdio = true;
        front.stdio_submit_model = true;
        front.active_model = Some("m2".to_owned());
        let reply = CommandResponse::new(
            request("req-stdio-model"),
            CommandReply::Accepted,
            Some(run.clone()),
        )
        .with_run_model("m1".to_owned());

        assert!(settle_submit(&mut front, "hi", &reply, false));
        assert_eq!(
            front.run_models.get(&run).map(String::as_str),
            Some("m1"),
            "run attribution comes from the accepted reply"
        );
        assert_eq!(
            front.active_model.as_deref(),
            Some("m2"),
            "the picker is unchanged by the submit"
        );

        assert!(front.apply_events(vec![started(&run, 0), finished(&run, 1)]));
        assert_eq!(
            front.config_snapshot().recent(),
            vec!["m1".to_owned()],
            "the reply model is recorded, not the later picker value"
        );
        front.record_model_use(&run);
        assert_eq!(
            front.config_snapshot().recent(),
            vec!["m1".to_owned()],
            "a run records its use exactly once"
        );
        assert!(!front.run_models.contains_key(&run));
        let persisted = nxa_config::load(&path)
            .expect("the document is readable")
            .expect("it exists");
        assert_eq!(persisted.recent(), vec!["m1".to_owned()]);
        std::fs::remove_dir_all(&directory).expect("temporary directory removed");
    }

    #[test]
    fn old_stdio_child_keeps_the_bind_at_create_notice() {
        let mut old = Frontend::with_config(session(), configured(2, &[], &[]));
        old.backend_is_stdio = true;
        old.stdio_submit_model = false;
        old.cycle_model();
        assert!(
            transcript(&old).contains("model changes apply to the next new conversation"),
            "an older child still reports the revision-1 limitation"
        );

        let mut current = Frontend::with_config(session(), configured(2, &[], &[]));
        current.backend_is_stdio = true;
        current.stdio_submit_model = true;
        current.cycle_model();
        assert!(
            !transcript(&current).contains("model changes apply to the next new conversation"),
            "a submit-model child applies the change to the next run"
        );
    }

    #[test]
    fn stdio_restore_adopts_the_child_session_and_reuses_the_decoder() {
        let item = nxa_core::provider::ModelContextItem::user_text("saved conversation")
            .expect("valid restored item");
        let restored =
            CommandResponse::new(request("req-restore-stdio"), CommandReply::Accepted, None)
                .with_restored_session(session())
                .with_restored_history(vec![item], 2);
        let result = serde_json::json!({
            "session": "sess-child-adopted",
            "restored": nxa_wire::encode_command_response(&restored),
        });

        let (adopted, response) =
            backend::decode_restore_result(&result).expect("the child restore result decodes");
        assert_eq!(adopted.as_str(), "sess-child-adopted");
        assert_eq!(response.reply(), CommandReply::Accepted);
        assert_eq!(
            response.restored_history(),
            restored.restored_history(),
            "the nested response carries the in-process presentation data"
        );
        assert_eq!(response.restored_omitted_items(), 2);

        let mut front = Frontend::with_config(adopted, defaults_config());
        front.state.set_session_label("s2");
        front
            .state
            .record_restored_history(response.restored_history());
        assert!(transcript(&front).contains("saved conversation"));
    }

    #[test]
    fn workspace_header_comes_from_the_reported_child_root() {
        let mut front = Frontend::with_config(session(), defaults_config());
        front.apply_workspace_root(Some("/canonical/workspace"));
        assert_eq!(front.state.project_dir(), Some("/canonical/workspace"));
        front.apply_workspace_root(None);
        assert_eq!(
            front.state.project_dir(),
            None,
            "a child reporting no root must not keep the TUI process directory"
        );
    }

    #[test]
    fn dropping_an_idle_stdio_slot_sends_session_close() {
        let recorder = Arc::new(Mutex::new(Vec::new()));
        let slot_session = SessionId::new("sess-close").expect("valid session");
        let backend_session =
            backend::StdioSession::for_close_test(slot_session.clone(), Arc::clone(&recorder));
        let (_runtime, streams) = build_runtime().expect("demo wiring builds");
        let front = Frontend::with_config(slot_session.clone(), defaults_config());
        drop(SessionSlot {
            label: "s1".to_owned(),
            backend: BackendSession::Stdio(backend_session),
            streams,
            front,
        });
        assert_eq!(
            recorder.lock().expect("close recorder lockable").as_slice(),
            &[slot_session]
        );
    }

    #[test]
    fn dropping_a_slot_with_an_unfinished_run_leaves_close_to_eof() {
        let recorder = Arc::new(Mutex::new(Vec::new()));
        let slot_session = SessionId::new("sess-close-live").expect("valid session");
        let backend_session =
            backend::StdioSession::for_close_test(slot_session.clone(), Arc::clone(&recorder));
        let (_runtime, streams) = build_runtime().expect("demo wiring builds");
        let mut front = Frontend::with_config(slot_session, defaults_config());
        front.merger.adopt(&run_id("run-unfinished"));
        drop(SessionSlot {
            label: "s1".to_owned(),
            backend: BackendSession::Stdio(backend_session),
            streams,
            front,
        });
        assert!(
            recorder.lock().expect("close recorder lockable").is_empty(),
            "an active run is left to the child's EOF handling"
        );
    }

    #[test]
    fn older_stdio_child_without_workspace_keeps_restore_unavailable() {
        let old = nxa_wire::ReadyInfo {
            protocol: 1,
            server: "nxa-headless/0.3.0".to_owned(),
            capabilities: vec!["history".to_owned()],
            limits: nxa_wire::Limits {
                max_frame_bytes: 1_048_576,
                max_pending_requests: 64,
                max_sessions: 8,
            },
            workspace: None,
        };
        assert!(!backend::ready_supports_restore(&old));
        let current = nxa_wire::ReadyInfo {
            workspace: Some(nxa_wire::WorkspaceInfo {
                root: None,
                execution: None,
                report: None,
            }),
            ..old
        };
        assert!(backend::ready_supports_restore(&current));
    }

    #[test]
    fn stdio_config_snapshot_builds_picker_favourites_recents_and_modes() {
        let mut front = Frontend::with_config(session(), defaults_config());
        front.use_config_snapshot(test_config_snapshot(), true);

        let config = front.config_snapshot();
        assert_eq!(
            config
                .models()
                .iter()
                .map(|m| m.id.as_str())
                .collect::<Vec<_>>(),
            ["m0", "m1", "m2"]
        );
        assert_eq!(config.favourites(), ["m0".to_owned()]);
        assert_eq!(
            config.recent(),
            ["m2".to_owned(), "m1".to_owned()],
            "recents keep the snapshot's most-recent-first order"
        );
        assert_eq!(config.modes().len(), 1);
        assert_eq!(config.default_mode(), Some("review"));
        assert!(front.state.reasoning_visible());
        assert_eq!(
            front.active_model.as_deref(),
            Some("m2"),
            "the boot model comes from the snapshot recents"
        );

        front.open_model_picker();
        assert_eq!(
            front
                .state
                .model_choices()
                .iter()
                .map(|choice| choice.id.as_str())
                .collect::<Vec<_>>(),
            ["m0", "m1", "m2"]
        );
    }

    #[test]
    fn stdio_config_record_use_is_sent_once_per_run() {
        let mut front = Frontend::with_config(session(), defaults_config());
        let (client, fake) = backend::ConfigClient::test(test_config_snapshot());
        front.stdio_config = Some(client);
        let run = run_id("run-stdio-config");
        front.merger.adopt(&run);
        front.run_models.insert(run.clone(), "m1".to_owned());

        assert!(front.apply_events(vec![started(&run, 0), finished(&run, 1)]));
        assert_eq!(fake.calls(), ["config.record-use"]);
        front.record_model_use(&run);
        assert_eq!(
            fake.calls(),
            ["config.record-use"],
            "a run records its use exactly once through the child"
        );
    }

    #[test]
    fn stdio_config_save_failure_keeps_the_snapshot_and_shows_the_existing_notice() {
        let mut front = Frontend::with_config(session(), defaults_config());
        let (client, fake) = backend::ConfigClient::test(test_config_snapshot());
        fake.fail_next_save();
        front.stdio_config = Some(client);
        let run = run_id("run-stdio-save-failed");
        front.merger.adopt(&run);
        front.run_models.insert(run.clone(), "m1".to_owned());

        assert!(front.apply_events(vec![started(&run, 0), finished(&run, 1)]));
        assert!(transcript(&front).contains("config save failed"));
        assert_eq!(
            front
                .config_snapshot()
                .models()
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            ["m0", "m1", "m2"],
            "the rejected reply's snapshot still refreshes the presentation"
        );
    }

    #[test]
    fn older_stdio_child_without_config_capability_keeps_local_document_writes() {
        let directory = temp_config_dir("older-child-local");
        let path = directory.join("config.json");
        let config = configured(3, &[], &[]);
        config.user_config.lock().expect("config lockable").path = Some(path.clone());
        let (run, mut front) = frontend_with(config);
        front.backend_is_stdio = true;
        front.stdio_submit_model = false;
        assert!(front.stdio_config.is_none());
        front.run_models.insert(run.clone(), "m1".to_owned());

        assert!(front.apply_events(vec![started(&run, 0), finished(&run, 1)]));
        let persisted = nxa_config::load(&path)
            .expect("the document is readable")
            .expect("it exists");
        assert_eq!(
            persisted.recent(),
            ["m1".to_owned()],
            "without the config capability the local document is still written"
        );
        std::fs::remove_dir_all(&directory).expect("temporary directory removed");
    }

    #[test]
    fn sessions_serialize_recent_updates_through_the_shared_config_owner() {
        let directory = temp_config_dir("shared-recent");
        let path = directory.join("config.json");
        let config = configured(3, &[], &[]);
        config.user_config.lock().expect("config lockable").path = Some(path.clone());
        let (first_run, mut first) = frontend_with(config.clone());
        let (second_run, mut second) = frontend_with(config);
        first.run_models.insert(first_run.clone(), "m1".to_owned());
        second
            .run_models
            .insert(second_run.clone(), "m2".to_owned());

        // Complete the second slot first, then the first. Each write must
        // include the update already recorded by the other slot.
        assert!(second.apply_events(vec![started(&second_run, 0), finished(&second_run, 1)]));
        assert!(first.apply_events(vec![started(&first_run, 0), finished(&first_run, 1)]));

        let expected = vec!["m1".to_owned(), "m2".to_owned()];
        assert_eq!(first.config_snapshot().recent(), expected);
        let persisted = nxa_config::load(&path)
            .expect("shared config reloads")
            .expect("shared config was saved");
        assert_eq!(persisted.recent(), expected);
        std::fs::remove_dir_all(&directory).expect("temporary directory removed");
    }

    #[test]
    fn new_sessions_boot_from_the_latest_shared_recent_model() {
        let template = configured(3, &[], &[]);
        let mut sessions = SessionRegistry::new(slot("s1", "sess-shared-1", &template), template);
        let run = run_id("shared-config-run");
        let first = sessions.active_mut();
        first.front.merger.adopt(&run);
        first.front.run_models.insert(run.clone(), "m2".to_owned());
        assert!(
            first
                .front
                .apply_events(vec![started(&run, 0), finished(&run, 1)])
        );
        assert_eq!(first.front.active_model.as_deref(), Some("m0"));

        sessions.create().expect("new session builds");
        assert_eq!(sessions.active().front.active_model.as_deref(), Some("m2"));
    }

    #[test]
    fn prepared_provider_selection_survives_picker_changes_before_first_call() {
        let mut front = Frontend::with_config(session(), configured(2, &[], &[]));
        let binding = Arc::new(Mutex::new(LiveSelection {
            config: front.config_snapshot(),
            config_path: None,
            provider_settings: nxa_config::settings::ProviderSettings {
                fallback_call_timeout_seconds: 123,
                ..Default::default()
            },
            active_model: Some("m0".to_owned()),
            demo: false,
            pending_run: None,
            pending_run_id: None,
        }));
        front.attach_live(
            RunSelection::from_handle(binding.clone()),
            None,
            ExecutionMode::Local,
        );

        front.prepare_run_selection();
        front.select_model("m1");
        assert!(
            !front.prepare_run_selection(),
            "a second submit cannot replace the pending run identity"
        );
        front.clear_unaccepted_selection(false);

        let mut binding = binding.lock().expect("selection lockable");
        let captured = binding.pending_run.take().expect("submit snapshot");
        assert_eq!(captured.active_model.as_deref(), Some("m0"));
        assert_eq!(binding.active_model.as_deref(), Some("m1"));
        assert_eq!(
            captured.provider_settings.fallback_call_timeout_seconds,
            123
        );
        assert_eq!(binding.provider_settings, captured.provider_settings);
    }

    #[test]
    fn terminal_before_first_provider_call_clears_only_its_run_snapshot() {
        let mut front = Frontend::with_config(session(), configured(2, &[], &[]));
        let binding = Arc::new(Mutex::new(LiveSelection {
            config: front.config_snapshot(),
            config_path: None,
            provider_settings: Default::default(),
            active_model: Some("m0".to_owned()),
            demo: false,
            pending_run: None,
            pending_run_id: None,
        }));
        front.attach_live(
            RunSelection::from_handle(binding.clone()),
            None,
            ExecutionMode::Local,
        );

        assert!(front.prepare_run_selection());
        let first = run_id("cancelled-before-provider");
        let accepted = CommandResponse::new(
            front.next_request(),
            CommandReply::Accepted,
            Some(first.clone()),
        );
        assert!(settle_submit(&mut front, "first", &accepted, true));
        assert!(
            binding
                .lock()
                .expect("selection lockable")
                .pending_run_id
                .as_ref()
                == Some(&first)
        );

        assert!(front.apply_events(vec![finished(&first, 0)]));
        let binding = binding.lock().expect("selection lockable");
        assert!(binding.pending_run.is_none());
        assert!(binding.pending_run_id.is_none());
    }

    #[test]
    fn provider_discards_snapshot_owned_by_a_different_run() {
        let mut selection = LiveSelection {
            config: user_config_snapshot(&configured(2, &[], &[]).user_config),
            config_path: None,
            provider_settings: Default::default(),
            active_model: Some("m1".to_owned()),
            demo: false,
            pending_run: None,
            pending_run_id: None,
        };
        let mut stale = selection.clone();
        stale.active_model = Some("m0".to_owned());
        selection.pending_run = Some(Box::new(stale));
        let first = run_id("first-run");
        let next = run_id("next-run");
        selection.pending_run_id = Some(first);
        let binding = Arc::new(Mutex::new(selection));

        let captured = take_selection_for_run(&binding, &next);

        assert_eq!(captured.active_model.as_deref(), Some("m1"));
        let binding = binding.lock().expect("selection lockable");
        assert!(binding.pending_run.is_none());
        assert!(binding.pending_run_id.is_none());
    }

    #[test]
    fn an_unwritable_config_path_is_a_notice_and_never_a_crash() {
        let config = configured(2, &[], &[]);
        let directory = temp_config_dir("failed-save");
        // Atomic replacement cannot overwrite a directory.
        let path = directory.join("config.json");
        std::fs::create_dir(&path).expect("blocking directory is creatable");
        config.user_config.lock().expect("config lockable").path = Some(path);
        let (run, mut front) = frontend_with(config);
        front.active_model = Some("m1".to_owned());
        front.run_models.insert(run.clone(), "m1".to_owned());

        assert!(
            front.apply_events(vec![started(&run, 0), finished(&run, 1)]),
            "the terminal outcome is applied"
        );
        let lines = transcript(&front);
        assert!(
            lines.contains("config save failed"),
            "a failed write is reported, not fatal"
        );
        assert!(
            lines.contains("finished: Completed"),
            "the run's outcome is still presented: {lines}"
        );
        std::fs::remove_dir_all(&directory).expect("temporary directory removed");
    }

    #[test]
    fn a_missing_config_file_starts_on_defaults_without_an_error() {
        let directory = temp_config_dir("missing-file");
        let loaded =
            session_config_at(Some(directory.join("config.json"))).expect("a missing file is fine");
        assert_eq!(loaded.active_model, None);
        assert!(
            user_config_snapshot(&loaded.user_config)
                .models()
                .is_empty(),
            "defaults carry no models"
        );
        std::fs::remove_dir_all(&directory).expect("temporary directory removed");
    }

    #[test]
    fn an_invalid_config_file_is_an_explicit_startup_error() {
        let directory = temp_config_dir("invalid-file");
        let path = directory.join("config.json");
        std::fs::write(&path, "{ not json").expect("temporary document written");
        let error = session_config_at(Some(path.clone()))
            .expect_err("a present but broken document must not start silently");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(
            !error.to_string().contains("not json"),
            "the diagnostic does not echo the document: {error}"
        );
        std::fs::remove_dir_all(&directory).expect("temporary directory removed");
    }

    /// A unique empty directory under the platform temp dir, removed by the
    /// caller. Named from `purpose` so parallel tests never share one.
    fn temp_config_dir(purpose: &str) -> std::path::PathBuf {
        let directory = std::env::temp_dir().join(format!("nxa-tui-cfg-{purpose}"));
        std::fs::remove_dir_all(&directory).ok();
        std::fs::create_dir_all(&directory).expect("temporary directory created");
        directory
    }

    /// A frontend whose state owns `run` and is awaiting a decision on `call`.
    fn awaiting_approval(run: &RunId, call: &str) -> Frontend {
        let mut front = Frontend::new(session());
        front.merger.adopt(run);
        assert!(!front.apply_events(vec![started(run, 0), approval(run, 1, call)]));
        front
    }

    #[tokio::test]
    async fn headless_drains_the_scripted_run_and_denies_its_approval() {
        let (runtime, streams) = build_runtime().expect("demo wiring is valid");
        headless(runtime, streams, defaults_config())
            .await
            .expect("the non-terminal fallback always completes");
    }

    #[tokio::test]
    async fn composer_submit_adopts_the_run_and_clears_the_draft() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        front.focus = Focus::Composer;
        front.state.composer_type('h');
        front.state.composer_type('i');

        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert_eq!(front.request_counter, 1, "the submit has its own identity");
        assert_eq!(front.state.composer(), "", "the accepted draft is cleared");
        assert!(
            front.merger.active_run().is_some(),
            "only an accepted reply adopts a run"
        );
        assert_eq!(user_line_count(&front), 1, "the draft is recorded once");
    }

    struct BlockedDiscovery {
        started: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
        release: Mutex<Option<std::sync::mpsc::Receiver<()>>>,
    }

    impl ProviderPort for BlockedDiscovery {
        fn capabilities(&self) -> ProviderCapabilities {
            tui_provider_capabilities()
        }

        fn context_management_for_run(
            &self,
        ) -> (
            nxa_core::ContextManagementSettings,
            Option<nxa_core::ContextWindowDiscovery>,
        ) {
            let started = self.started.lock().unwrap().take().unwrap();
            let release = self.release.lock().unwrap().take().unwrap();
            (
                Default::default(),
                Some(Box::new(move || {
                    started.send(()).unwrap();
                    release.recv_timeout(Duration::from_secs(5)).unwrap();
                    None
                })),
            )
        }

        fn stream(&self, _: &ModelRequest, _: &ProviderContext) -> Vec<ProviderEvent> {
            panic!("cancelled run must not call the model")
        }
    }

    #[tokio::test]
    async fn blocked_discovery_keeps_submit_input_and_cancel_responsive() {
        let (started, discovery_started) = tokio::sync::oneshot::channel();
        let (release, blocked) = std::sync::mpsc::channel();
        let provider = Arc::new(BlockedDiscovery {
            started: Mutex::new(Some(started)),
            release: Mutex::new(Some(blocked)),
        });
        let config = RuntimeConfig {
            limits: tui_runtime_limits(),
            policy: Policy::m0_test(),
            has_approval_handler: true,
        };
        let (runtime, mut streams) = Runtime::try_new(config, provider, vec![]).unwrap();
        let runtime = BackendSession::from_runtime(runtime);
        let mut front = Frontend::new(session());
        type_draft(&mut front, "first");
        tokio::time::timeout(
            Duration::from_secs(1),
            handle_key(&mut front, &runtime, press(KeyCode::Enter)),
        )
        .await
        .expect("submit must not wait for discovery");
        let run = front.merger.active_run().unwrap().clone();
        assert_eq!(front.state.composer(), "");
        assert_eq!(user_line_count(&front), 1);
        tokio::time::timeout(Duration::from_secs(1), discovery_started)
            .await
            .unwrap()
            .unwrap();

        type_draft(&mut front, "second");
        tokio::time::timeout(
            Duration::from_secs(1),
            handle_key(&mut front, &runtime, press(KeyCode::Enter)),
        )
        .await
        .expect("steering must not wait for discovery");
        assert_eq!(front.state.composer(), "");
        assert_eq!(front.merger.active_run(), Some(&run));
        assert_eq!(front.state.queued_prompts, 0);
        assert_eq!(user_line_count(&front), 1);
        type_draft(&mut front, "unsent");
        let command = cancel_command(front.next_request(), &run);
        let response = tokio::time::timeout(Duration::from_secs(1), runtime.handle(command))
            .await
            .expect("cancel must not wait for discovery");
        assert_eq!(response.reply(), CommandReply::Accepted);
        assert_eq!(front.state.composer(), "unsent");
        release.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                let event = streams.control.recv().await.unwrap();
                if let EventPayload::RunFinished(finished) = event.payload() {
                    assert_eq!(finished.outcome(), nxa_core::RunOutcome::Cancelled);
                    break;
                }
            }
        })
        .await
        .expect("cancelled run finishes after discovery returns");
    }

    /// Types a full draft one char at a time, like the key handler would.
    fn type_draft(front: &mut Frontend, text: &str) {
        front.focus = Focus::Composer;
        for char in text.chars() {
            front.state.composer_type(char);
        }
    }

    fn type_command(front: &mut Frontend, command: &str) {
        front.focus = Focus::Viewport;
        front.state.arm_colon();
        for char in command.chars() {
            front.state.command_line_push(char);
        }
    }

    #[tokio::test]
    async fn slash_prefix_is_prompt_text_not_a_desktop_command() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        type_draft(&mut front, "/help");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert_eq!(
            front.request_counter, 1,
            "slash input is submitted as a task"
        );
        assert_eq!(front.state.composer(), "", "the accepted task is cleared");
        assert_eq!(user_line_count(&front), 1);
        assert!(
            !transcript(&front).contains("/model —"),
            "slash input was not routed to local help"
        );
    }

    #[tokio::test]
    async fn desktop_q_quit_requires_enter() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        front.focus = Focus::Viewport;
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('q'))).await);
        type_command(&mut front, "q");
        assert!(handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert_eq!(front.request_counter, 0, "quitting issues no command");
    }

    #[tokio::test]
    async fn desktop_model_commands_open_picker_and_set_exact_id() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let (_run, mut front) = frontend_with(configured(2, &[], &[]));
        assert_eq!(front.active_model.as_deref(), Some("m0"));

        type_command(&mut front, "m");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert_eq!(front.request_counter, 0, "opening the picker is local");
        assert!(front.state.overlay_open(), "bare :m opens the picker");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert!(!front.state.overlay_open(), "confirming closes the picker");
        assert!(
            transcript(&front).contains("model: m0"),
            "confirming the first row selects it"
        );

        type_command(&mut front, "model set m1");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert_eq!(front.active_model.as_deref(), Some("m1"));
        assert_eq!(front.state.active_model(), Some("m1"), "display follows");
        assert_eq!(front.request_counter, 0, "switching is local");

        type_command(&mut front, "model set ghost");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert_eq!(
            front.active_model.as_deref(),
            Some("m1"),
            "failed switch keeps"
        );
        assert!(
            transcript(&front).contains("unknown model"),
            "failures name the fix"
        );
        assert!(
            transcript(&front).contains("m0"),
            "failures list what exists"
        );
    }

    #[tokio::test]
    async fn model_picker_filters_navigates_confirms_and_cancels() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let (_run, mut front) = frontend_with(configured(3, &[], &[]));
        type_command(&mut front, "m");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert!(front.state.overlay_open());
        assert_eq!(front.state.picker_matches().len(), 3);

        // Narrow to one row, then confirm it.
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('m'))).await);
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('2'))).await);
        assert_eq!(front.state.picker_matches().len(), 1);
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert!(!front.state.overlay_open(), "confirm closes the picker");
        assert_eq!(front.active_model.as_deref(), Some("m2"));
        assert!(
            transcript(&front).contains("model: m2"),
            "confirmation runs the exact-id selection"
        );

        // Reopen and cancel: the selection is untouched.
        type_command(&mut front, "m");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Down)).await);
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);
        assert!(!front.state.overlay_open(), "esc dismisses");
        assert_eq!(front.active_model.as_deref(), Some("m2"));
    }

    #[tokio::test]
    async fn model_picker_keys_never_reach_the_composer() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let (_run, mut front) = frontend_with(configured(2, &[], &[]));
        type_command(&mut front, "m");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        // `a`/`d` decide approvals; behind the picker they are filter text.
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('a'))).await);
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('d'))).await);
        assert_eq!(front.state.composer(), "", "the draft is untouched");
        assert_eq!(front.state.picker_filter(), "ad");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);
        assert_eq!(front.active_model.as_deref(), Some("m0"));
    }

    #[tokio::test]
    async fn approval_arrival_dismisses_the_model_picker() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let (run, mut front) = frontend_with(configured(2, &[], &[]));
        type_command(&mut front, "model");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert!(front.state.overlay_open());

        front.apply_events(vec![started(&run, 0), approval(&run, 1, "call-1")]);
        assert_eq!(front.focus, Focus::ApprovalCard);
        assert!(
            !front.state.overlay_open(),
            "the approval owns the keyboard, not the picker"
        );
    }

    #[tokio::test]
    async fn viewport_insert_keys_return_to_the_composer() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let (_run, mut front) = frontend_with(configured(2, &[], &[]));
        front.focus = Focus::Viewport;
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('i'))).await);
        assert_eq!(front.focus, Focus::Composer);
        assert_eq!(front.state.composer(), "", "insert types nothing");

        front.focus = Focus::Viewport;
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('o'))).await);
        assert_eq!(front.focus, Focus::Composer);
        assert_eq!(
            front.state.composer(),
            "\n",
            "open-line starts a fresh line"
        );
    }

    #[tokio::test]
    async fn desktop_commands_wait_for_enter_and_escape_cancels() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let (_run, mut front) = frontend_with(configured(2, &[], &[]));
        front.focus = Focus::Viewport;

        // Typing a command has no side effects until Enter.
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char(':'))).await);
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('m'))).await);
        assert!(!front.state.overlay_open());
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert!(front.state.overlay_open());
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);

        // Single q never quits; only the executed :q command does.
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('q'))).await);
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char(':'))).await);
        for char in "q".chars() {
            assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char(char))).await);
        }
        assert!(handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn local_skill_preview_opens_without_submitting_or_recording_its_body() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        // An older stdio child without `skills-catalog` keeps the local read.
        front.backend_is_stdio = true;
        let dir = temp_config_dir("local-skills");
        let path = dir.join("config.json");
        let skill = dir.join("skills/review");
        std::fs::create_dir_all(&skill).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: review\ndescription: Review changes\n---\nPrivate preview",
        )
        .unwrap();
        front.user_config.lock().unwrap().path = Some(path.clone());
        let (_, list) = local_skill_document(Some(&path), None).unwrap();
        assert!(list.contains("user:review — Review changes"));
        assert!(!list.contains("Private preview"));
        let (_, preview) = local_skill_document(Some(&path), Some("user:review")).unwrap();
        assert_eq!(preview, "Private preview");
        assert!(local_skill_document(Some(&path), Some("project:review")).is_err());
        type_command(&mut front, "skills user:review");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert!(front.state.help_open());
        assert!(front.state.active_run().is_none());
        assert!(!transcript(&front).contains("Private preview"));
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);
        assert!(!front.state.help_open());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(not(unix))]
    #[tokio::test]
    async fn local_skills_report_unsupported_on_windows() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        front.backend_is_stdio = true;
        let message = "Local Skills are unavailable on this platform.";
        assert_eq!(local_skill_document(None, None), Err(message));
        assert_eq!(
            local_skill_document(None, Some("user:review")),
            Err(message)
        );
        type_command(&mut front, "skills user:review");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert!(!front.state.help_open());
        assert!(front.state.active_run().is_none());
        assert!(
            transcript(&front).contains(message),
            "{}",
            transcript(&front)
        );
    }

    fn test_catalog_client(paths: &[&str]) -> (CatalogClient, Arc<backend::TestCatalogClient>) {
        CatalogClient::test(
            nxa_wire::SkillList {
                entries: vec![nxa_wire::SkillListEntry {
                    id: "user:review".to_owned(),
                    description: "Child review".to_owned(),
                }],
            },
            Some(nxa_wire::SkillPreview {
                title: "Skill preview · user:review".to_owned(),
                text: "Child body".to_owned(),
                truncated: false,
            }),
            nxa_wire::ProjectCompletion {
                paths: paths.iter().map(|path| (*path).to_owned()).collect(),
                truncated: false,
            },
        )
    }

    #[tokio::test]
    async fn stdio_skills_dialog_and_preview_use_the_child_ops() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        front.backend_is_stdio = true;
        let (client, fake) = test_catalog_client(&[]);
        front.stdio_skills = Some(client);

        type_command(&mut front, "skills");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert!(front.state.help_open());
        let (title, text) = front
            .state
            .local_document()
            .expect("the child catalog opens a dialog");
        assert_eq!(title, "Skills");
        assert!(text.contains("user:review — Child review"), "{text}");
        assert!(!text.contains("Child body"));

        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);
        type_command(&mut front, "skills user:review");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        let (title, text) = front
            .state
            .local_document()
            .expect("the child preview opens a dialog");
        assert_eq!(title, "Skill preview · user:review");
        assert_eq!(text, "Child body");
        assert_eq!(fake.calls(), ["skills.list", "skills.preview"]);
        assert!(front.state.active_run().is_none());
    }

    #[tokio::test]
    async fn stdio_completion_uses_the_child_and_drops_a_stale_reply() {
        let mut front = Frontend::new(session());
        front.backend_is_stdio = true;
        front.state.set_project_dir("/workspace");
        let (client, fake) = test_catalog_client(&["src/main.rs"]);
        front.stdio_path_completion = Some(client);
        front.state.composer_type('@');
        front.state.composer_type('s');
        front.refresh_file_completions();

        let mut applied = false;
        for _ in 0..100 {
            tokio::task::yield_now().await;
            if front.poll_file_completions() {
                applied = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(applied, "the child reply is applied");
        assert_eq!(fake.calls(), ["project.complete"]);
        assert_eq!(
            front
                .state
                .completions()
                .iter()
                .map(|item| item.insert.as_str())
                .collect::<Vec<_>>(),
            ["src/main.rs"]
        );

        // A reply bound to an older prefix/generation never replaces the
        // newer candidate set.
        front.cancel_file_completions();
        front.state.composer_type('n');
        front.completion_generation = 2;
        let (sender, receiver) = tokio::sync::oneshot::channel();
        sender
            .send(Ok(nxa_wire::ProjectCompletion {
                paths: vec!["old-prefix.txt".to_owned()],
                truncated: false,
            }))
            .expect("stale reply is deliverable");
        front.pending_completion = Some(PendingCompletion {
            generation: 1,
            query: "s".to_owned(),
            receiver,
        });
        assert!(!front.poll_file_completions(), "the stale reply is dropped");
        assert!(
            front
                .state
                .completions()
                .iter()
                .all(|item| item.insert != "old-prefix.txt")
        );

        let (sender, receiver) = tokio::sync::oneshot::channel();
        sender
            .send(Ok(nxa_wire::ProjectCompletion {
                paths: vec!["new-prefix.txt".to_owned()],
                truncated: false,
            }))
            .expect("current reply is deliverable");
        front.pending_completion = Some(PendingCompletion {
            generation: 2,
            query: "sn".to_owned(),
            receiver,
        });
        assert!(front.poll_file_completions(), "the current reply applies");
        assert_eq!(
            front
                .state
                .completions()
                .iter()
                .map(|item| item.insert.as_str())
                .collect::<Vec<_>>(),
            ["new-prefix.txt"]
        );
    }

    #[test]
    fn older_stdio_child_keeps_local_completion_and_skills_fallback() {
        let root = std::env::temp_dir().join(format!(
            "nxa-tui-old-stdio-{}-{}",
            std::process::id(),
            SESSION_NONCE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/main.rs"), "contents").unwrap();
        let mut front = Frontend::new(session());
        front.backend_is_stdio = true;
        front
            .state
            .set_project_dir(root.to_string_lossy().into_owned());
        front.state.composer_type('@');
        for ch in "src/mai".chars() {
            front.state.composer_type(ch);
        }
        front.refresh_file_completions();
        assert_eq!(
            front
                .state
                .completions()
                .iter()
                .map(|item| item.insert.as_str())
                .collect::<Vec<_>>(),
            ["src/main.rs"],
            "without project-complete the local scan is retained"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn slash_usage_reports_observed_counters_or_their_absence() {
        use nxa_core::{RunId, SessionId, Usage, UsageFinality};
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        type_command(&mut front, "usage");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert!(
            transcript(&front).contains("no usage observed yet"),
            "absence is explicit"
        );

        let run = RunId::new("run-usage").expect("valid");
        front.merger.adopt(&run);
        front.apply_events(vec![started(&run, 0)]);
        let usage = RunEvent::new(
            SessionId::new("sess-1").expect("valid"),
            run,
            1,
            EventPayload::UsageUpdated(Usage::new(Some(10), None, UsageFinality::Final)),
        );
        front.apply_events(vec![usage]);
        type_command(&mut front, "usage");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert!(
            transcript(&front).contains("in:10 out:?"),
            "unknown stays unknown, never zero"
        );
    }

    #[tokio::test]
    async fn slash_unknown_names_help() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        type_command(&mut front, "frobnicate");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert_eq!(front.request_counter, 0, "unknown routes locally too");
        assert!(
            transcript(&front).contains("unknown command :frobnicate"),
            "the word is echoed for correction"
        );
        assert!(transcript(&front).contains(":help"));
    }

    #[tokio::test]
    async fn ctrl_t_cycles_the_model_variant_in_composer_and_viewport() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        front.focus = Focus::Composer;
        assert_eq!(front.state.variant(), "");
        let ctrl_t = || KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL);
        assert!(!handle_key(&mut front, &runtime, ctrl_t()).await);
        assert_eq!(front.state.variant(), "minimal");
        front.focus = Focus::Viewport;
        assert!(!handle_key(&mut front, &runtime, ctrl_t()).await);
        assert_eq!(front.state.variant(), "low");
        assert_eq!(front.request_counter, 0, "cycling issues no command");
    }

    #[tokio::test]
    async fn composer_keys_edit_the_draft_and_cycle_focus() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        front.focus = Focus::Composer;

        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('a'))).await);
        assert!(
            !handle_key(&mut front, &runtime, ctrl('j')).await,
            "Ctrl+J is an explicit newline, never typed text"
        );
        assert_eq!(front.state.composer(), "a\n");

        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Backspace)).await);
        assert_eq!(front.state.composer(), "a");

        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Tab)).await);
        assert_eq!(
            front.focus,
            Focus::Composer,
            "Tab cycles the mode, not focus"
        );
        assert_eq!(
            front.state.mode().id,
            "plan",
            "build cycles to plan on the first Tab"
        );
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Tab)).await);
        assert_eq!(
            front.state.mode().id,
            "build",
            "the second Tab wraps back to build"
        );
        assert_eq!(front.focus, Focus::Composer, "mode cycling keeps focus");

        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);
        assert_eq!(front.focus, Focus::Viewport, "Esc parks in the viewport");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);
        assert_eq!(
            front.focus,
            Focus::Viewport,
            "Esc in normal mode must not enter composer edit mode"
        );
        assert!(!front.state.approval_detail_open(), "Esc never decides");
        assert_eq!(front.request_counter, 0, "no focus key issues a command");
    }

    #[tokio::test]
    async fn container_execution_selects_the_next_task_mode() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        front.execution = ExecutionMode::Container;
        front.focus = Focus::Composer;
        let before = front.state.mode().id.clone();

        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Tab)).await);
        assert_ne!(front.state.mode().id, before);
        assert!(
            front
                .state
                .transcript()
                .iter()
                .any(|entry| entry.contains("next task will switch container access mode"))
        );
    }

    #[tokio::test]
    async fn composer_pages_without_leaving_the_composer() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        for index in 0..30 {
            front.state.record_submitted(&format!("entry {index}"));
        }
        front.state.set_viewport(40, 8);
        front.focus = Focus::Composer;

        assert!(!handle_key(&mut front, &runtime, press(KeyCode::PageUp)).await);
        assert_eq!(front.focus, Focus::Composer, "paging keeps typing focus");
        assert!(front.state.scrollback() > 0, "composer PgUp pages history");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::PageDown)).await);
        assert_eq!(
            front.state.scrollback(),
            0,
            "composer PgDn returns to the tail"
        );

        // Left/Right move the draft caret; folding is mouse-only, so
        // arrow keys can never disturb the draft or the selection.
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Left)).await);
        assert_eq!(front.state.composer_caret(), 0, "caret stays put on empty");
        assert_eq!(front.focus, Focus::Composer, "arrows keep typing focus");
        for char in ['a', 'b'] {
            assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char(char))).await);
        }
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Left)).await);
        assert_eq!(front.state.composer_caret(), 1);
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('X'))).await);
        assert_eq!(front.state.composer(), "aXb", "typing inserts at the caret");
        assert_eq!(
            front.request_counter, 0,
            "paging and arrows issue no command"
        );
    }

    #[tokio::test]
    async fn esc_steps_back_one_rung_from_the_approval_card() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let run = run_id("run-esc-rungs");
        let mut front = awaiting_approval(&run, "c1-0");
        front.focus = Focus::ApprovalCard;

        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('i'))).await);
        assert!(front.state.approval_detail_open(), "i opens the detail");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);
        assert!(!front.state.approval_detail_open(), "Esc closes the detail");
        assert_eq!(
            front.focus,
            Focus::ApprovalCard,
            "the card keeps focus so allow/deny stay one keypress away"
        );
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);
        assert_eq!(front.focus, Focus::Viewport, "Esc returns to normal mode");
        assert!(
            front.live_approval.is_some(),
            "stepping back decides nothing"
        );
    }

    #[tokio::test]
    async fn approval_keys_scroll_the_detail_and_never_decide() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let run = run_id("run-approval-keys");
        let mut front = awaiting_approval(&run, "c1-0");
        front.focus = Focus::ApprovalCard;

        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('i'))).await);
        assert!(front.state.approval_detail_open(), "i opens the detail");
        for key in [
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::PageUp,
            KeyCode::PageDown,
        ] {
            assert!(
                !handle_key(&mut front, &runtime, press(key)).await,
                "scrolling the expanded detail never exits the loop"
            );
        }
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('i'))).await);
        assert!(!front.state.approval_detail_open(), "i closes the detail");

        front.focus = Focus::Viewport;
        for key in [
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::PageUp,
            KeyCode::PageDown,
        ] {
            assert!(!handle_key(&mut front, &runtime, press(key)).await);
        }
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Left)).await);
        assert_eq!(front.request_counter, 0, "navigation issues no command");
        assert!(
            front.live_approval.is_some(),
            "inspection leaves the approval undecided"
        );
        assert!(
            front.state.pending_approval().is_some(),
            "the card is still awaiting a decision"
        );
    }

    #[tokio::test]
    async fn viewport_arrows_never_fold_or_select() {
        // Keyboard folding is removed: Left/Right/h/l are inert everywhere,
        // and only a mouse click expands or collapses a tool card.
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let run = run_id("run-arrows-inert");
        let mut front = Frontend::new(session());
        front.merger.adopt(&run);
        front.apply_events(vec![started(&run, 0), text(&run, 1, "hello")]);
        front.focus = Focus::Viewport;
        assert!(front.state.selected().is_none());

        for key in [
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Char('h'),
            KeyCode::Char('l'),
        ] {
            assert!(!handle_key(&mut front, &runtime, press(key)).await);
        }
        assert!(front.state.selected().is_none(), "arrows select nothing");
        assert_eq!(front.request_counter, 0, "inert arrows issue no command");
        assert!(front.state.entry_count() > 0);
    }

    #[tokio::test]
    async fn composer_arrows_recall_submitted_inputs() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        front.state.record_submitted("first task");
        front.state.record_submitted("second task");
        front.focus = Focus::Composer;
        assert_eq!(front.state.composer(), "");

        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Up)).await);
        assert_eq!(front.focus, Focus::Composer, "Up keeps typing focus");
        assert_eq!(front.state.composer(), "second task");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Up)).await);
        assert_eq!(front.state.composer(), "first task");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Up)).await);
        assert_eq!(
            front.state.composer(),
            "first task",
            "recall stops at the oldest"
        );
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Down)).await);
        assert_eq!(front.state.composer(), "second task");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Down)).await);
        assert_eq!(
            front.state.composer(),
            "",
            "Down past newest restores the draft"
        );
        assert_eq!(front.request_counter, 0, "recall issues no command");
    }

    #[test]
    fn base64_encode_matches_rfc4648_vectors() {
        for (raw, encoded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("hello", "aGVsbG8="),
            ("\u{65e5}\u{672c}", "5pel5pys"),
        ] {
            assert_eq!(base64_encode(raw.as_bytes()), encoded, "{raw:?}");
        }
    }

    #[test]
    fn composer_hit_accounts_for_scrolled_rows_and_columns() {
        let mut state = AppState::new();
        for ch in "first\n中文abcdef".chars() {
            if ch == '\n' {
                state.composer_newline();
            } else {
                state.composer_type(ch);
            }
        }
        state.set_pointer_geometry(nxa_tui::state::PointerGeometry {
            composer_x: 0,
            composer_y: 0,
            composer_rows: 1,
            composer_scroll_y: 1,
            composer_scroll_x: 4,
            ..Default::default()
        });
        assert_eq!(composer_hit(&state, 1, 1), Some(8));
        assert_eq!(composer_hit(&state, 3, 1), Some(10));
    }

    #[tokio::test]
    async fn ctrl_c_copies_a_live_selection_silently_before_the_draft() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        front.clipboard_writer = |text, _| {
            assert_eq!(text, "hello");
            true
        };
        type_draft(&mut front, "hello world");
        let mut terminal = fixed_terminal();
        draw(&mut terminal, &mut front).expect("frame draws");
        let geo = front.state.pointer_geometry();
        let row = geo.composer_y + 1;
        let at = |kind, column| MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::empty(),
        };
        assert!(handle_mouse(
            &mut front,
            at(MouseEventKind::Down(MouseButton::Left), geo.composer_x + 1)
        ));
        assert!(handle_mouse(
            &mut front,
            at(MouseEventKind::Drag(MouseButton::Left), geo.composer_x + 6)
        ));
        assert_eq!(
            front.state.composer_selection_text().as_deref(),
            Some("hello")
        );
        // The first Ctrl+C copies the live selection silently: the
        // draft survives and the loop stays up.
        assert!(!handle_key(&mut front, &runtime, ctrl('c')).await);
        assert_eq!(front.state.text_selection(), None, "highlight cleared");
        assert_eq!(
            front.state.toast(),
            Some("copied 5 chars"),
            "the copy confirms with a toast"
        );
        assert_eq!(front.state.composer(), "hello world", "draft untouched");
        assert!(
            !transcript(&front).contains("copied"),
            "the copy reports nothing"
        );
        // The next Ctrl+C resumes the documented order: draft first.
        assert!(!handle_key(&mut front, &runtime, ctrl('c')).await);
        assert_eq!(front.state.composer(), "", "draft cleared second");
    }

    #[test]
    fn clipboard_helper_prefers_platform_tools_in_order() {
        // Nothing installed: no helper, OSC 52 fallback applies.
        assert_eq!(clipboard_command(&|_| false), None);
        #[cfg(target_os = "macos")]
        {
            let probe = |name: &str| name == "pbcopy";
            assert_eq!(clipboard_command(&probe), Some(("pbcopy", &[] as &[&str])));
        }
        #[cfg(target_os = "linux")]
        {
            let none = |_: &str| false;
            assert_eq!(clipboard_command(&none), None);
            let xclip = |name: &str| name == "xclip";
            assert_eq!(
                clipboard_command(&xclip),
                Some(("xclip", &["-selection", "clipboard"] as &[&str]))
            );
            // Wayland first when both exist.
            let both = |name: &str| name == "wl-copy" || name == "xclip";
            assert_eq!(clipboard_command(&both), Some(("wl-copy", &[] as &[&str])));
        }
    }

    #[test]
    fn tool_header_click_expands_on_release_and_drag_does_not_fold() {
        use nxa_core::{EffectState, Evidence, ExecutionStatus, ToolFinishedInfo, ToolOutcome};
        let mut front = Frontend::new(session());
        let run = run_id("run-tool-click");
        front.state.apply_event(&started(&run, 0));
        let output = (0..20)
            .map(|n| format!("output-{n}"))
            .collect::<Vec<_>>()
            .join("\n");
        front.state.apply_event(&RunEvent::new(
            session(),
            run.clone(),
            1,
            EventPayload::ToolFinished(ToolFinishedInfo {
                call: CallId::new("call-click").unwrap(),
                outcome: ToolOutcome::new(
                    ExecutionStatus::Succeeded,
                    EffectState::KnownNotApplied,
                    Evidence::HostObserved,
                    output,
                    false,
                )
                .unwrap(),
            }),
        ));
        let mut terminal = fixed_terminal();
        for expanded in [true, false] {
            draw(&mut terminal, &mut front).unwrap();
            let geo = front.state.pointer_geometry();
            let window = window_lines(&front.state);
            let row = if expanded {
                window
                    .iter()
                    .position(|line| line.trim() == "output-19")
                    .unwrap()
            } else {
                (0..window.len())
                    .find(|row| front.state.tool_header_at(*row) == Some(1))
                    .unwrap()
            };
            let at = |kind| MouseEvent {
                kind,
                column: geo.body_x + 1,
                row: geo.body_y + geo.content_offset as u16 + row as u16,
                modifiers: KeyModifiers::empty(),
            };
            let before = front.state.entry(1).unwrap().folded;
            assert!(handle_mouse(
                &mut front,
                at(MouseEventKind::Down(MouseButton::Left))
            ));
            assert_eq!(front.state.entry(1).unwrap().folded, before);
            if expanded {
                front.state.apply_event(&RunEvent::new(
                    session(),
                    run.clone(),
                    2,
                    EventPayload::UsageUpdated(nxa_core::Usage::new(
                        None,
                        None,
                        nxa_core::UsageFinality::Provisional,
                    )),
                ));
                assert!(
                    front.state.text_selection().is_none(),
                    "runtime updates clear selection during a click"
                );
                draw(&mut terminal, &mut front).unwrap();
            }
            assert!(handle_mouse(
                &mut front,
                at(MouseEventKind::Up(MouseButton::Left))
            ));
            assert_eq!(front.state.entry(1).unwrap().folded, !expanded);
            assert_eq!(front.focus, Focus::Composer);
            assert!(front.live_approval.is_none());
        }
        draw(&mut terminal, &mut front).unwrap();
        let geo = front.state.pointer_geometry();
        let window = window_lines(&front.state);
        let row = (0..window.len())
            .find(|row| front.state.tool_header_at(*row) == Some(1))
            .unwrap();
        let at = |kind, column| MouseEvent {
            kind,
            column,
            row: geo.body_y + geo.content_offset as u16 + row as u16,
            modifiers: KeyModifiers::empty(),
        };
        handle_mouse(
            &mut front,
            at(MouseEventKind::Down(MouseButton::Left), geo.body_x + 1),
        );
        handle_mouse(
            &mut front,
            at(MouseEventKind::Drag(MouseButton::Left), geo.body_x + 4),
        );
        handle_mouse(
            &mut front,
            at(MouseEventKind::Up(MouseButton::Left), geo.body_x + 4),
        );
        assert!(
            front.state.entry(1).unwrap().folded,
            "drag copies, never toggles"
        );
        assert!(body_hit(&front.state, &window, geo.body_x, geo.body_y - 1).is_none());
    }

    #[test]
    fn mouse_drag_selects_body_text_and_release_toasts_silently() {
        let mut front = Frontend::new(session());
        front.clipboard_writer = |text, _| {
            assert_eq!(text, "selectable");
            true
        };
        front.state.notice("selectable words here");
        let mut terminal = fixed_terminal();
        draw(&mut terminal, &mut front).expect("frame draws");
        let geo = front.state.pointer_geometry();
        assert!(geo.content_len > 0, "content rows exist");
        // The body line reads "  selectable words here": drag over
        // "selectable" (columns 2..12 of content row 1).
        let row = geo.body_y + geo.content_offset as u16 + 1;
        let press = |column| MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::empty(),
        };
        let drag = |column| MouseEvent {
            kind: MouseEventKind::Drag(MouseButton::Left),
            column,
            row,
            modifiers: KeyModifiers::empty(),
        };
        assert!(handle_mouse(&mut front, press(geo.body_x + 2)));
        assert!(handle_mouse(&mut front, drag(geo.body_x + 12)));
        assert!(handle_mouse(
            &mut front,
            MouseEvent {
                kind: MouseEventKind::Up(MouseButton::Left),
                column: geo.body_x + 12,
                row,
                modifiers: KeyModifiers::empty(),
            }
        ));
        assert_eq!(
            front.state.toast(),
            Some("copied 10 chars"),
            "release confirms with a toast"
        );
        assert_eq!(
            front.state.text_selection(),
            None,
            "the highlight clears with the copy"
        );
        assert!(
            !transcript(&front).contains("copied"),
            "the transcript stays clean"
        );
    }

    #[test]
    fn mouse_drag_maps_wide_glyph_cells_to_characters() {
        // "  \u{4e2d}\u{6587}\u{6d4b}\u{8bd5}\u{5185}\u{5bb9}": cells 2-3, 4-5, 6-7,
        // 8-9, 10-11, 12-13. A cell drag 4..10 must yank chars 1..4.
        let mut front = Frontend::new(session());
        front.clipboard_writer = |text, _| {
            assert_eq!(text, "文测试");
            true
        };
        front
            .state
            .notice("\u{4e2d}\u{6587}\u{6d4b}\u{8bd5}\u{5185}\u{5bb9}");
        let mut terminal = fixed_terminal();
        draw(&mut terminal, &mut front).expect("frame draws");
        let geo = front.state.pointer_geometry();
        let row = geo.body_y + geo.content_offset as u16 + 1;
        let at = |kind, column| MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::empty(),
        };
        assert!(handle_mouse(
            &mut front,
            at(MouseEventKind::Down(MouseButton::Left), geo.body_x + 4)
        ));
        assert!(handle_mouse(
            &mut front,
            at(MouseEventKind::Drag(MouseButton::Left), geo.body_x + 10)
        ));
        assert!(handle_mouse(
            &mut front,
            at(MouseEventKind::Up(MouseButton::Left), geo.body_x + 10)
        ));
        assert_eq!(
            front.state.toast(),
            Some("copied 3 chars"),
            "three wide glyphs copied"
        );
    }

    #[test]
    fn mouse_drag_selects_the_composer_draft_and_release_toasts() {
        let mut front = Frontend::new(session());
        front.clipboard_writer = |text, _| {
            assert_eq!(text, "hello");
            true
        };
        type_draft(&mut front, "hello world");
        let mut terminal = fixed_terminal();
        draw(&mut terminal, &mut front).expect("frame draws");
        let geo = front.state.pointer_geometry();
        let row = geo.composer_y + 1;
        let at = |kind, column| MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::empty(),
        };
        assert!(handle_mouse(
            &mut front,
            at(MouseEventKind::Down(MouseButton::Left), geo.composer_x + 1)
        ));
        assert!(handle_mouse(
            &mut front,
            at(MouseEventKind::Drag(MouseButton::Left), geo.composer_x + 6)
        ));
        assert!(handle_mouse(
            &mut front,
            at(MouseEventKind::Up(MouseButton::Left), geo.composer_x + 6)
        ));
        assert_eq!(
            front.state.toast(),
            Some("copied 5 chars"),
            "the draft substring is copied"
        );
        assert!(
            !transcript(&front).contains("copied"),
            "the transcript stays clean"
        );
        // A bare click copies nothing and reports nothing.
        let before = transcript(&front).len();
        assert!(handle_mouse(
            &mut front,
            at(MouseEventKind::Down(MouseButton::Left), geo.composer_x + 1)
        ));
        assert!(!handle_mouse(
            &mut front,
            at(MouseEventKind::Up(MouseButton::Left), geo.composer_x + 1)
        ));
        assert_eq!(transcript(&front).len(), before, "bare clicks stay silent");
    }

    #[test]
    fn mouse_wheel_scrolls_the_viewport_without_moving_focus() {
        let mut front = Frontend::new(session());
        for index in 0..30 {
            front.state.record_submitted(&format!("entry {index}"));
        }
        front.state.set_viewport(40, 8);
        front.focus = Focus::Composer;
        let wheel = |kind| MouseEvent {
            kind,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::empty(),
        };
        assert!(handle_mouse(&mut front, wheel(MouseEventKind::ScrollUp)));
        assert!(front.state.scrollback() > 0, "wheel up scrolls history");
        assert_eq!(front.focus, Focus::Composer, "the wheel never steals focus");
        assert!(handle_mouse(&mut front, wheel(MouseEventKind::ScrollDown)));
        assert_eq!(
            front.state.scrollback(),
            0,
            "wheel down returns to the tail"
        );
        assert!(!handle_mouse(&mut front, wheel(MouseEventKind::Moved)));
    }

    #[tokio::test]
    async fn parked_approval_shortcut_focuses_without_deciding() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        for key in ['a', 'd'] {
            let mut front = awaiting_approval(&run_id("run-parked-approval"), "c1-0");
            front.focus = Focus::Viewport;
            assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char(key))).await);
            assert_eq!(front.focus, Focus::ApprovalCard);
            assert_eq!(front.request_counter, 0, "focus must never approve or deny");
            assert!(front.live_approval.is_some());
            assert!(transcript(&front).contains("press a or d again"));
        }
    }

    #[tokio::test]
    async fn allow_once_stays_locked_until_the_detail_is_measured() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let run = run_id("run-locked");
        let mut front = awaiting_approval(&run, "c1-0");
        front.focus = Focus::ApprovalCard;
        assert!(
            !front.state.approval_decision_allowed(),
            "no frame has measured the card yet"
        );

        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('a'))).await);
        assert!(
            transcript(&front).contains("allow-once locked"),
            "the locked path names the inspection key"
        );
        assert_eq!(front.request_counter, 0, "a locked key issues no command");
        assert!(front.live_approval.is_some(), "the approval still awaits");

        front.state.set_approval_geometry(ApprovalGeometry {
            inner_width: 40,
            inner_rows: 6,
            detail_rows: 6,
            clipped: false,
        });
        assert!(front.state.approval_decision_allowed());
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('a'))).await);
        assert_eq!(front.request_counter, 1);
        assert!(
            transcript(&front).contains("decision reply"),
            "the runtime reply is surfaced"
        );
        assert!(front.live_approval.is_none(), "the decision is spent");
        assert!(front.state.pending_approval().is_none());
        assert_eq!(
            front.focus,
            Focus::Composer,
            "the spent card hands the keyboard back to the composer"
        );
    }

    #[tokio::test]
    async fn session_directory_key_requires_full_detail_and_a_published_directory() {
        let (runtime, _streams) = build_runtime().unwrap();
        let mut front = awaiting_approval(&run_id("run-directory-key"), "c1-0");
        front.focus = Focus::ApprovalCard;
        handle_key(&mut front, &runtime, press(KeyCode::Char('s'))).await;
        assert_eq!(front.request_counter, 0);
        assert!(front.live_approval.is_some());
        front.state.set_approval_geometry(ApprovalGeometry {
            inner_width: 80,
            inner_rows: 10,
            detail_rows: 6,
            clipped: false,
        });
        handle_key(&mut front, &runtime, press(KeyCode::Char('s'))).await;
        assert_eq!(front.request_counter, 0);
        assert!(
            front.live_approval.is_some(),
            "strict approval offers no directory grant"
        );
        front.live_approval.as_mut().unwrap().1.session_directory = Some("/etc".to_owned());
        handle_key(&mut front, &runtime, press(KeyCode::Char('s'))).await;
        assert_eq!(front.request_counter, 1);
        assert!(transcript(&front).contains("decision reply"));
    }

    #[tokio::test]
    async fn deny_needs_no_measurement_and_allow_once_without_a_notice_is_refused() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let run = run_id("run-deny");

        let mut undecided = Frontend::new(session());
        undecided.focus = Focus::ApprovalCard;
        assert!(!handle_key(&mut undecided, &runtime, press(KeyCode::Char('a'))).await);
        assert!(
            transcript(&undecided).contains("no live approval to decide"),
            "an absent live approval is refused, never invented"
        );
        assert_eq!(undecided.request_counter, 0);

        let mut front = awaiting_approval(&run, "c1-0");
        front.focus = Focus::ApprovalCard;
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('d'))).await);
        assert_eq!(front.request_counter, 1);
        assert!(transcript(&front).contains("decision reply"));
        assert!(front.live_approval.is_none());
        assert!(front.state.pending_approval().is_none());
        assert_eq!(
            front.focus,
            Focus::Composer,
            "the spent card hands the keyboard back to the composer"
        );
    }

    #[test]
    fn approval_arrival_takes_focus_without_tab() {
        let run = run_id("run-autofocus");
        let mut front = Frontend::new(session());
        front.merger.adopt(&run);
        assert_eq!(front.focus, Focus::Composer);
        assert!(!front.apply_events(vec![started(&run, 0)]));
        assert_eq!(
            front.focus,
            Focus::Composer,
            "plain output never steals focus"
        );
        assert!(!front.apply_events(vec![approval(&run, 1, "c1-0")]));
        assert_eq!(
            front.focus,
            Focus::ApprovalCard,
            "a newly arrived approval takes focus so its keys work at once"
        );
        // The user deliberately moves away; later traffic must not yank
        // focus back to a card they already know about.
        front.focus = Focus::Viewport;
        assert!(!front.apply_events(vec![text(&run, 2, "later")]));
        assert_eq!(front.focus, Focus::Viewport);
        // A terminal outcome returns focus for the next task.
        assert!(front.apply_events(vec![finished(&run, 3)]));
        assert_eq!(front.focus, Focus::Composer);
    }

    #[tokio::test]
    async fn ctrl_c_clears_the_draft_before_cancelling_or_quitting() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        front.state.composer_type('h');
        front.state.composer_type('i');

        // First press clears the draft: no quit, no runtime command.
        assert!(!handle_key(&mut front, &runtime, ctrl('c')).await);
        assert_eq!(front.state.composer(), "");
        assert_eq!(front.request_counter, 0, "clearing issues no command");

        // Second press, with an empty draft and nothing live, quits.
        assert!(!front.state.can_cancel());
        assert!(handle_key(&mut front, &runtime, ctrl('c')).await);

        // While streaming, a draft is still cleared first; the run survives
        // until the next press cancels it.
        let run = run_id("run-cancel-after-clear");
        let mut live = Frontend::new(session());
        live.merger.adopt(&run);
        live.apply_events(vec![started(&run, 0)]);
        live.state.composer_type('x');
        assert!(!handle_key(&mut live, &runtime, ctrl('c')).await);
        assert_eq!(live.state.composer(), "");
        assert_eq!(live.request_counter, 0, "clearing does not cancel");
        assert!(!handle_key(&mut live, &runtime, ctrl('c')).await);
        assert_eq!(live.request_counter, 1, "the second press cancels");
    }

    #[tokio::test]
    async fn ctrl_c_cancels_the_live_run_through_the_runtime() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let run = run_id("run-cancel-topup");
        let mut front = Frontend::new(session());
        front.merger.adopt(&run);
        front.apply_events(vec![started(&run, 0)]);
        assert!(front.state.can_cancel(), "output is streaming");

        assert!(!handle_key(&mut front, &runtime, ctrl('c')).await);
        assert_eq!(front.request_counter, 1);
        assert!(
            transcript(&front).contains("cancel reply"),
            "the cancel reply is surfaced"
        );
    }

    #[test]
    fn a_state_rejection_is_counted_and_surfaced_once() {
        let mut front = Frontend::new(session());
        let stale = run_id("run-unowned");
        front.merger.adopt(&stale);
        // The merger admits the event for the adopted run, but presentation
        // state owns no run, so it rejects the very same event.
        assert!(!front.apply_events(vec![text(&stale, 0, "unowned")]));
        assert_eq!(front.state_rejected, 1);
        assert_eq!(front.state.last_seq(), None, "no state was mutated");

        front.report_merger();
        let first = transcript(&front);
        assert!(
            first.contains("1 event(s) rejected by presentation state"),
            "the rejection is surfaced explicitly"
        );
        front.report_merger();
        assert_eq!(
            transcript(&front)
                .matches("rejected by presentation state")
                .count(),
            1,
            "the count is reported once, not on every tick"
        );
        assert!(front.state_rejected_reported);
    }

    #[tokio::test]
    async fn closed_control_waits_for_delayed_data_terminal() {
        let (data_tx, mut data_rx) = mpsc::channel::<RunEvent>(1);
        let (control_tx, mut control_rx) = mpsc::channel::<RunEvent>(1);
        drop(control_tx);
        // Keep presentation ticks out of this channel-closure assertion.
        let mut interval = tokio::time::interval_at(
            tokio::time::Instant::now() + Duration::from_secs(3600),
            TICK,
        );

        let run = run_id("delayed-data-terminal");
        let mut pending = Box::pin(next_loop_step(&mut interval, &mut data_rx, &mut control_rx));
        let is_pending = std::future::poll_fn(|cx| {
            std::task::Poll::Ready(std::future::Future::poll(pending.as_mut(), cx).is_pending())
        })
        .await;
        assert!(
            is_pending,
            "closed control alone must not complete the wait"
        );
        drop(pending);
        data_tx
            .send(finished(&run, 0))
            .await
            .expect("receiver open");
        assert!(matches!(
            next_loop_step(&mut interval, &mut data_rx, &mut control_rx).await,
            LoopStep::Event(_)
        ));
    }

    #[tokio::test]
    async fn absorb_drains_the_control_channel_behind_a_buffered_outcome() {
        let run = run_id("run-drain-control");
        let (data_tx, data_rx) = mpsc::channel(8);
        let (control_tx, control_rx) = mpsc::channel(8);
        let mut streams = EventStreams {
            data: data_rx,
            control: control_rx,
        };
        let mut front = Frontend::new(session());
        front.merger.adopt(&run);
        data_tx.try_send(started(&run, 0)).expect("capacity");
        control_tx
            .try_send(text(&run, 1, "alpha"))
            .expect("capacity");

        // The outcome is observed while both channels still hold earlier
        // traffic, so the control side must be drained too.
        assert!(absorb(&mut front, finished(&run, 2), &mut streams));
        assert!(front.merger.is_finalized());
        assert!(!front.merger.has_pending());
        assert_eq!(front.merger.gaps(), 0, "every sequence arrived");
        assert_eq!(front.state.last_seq(), Some(2));

        let transcript = transcript(&front);
        let at = |needle: &str| {
            transcript
                .find(needle)
                .unwrap_or_else(|| panic!("{needle} is presented"))
        };
        assert!(at("alpha") < at("finished: Completed"));
    }

    #[tokio::test]
    async fn reconcile_absorbs_a_queued_event_then_times_out_on_open_channel() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let (run, mut front) = adopted_orphan();
        let (data_tx, data_rx) = mpsc::channel(4);
        let (control_tx, control_rx) = mpsc::channel(4);
        let mut streams = EventStreams {
            data: data_rx,
            control: control_rx,
        };
        data_tx.try_send(text(&run, 0, "queued")).expect("capacity");
        drop(data_tx);
        let _control_still_open = control_tx;

        assert!(
            reconcile_after_stop(&runtime, &mut streams, &mut front, "quit").await,
            "no terminal outcome arrives, so unresolved work is reported"
        );
        assert!(!front.merger.is_finalized());
        let transcript = transcript(&front);
        assert!(
            transcript.contains("quit: cancel reply"),
            "the attempted cancellation is recorded"
        );
    }

    #[tokio::test]
    async fn reconcile_waits_for_terminal_after_either_channel_closes() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        for close_data in [true, false] {
            let (run, mut front) = adopted_orphan();
            let (data_tx, data_rx) = mpsc::channel(4);
            let (control_tx, control_rx) = mpsc::channel(4);
            let mut streams = EventStreams {
                data: data_rx,
                control: control_rx,
            };
            let sender = if close_data {
                drop(data_tx);
                control_tx
            } else {
                drop(control_tx);
                data_tx
            };
            let send = tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(10)).await;
                sender.send(finished(&run, 0)).await.expect("receiver open");
            });
            assert!(
                !tokio::time::timeout(
                    Duration::from_secs(2),
                    reconcile_after_stop(&runtime, &mut streams, &mut front, "quit")
                )
                .await
                .expect("bounded wait")
            );
            send.await.expect("sender task");
            assert!(front.merger.is_finalized());
        }
    }

    #[tokio::test]
    async fn interactive_loop_ends_at_once_when_both_channels_close() {
        let (runtime, _) = build_runtime().expect("demo wiring is valid");
        let run = run_id("run-loop-closed");
        let mut front = Frontend::new(session());
        front.merger.adopt(&run);
        let mut sessions = registry_with("s1", front, runtime, closed_streams());
        let mut gate = RefreshGate::m0_test();
        let mut interval = interval();
        let mut terminal = fixed_terminal();

        let error = interactive_loop(&mut sessions, &mut gate, &mut terminal, &mut interval)
            .await
            .expect_err("a missing terminal outcome must not be reported as success");
        assert!(error.to_string().contains("completeness is unknown"));
        let front = &sessions.active().front;
        assert_eq!(front.merger.active_run(), Some(&run));
        assert_eq!(front.state.last_seq(), None, "no event was applied");
    }

    #[tokio::test]
    async fn interactive_loop_shows_a_pending_workspace_added_notice_once() {
        let (runtime, _) = build_runtime().expect("demo wiring is valid");
        let run = run_id("run-loop-onboarded");
        let mut front = Frontend::new(session());
        front.merger.adopt(&run);
        let mut sessions = registry_with("s1", front, runtime, closed_streams());
        sessions.workspace_added.store(true, Ordering::Relaxed);
        let mut gate = RefreshGate::m0_test();
        let mut interval = interval();
        let mut terminal = fixed_terminal();

        let _ = interactive_loop(&mut sessions, &mut gate, &mut terminal, &mut interval).await;

        let transcript = transcript(&sessions.active().front);
        assert_eq!(
            transcript
                .matches(crate::session_source::TUI_WORKSPACE_ADDED_NOTICE)
                .count(),
            1,
            "the confirmation is presented once and drained: {transcript}"
        );
        assert!(!sessions.workspace_added.load(Ordering::Relaxed));
    }

    #[tokio::test]
    async fn interactive_loop_applies_terminal_and_ends_only_on_close() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let run = run_id("run-loop-event");
        let mut front = Frontend::new(session());
        front.merger.adopt(&run);
        let (data_tx, data_rx) = mpsc::channel::<RunEvent>(4);
        let (control_tx, control_rx) = mpsc::channel::<RunEvent>(4);
        data_tx.try_send(started(&run, 0)).expect("capacity");
        data_tx.try_send(finished(&run, 1)).expect("capacity");
        // Both senders are dropped up front: whatever the channel race
        // yields (event first or close first), the close path drains the
        // queued events before exiting, so both are always applied.
        drop(data_tx);
        drop(control_tx);
        let mut sessions = registry_with(
            "s1",
            front,
            runtime,
            EventStreams {
                data: data_rx,
                control: control_rx,
            },
        );
        let mut gate = RefreshGate::m0_test();
        let mut interval = interval();
        let mut terminal = fixed_terminal();

        // The terminal outcome is applied and presented, but the loop no
        // longer ends on it: only the channel close ends the loop.
        interactive_loop(&mut sessions, &mut gate, &mut terminal, &mut interval)
            .await
            .expect("the loop ends on close after applying the terminal outcome");
        let front = &sessions.active().front;
        assert_eq!(front.state.last_seq(), Some(1), "both events were applied");
        assert!(front.state.is_finished(), "the outcome was presented");
        assert!(
            transcript(front).contains(&format!("run {} started", run.as_str())),
            "the applied event is presented"
        );
    }

    #[test]
    fn second_accepted_submit_adopts_a_new_run_after_terminal() {
        let first = run_id("run-first");
        let second = run_id("run-second");
        let mut front = Frontend::new(session());
        let accept = |front: &mut Frontend, run: &RunId| {
            let reply = CommandResponse::new(
                front.next_request(),
                CommandReply::Accepted,
                Some(run.clone()),
            );
            assert!(front.adopt_accepted(&reply), "accepted submits adopt");
        };
        // Drive events through the merger exactly like the loop does, so
        // finalization, sequencing, and focus behave identically.
        let apply = |front: &mut Frontend, events: Vec<RunEvent>| {
            for event in events {
                let pushed = front.merger.push(event);
                front.apply_events(pushed);
            }
        };
        accept(&mut front, &first);
        apply(&mut front, vec![started(&first, 0), finished(&first, 1)]);
        assert!(front.merger.is_finalized(), "the first run finalized");
        assert_eq!(
            front.focus,
            Focus::Composer,
            "focus returns for the next task"
        );
        accept(&mut front, &second);
        assert!(
            !front.merger.is_finalized(),
            "the second accepted run reopens the merger"
        );
        apply(&mut front, vec![started(&second, 0), finished(&second, 1)]);
        assert_eq!(front.state.last_seq(), Some(1), "per-run sequences restart");
        assert!(
            front.state.is_finished(),
            "the second outcome was presented"
        );
    }

    #[test]
    fn follow_up_events_wait_for_accepted_adoption_and_stale_runs_are_rejected() {
        let first = run_id("run-first-follow-up");
        let second = run_id("run-second-follow-up");
        let mut front = Frontend::new(session());
        let apply = |front: &mut Frontend, events: Vec<RunEvent>| {
            for event in events {
                let pushed = front.merger.push(event);
                front.apply_events(pushed);
            }
        };
        let accepted = |front: &mut Frontend, run: &RunId| {
            let reply = CommandResponse::new(
                front.next_request(),
                CommandReply::Accepted,
                Some(run.clone()),
            );
            assert!(settle_submit(front, "turn", &reply, false));
        };
        accepted(&mut front, &first);
        apply(&mut front, vec![started(&first, 0), finished(&first, 1)]);
        assert!(front.merger.is_finalized());

        // A follow-up turn's events cannot merge before its accepted reply.
        assert!(front.merger.push(started(&second, 0)).is_empty());
        assert!(front.merger.is_finalized());
        assert_eq!(front.merger.active_run(), Some(&first));
        assert_eq!(front.state.last_seq(), Some(1));
        let rejected = front.merger.rejected();

        // Busy and rejected replies adopt nothing, so the events stay rejected.
        for reply in [CommandReply::Busy, CommandReply::Rejected] {
            let response = CommandResponse::new(front.next_request(), reply, Some(second.clone()));
            assert!(!settle_submit(&mut front, "turn", &response, false));
            assert_eq!(front.merger.active_run(), Some(&first));
            assert!(front.merger.push(started(&second, 0)).is_empty());
        }
        assert_eq!(front.merger.rejected(), rejected + 2);

        // Only the accepted reply adopts the new run; buffered events then merge.
        accepted(&mut front, &second);
        assert_eq!(front.merger.active_run(), Some(&second));
        assert!(!front.merger.is_finalized());
        apply(&mut front, vec![started(&second, 0), finished(&second, 1)]);
        assert!(front.merger.is_finalized());
        assert_eq!(front.state.last_seq(), Some(1));

        // The previous run is stale and cannot merge into the new turn.
        assert!(front.merger.push(text(&first, 2, "stale")).is_empty());
        assert_eq!(front.merger.rejected(), rejected + 3);
    }

    #[tokio::test]
    async fn rejected_steer_preserves_draft_and_adopts_nothing() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let run = run_id("run-active-duplicate");
        let mut front = Frontend::new(session());
        front.merger.adopt(&run);
        front.apply_events(vec![started(&run, 0)]);
        front.state.composer_type('h');
        front.state.composer_type('i');
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert_eq!(front.state.composer(), "hi");
        assert_eq!(front.request_counter, 1, "one steer attempt");
        assert_eq!(front.state.queued_prompts, 0);
        assert_eq!(front.merger.active_run(), Some(&run));
        assert_eq!(user_line_count(&front), 0);
        assert!(
            transcript(&front).contains("the run no longer accepts steering"),
            "the stale target is reported without submitting another run"
        );
    }

    /// Applies queued events until the run finalizes or an approval awaits.
    async fn drain_until_settled(
        front: &mut Frontend,
        streams: &mut EventStreams,
        interval: &mut tokio::time::Interval,
    ) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !front.merger.is_finalized()
            && front.live_approval.is_none()
            && Instant::now() < deadline
        {
            match next_loop_step(interval, &mut streams.data, &mut streams.control).await {
                LoopStep::Closed => break,
                LoopStep::Event(event) => {
                    let pushed = front.merger.push(*event);
                    front.apply_events(pushed);
                }
                LoopStep::Tick => {}
            }
        }
    }

    #[tokio::test]
    async fn two_demo_runs_each_replay_the_script_and_complete() {
        let (runtime, mut streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        let mut interval = interval();
        let mut first_run = None;
        for task in [DEMO_INPUT, "second demo task"] {
            let submit = submit_command(
                front.next_request(),
                front.session.clone(),
                task,
                DEMO_PROFILE,
                false,
            )
            .expect("valid submit builds");
            let reply = runtime.handle(submit).await;
            assert_eq!(
                reply.reply(),
                CommandReply::Accepted,
                "each demo task is accepted, even after a previous run"
            );
            assert!(settle_submit(&mut front, task, &reply, false));
            drain_until_settled(&mut front, &mut streams, &mut interval).await;
            let (run, notice) = front
                .live_approval
                .clone()
                .expect("the scripted mutation awaits a grant");
            if let Some(first) = &first_run {
                assert_ne!(&run, first, "the second task mints a fresh run identity");
            }
            first_run = Some(run.clone());
            let command = approve_notice_command(front.next_request(), &run, &notice);
            let decision = runtime.handle(command).await;
            assert_eq!(decision.reply(), CommandReply::Accepted);
            front.state.resolve_approval();
            front.live_approval = None;
            drain_until_settled(&mut front, &mut streams, &mut interval).await;
            assert!(front.merger.is_finalized(), "the run finalized");
            assert!(
                transcript(&front).contains("finished: Completed"),
                "the granted demo run completes instead of exhausting its script"
            );
        }
    }

    #[test]
    fn draw_renders_a_frame_without_querying_a_terminal_size() {
        let run = run_id("run-draw");
        let mut front = Frontend::new(session());
        front.merger.adopt(&run);
        front.apply_events(vec![
            started(&run, 0),
            text(&run, 1, "hello"),
            finished(&run, 2),
        ]);
        front.focus = Focus::Viewport;
        let mut terminal = fixed_terminal();

        draw(&mut terminal, &mut front).expect("the frame renders");
        assert!(front.state.is_finished());
    }

    #[tokio::test]
    async fn command_suggestions_complete_but_wait_for_enter() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let (_run, mut front) = frontend_with(configured(2, &[], &[]));
        front.focus = Focus::Viewport;
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char(':'))).await);
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('m'))).await);
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('o'))).await);
        assert!(
            front
                .state
                .completions()
                .iter()
                .any(|item| item.insert == "model")
        );
        assert!(!front.state.overlay_open(), "typing only shows suggestions");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert_eq!(front.state.command_line(), Some("model"));
        assert!(!front.state.overlay_open(), "first Enter only completes");
        assert_eq!(front.focus, Focus::Viewport);
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert!(front.state.overlay_open(), "second Enter executes :m");
    }

    #[tokio::test]
    async fn session_new_executes_and_dismisses_command_completion_surface() {
        let mut sessions = registry();
        sessions.active_mut().front.focus = Focus::Viewport;
        for key in ":session new"
            .chars()
            .map(KeyCode::Char)
            .chain([KeyCode::Enter])
        {
            let slot = sessions.active_mut();
            assert!(!handle_key(&mut slot.front, &slot.backend, press(key)).await);
        }
        let commands = sessions.active_mut().front.take_session_cmds();
        assert_eq!(commands, vec![SessionArgs::New]);
        for command in &commands {
            execute_session_command(&mut sessions, command).await;
        }

        let active = sessions.active();
        assert_eq!(sessions.active, 1);
        assert_eq!(active.front.state.session_label(), Some("s2"));
        assert!(active.front.state.command_line().is_none());
        assert!(active.front.state.completions().is_empty());
        assert!(transcript(&active.front).contains("new conversation · s2"));
    }

    #[tokio::test]
    async fn escape_closes_suggestions_without_changing_focus_or_input() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        front.focus = Focus::Viewport;
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char(':'))).await);
        assert!(!front.state.completions().is_empty());
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);
        assert!(front.state.completions().is_empty());
        assert!(front.state.colon_pending());
        assert_eq!(front.focus, Focus::Viewport);
    }

    #[tokio::test]
    async fn help_command_opens_modal_and_escape_closes_it_without_transcript_text() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        front.focus = Focus::Viewport;
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char(':'))).await);
        for ch in "help".chars() {
            assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char(ch))).await);
        }
        let transcript_before = front.state.transcript().len();
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Enter)).await);
        assert!(front.state.help_open());
        assert_eq!(front.state.transcript().len(), transcript_before);

        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('j'))).await);
        assert!(
            front.state.help_open(),
            "modal navigation stays in the dialog"
        );
        assert_eq!(front.state.composer(), "", "keys cannot reach the composer");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Esc)).await);
        assert!(!front.state.overlay_open());
        assert_eq!(front.focus, Focus::Viewport);
    }

    #[test]
    fn file_suggestions_are_relative_bounded_and_do_not_read_files() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("nxa-tui-paths-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(root.join("src")).expect("create fixture directory");
        std::fs::write(root.join("src/main.rs"), "secret file contents")
            .expect("create fixture file");
        std::fs::create_dir_all(root.join("target/generated"))
            .expect("create excluded generated directory");

        let matches = find_project_paths(&root, "src/mai");
        assert_eq!(matches, vec!["src/main.rs"]);
        assert!(find_project_paths(&root, "target/").is_empty());
        let mut state = AppState::new();
        state.composer_type('@');
        state.set_project_dir(root.to_string_lossy().into_owned());
        let (start, end, query) = state.composer_at_token().expect("@ token recognized");
        assert_eq!(query, "");
        state.complete_composer_token(start, end, &matches[0]);
        assert_eq!(state.composer(), "@src/main.rs");
        assert!(!state.composer().contains("secret file contents"));

        std::fs::remove_dir_all(root).expect("remove owned fixture tree");
    }

    #[tokio::test]
    async fn vim_viewport_jumps_and_half_page_keys_are_scoped_to_viewport() {
        let (runtime, _streams) = build_runtime().expect("demo wiring is valid");
        let mut front = Frontend::new(session());
        for index in 0..40 {
            front
                .state
                .record_submitted(&format!("history entry {index}"));
        }
        let mut terminal = fixed_terminal();
        front.focus = Focus::Viewport;
        draw(&mut terminal, &mut front).expect("render establishes viewport geometry");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('g'))).await);
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('g'))).await);
        assert!(front.state.scrollback() > 0, "gg jumps to the history top");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('G'))).await);
        assert_eq!(front.state.scrollback(), 0, "G returns to the live tail");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('H'))).await);
        let top = front.state.scrollback();
        assert!(top > 0, "H jumps to the top");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('M'))).await);
        assert!(front.state.scrollback() < top, "M jumps to the middle");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('L'))).await);
        assert_eq!(front.state.scrollback(), 0, "L jumps to the bottom");
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('g'))).await);
        assert!(!handle_key(&mut front, &runtime, press(KeyCode::Char('g'))).await);
        assert!(!handle_key(&mut front, &runtime, ctrl('d')).await);
        assert!(front.state.scrollback() > 0, "Ctrl+D scrolls half a page");
        assert_eq!(front.request_counter, 0, "navigation never submits work");
    }
}

#[cfg(all(test, feature = "in-process"))]
mod cov_live_wiring {
    //! Coverage for the demo-or-live wiring: startup argument parsing,
    //! per-run provider resolution with an injected credential lookup, and
    //! real-reads root validation. No test touches the process environment
    //! or the network: credentials arrive through explicit closures and the
    //! live adapter is only ever constructed (endpoint parsing), never run.

    use super::*;

    fn test_directory(purpose: &str) -> std::path::PathBuf {
        let nonce = SESSION_NONCE.fetch_add(1, Ordering::Relaxed);
        let directory =
            std::env::temp_dir().join(format!("nxa-tui-{purpose}-{}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("temporary directory created");
        directory
    }

    /// Builds the full argv vector a process would receive.
    fn argv(args: &[&str]) -> Vec<String> {
        std::iter::once("nxa-tui")
            .chain(args.iter().copied())
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn startup_tool_network_is_explicit_and_rejects_invalid_or_duplicate_flags() {
        for (flags, expected) in [
            (vec![], None),
            (vec!["--network", "enabled"], Some(true)),
            (vec!["--network", "disabled", "--strict-tools"], Some(false)),
        ] {
            let StartupAction::Run(args) = parse_startup_args(&argv(&flags)) else {
                panic!("valid network flag");
            };
            assert_eq!(args.network_access, expected);
        }
        for flags in [
            vec!["--network"],
            vec!["--network", "true"],
            vec!["--network", "disabled", "--network", "enabled"],
        ] {
            assert!(matches!(
                parse_startup_args(&argv(&flags)),
                StartupAction::Usage
            ));
        }
    }

    /// Unwraps the `Run` variant, asserting the branch was taken.
    fn tools_root(args: &[&str]) -> Option<std::path::PathBuf> {
        match parse_startup_args(&argv(args)) {
            StartupAction::Run(parsed) => parsed.tools_root,
            StartupAction::Help | StartupAction::Usage => {
                panic!("expected a run action for {args:?}")
            }
        }
    }

    /// Asserts the parser rejects the flags with usage.
    fn usage(args: &[&str]) {
        assert!(
            matches!(parse_startup_args(&argv(args)), StartupAction::Usage),
            "expected usage for {args:?}"
        );
    }

    #[test]
    fn help_flag_has_a_successful_help_action() {
        for args in [&["--help"][..], &["-h"][..]] {
            assert!(matches!(
                parse_startup_args(&argv(args)),
                StartupAction::Help
            ));
        }
        usage(&["--unknown"]);
    }

    #[test]
    fn no_arguments_yield_no_explicit_jail() {
        assert_eq!(tools_root(&[]), None);
    }

    #[test]
    fn container_selection_is_explicit_and_requires_a_workspace_and_images() {
        let incomplete = match parse_startup_args(&argv(&["--execution", "container"])) {
            StartupAction::Run(parsed) => parsed,
            StartupAction::Help | StartupAction::Usage => {
                panic!("syntactically valid flags should parse")
            }
        };
        assert!(validate_execution_args(&incomplete, true, cfg!(feature = "container")).is_err());
        let incomplete_images = match parse_startup_args(&argv(&[
            "--execution",
            "container",
            "--tools-root",
            "/workspace",
            "--gateway-image",
            "gateway@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ])) {
            StartupAction::Run(parsed) => parsed,
            StartupAction::Help | StartupAction::Usage => {
                panic!("syntactically valid flags should parse")
            }
        };
        assert!(
            validate_execution_args(&incomplete_images, true, cfg!(feature = "container")).is_err()
        );
        match parse_startup_args(&argv(&[
            "--execution",
            "container",
            "--tools-root",
            "/workspace",
            "--gateway-image",
            "gateway@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "--container-image",
            "worker@sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        ])) {
            StartupAction::Run(parsed) => {
                assert_eq!(parsed.execution, ExecutionMode::Container);
                assert!(validate_execution_args(&parsed, true, true).is_ok());
            }
            StartupAction::Help | StartupAction::Usage => {
                panic!("complete container options should parse")
            }
        }
        let current_directory_default = match parse_startup_args(&argv(&[
            "--execution",
            "container",
            "--gateway-image",
            "gateway@sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "--container-image",
            "worker@sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        ])) {
            StartupAction::Run(parsed) => parsed,
            StartupAction::Help | StartupAction::Usage => {
                panic!("container images should parse without a root flag")
            }
        };
        assert!(validate_execution_args(&current_directory_default, true, true).is_ok());
    }

    #[test]
    fn run_alias_selects_container_and_mode_flags_remain_single_use() {
        let parsed = match parse_startup_args(&argv(&["--run", "container"])) {
            StartupAction::Run(parsed) => parsed,
            StartupAction::Help | StartupAction::Usage => panic!("alias should parse"),
        };
        assert_eq!(parsed.execution, ExecutionMode::Container);
        usage(&["--run", "container", "--execution", "container"]);
        usage(&["--execution", "local", "--run", "container"]);
        usage(&["--run", "container", "--run", "local"]);
    }

    #[test]
    fn local_startup_ignores_saved_images_but_rejects_explicit_image_flags() {
        let mut config = UserConfig::default_config();
        config
            .set_container_images(Some("gateway:saved".into()), Some("workload:saved".into()))
            .expect("valid saved images");
        let args = match parse_startup_args(&argv(&[])) {
            StartupAction::Run(args) => args,
            StartupAction::Help | StartupAction::Usage => panic!("default startup parses"),
        };
        let (gateway, workload) = merge_startup_images(&args, &config);
        assert_eq!((gateway, workload), (None, None));
        let mut args = args;
        args.gateway_image = Some("gateway:explicit".into());
        assert!(validate_execution_args(&args, true, cfg!(feature = "container")).is_err());
    }

    #[test]
    fn container_startup_merges_cli_and_saved_images() {
        let mut config = UserConfig::default_config();
        config
            .set_container_images(Some("gateway:saved".into()), Some("workload:saved".into()))
            .expect("valid saved images");
        let mut args = match parse_startup_args(&argv(&["--execution", "container"])) {
            StartupAction::Run(args) => args,
            StartupAction::Help | StartupAction::Usage => {
                panic!("container startup parses")
            }
        };
        args.gateway_image = Some("gateway:cli".into());
        assert_eq!(
            merge_startup_images(&args, &config),
            (Some("gateway:cli".into()), Some("workload:saved".into()))
        );
    }

    #[test]
    fn tools_root_defaults_to_the_working_directory() {
        let explicit = std::path::PathBuf::from("/srv/root");
        assert_eq!(
            resolve_tools_root(Some(explicit.clone())),
            Some(explicit),
            "an explicit flag always wins"
        );
        assert_eq!(
            resolve_tools_root(None),
            std::env::current_dir().ok(),
            "absent, the jail is the working directory"
        );
    }

    #[test]
    fn removed_demo_flag_is_rejected() {
        usage(&["--demo"]);
    }

    #[test]
    fn tools_root_names_the_jail_explicitly() {
        assert_eq!(
            tools_root(&["--tools-root", "/srv/root"]),
            Some(std::path::PathBuf::from("/srv/root"))
        );
    }

    #[test]
    fn unknown_or_incomplete_flags_are_usage_never_silent_defaults() {
        assert!(matches!(
            parse_startup_args(&argv(&["--help"])),
            StartupAction::Help
        ));
        assert!(matches!(
            parse_startup_args(&argv(&["-h"])),
            StartupAction::Help
        ));
        usage(&["--tools-root"]);
        usage(&["--tools-root", ""]);
        usage(&["--tools"]);
        usage(&["--bogus"]);
        usage(&["typed-text-is-not-a-flag"]);
    }

    /// A configured selection like the `configured` helper's, with the
    /// credential lookup injected so no environment is touched.
    fn selection_with(active_model: Option<&str>) -> LiveSelection {
        let mut config = UserConfig::default_config();
        let profile = nxa_config::ProviderProfile::new(
            "demo-provider",
            "Demo provider",
            nxa_config::AdapterKind::Direct,
            Some("https://example.invalid".to_owned()),
            nxa_config::CredentialRef::env_var("NXA_TUI_TEST_KEY")
                .expect("credential reference is valid"),
            "demo-model",
        )
        .expect("test provider profile is valid");
        config.add_provider(profile).expect("provider admits");
        let entry = nxa_config::ModelEntry::new("m0", "demo-provider", "demo-model")
            .expect("test model entry is valid");
        config.add_model(entry).expect("model admits");
        LiveSelection {
            config,
            config_path: None,
            provider_settings: Default::default(),
            active_model: active_model.map(str::to_owned),
            demo: true,
            pending_run: None,
            pending_run_id: None,
        }
    }

    #[test]
    fn context_settings_follow_the_pending_model_snapshot() {
        let mut selected = selection_with(Some("m0"));
        selected.config = UserConfig::from_json(
            r#"{
            "revision": 2,
            "providers": [{
                "id": "demo-provider", "display_name": "Demo", "adapter": "direct",
                "protocol": "chat_completions", "endpoint": "https://example.invalid",
                "credential": {"env": "NXA_TUI_TEST_KEY"}, "default_model": "demo-model"
            }],
            "models": [{"id": "m0", "provider": "demo-provider", "name": "demo-model",
                "context_window_tokens": 94208, "context_management": {"target_percent": 5}}],
            "favourites": [], "recent": []
        }"#,
        )
        .unwrap();
        let expected = selected
            .config
            .context_management_for("demo-provider", Some("m0"))
            .unwrap();
        let LiveResolve::Live(adapter) =
            resolve_live_adapter(&selected, |_, _| Ok("secret".to_owned()))
        else {
            panic!("configured adapter must resolve without network I/O");
        };
        assert_eq!(adapter.context_management(), expected);
        let mut latest = selected.clone();
        latest.active_model = None;
        latest.pending_run = Some(Box::new(selected));
        let binding = Arc::new(Mutex::new(latest));
        let provider = PerRunProvider::live(binding.clone());
        assert_eq!(provider.context_management(), expected);
        binding.lock().unwrap().pending_run = None;
        assert_eq!(
            provider.context_management(),
            nxa_core::ContextManagementSettings::default()
        );
    }

    #[test]
    fn inherited_task_thinking_reaches_live_resolution_without_changing_default_behavior() {
        let mut selected = selection_with(Some("m0"));
        assert!(matches!(
            resolve_live_adapter(&selected, |_, _| Ok("fixture".to_owned())),
            LiveResolve::Live(_)
        ));
        selected
            .config
            .set_task_reasoning_effort(Some(nxa_core::ReasoningEffort::Disabled));
        // This endpoint is deliberately not Ollama. Reject before any connection
        // instead of silently ignoring the inherited task-generation override.
        assert!(matches!(
            resolve_live_adapter(&selected, |_, _| Ok("fixture".to_owned())),
            LiveResolve::Failed(
                ErrorCategory::InvalidInput,
                "global thinking override requires a direct Ollama or official DeepSeek Chat Completions endpoint; change global thinking to Default"
            )
        ));
        let mut latest = selected.clone();
        latest.config.set_task_reasoning_effort(None);
        latest.pending_run = Some(Box::new(selected));
        let binding = Arc::new(Mutex::new(latest));
        let run = RunId::new("thinking-snapshot").unwrap();
        let snapshot = take_selection_for_run(&binding, &run);
        assert_eq!(
            snapshot.config.task_reasoning_effort(),
            Some(nxa_core::ReasoningEffort::Disabled)
        );
        assert!(matches!(
            resolve_live_adapter(&snapshot, |_, _| Ok("fixture".to_owned())),
            LiveResolve::Failed(
                ErrorCategory::InvalidInput,
                "global thinking override requires a direct Ollama or official DeepSeek Chat Completions endpoint; change global thinking to Default"
            )
        ));
        assert_eq!(binding.lock().unwrap().config.task_reasoning_effort(), None);
    }

    #[test]
    fn discovery_is_prepared_from_the_pending_model_not_the_current_selection() {
        let mut selected = selection_with(Some("m0"));
        selected.config = UserConfig::from_json(
            r#"{
            "revision": 2,
            "providers": [{
                "id": "demo-provider", "display_name": "Demo", "adapter": "direct",
                "protocol": "chat_completions", "endpoint": "http://ollama.invalid/v1",
                "credential": {"env": "NXA_TUI_TEST_KEY"}, "default_model": "demo-model"
            }],
            "models": [{"id": "m0", "provider": "demo-provider", "name": "demo-model"}],
            "favourites": [], "recent": []
        }"#,
        )
        .unwrap();
        let mut current = selected.clone();
        current.active_model = None;
        current.pending_run = Some(Box::new(selected));
        let binding = Arc::new(Mutex::new(current));
        let provider = PerRunProvider::live(binding.clone());
        let (settings, discovery) = provider.context_management_for_run();
        assert!(settings.window.is_none());
        assert!(discovery.is_some(), "pending model owns discovery");
        binding.lock().unwrap().pending_run = None;
        assert!(provider.context_management_for_run().1.is_none());
    }

    #[test]
    fn no_selection_without_demo_fails_instead_of_serving_fakes() {
        let mut selection = LiveSelection {
            config: UserConfig::default_config(),
            config_path: None,
            provider_settings: Default::default(),
            active_model: None,
            demo: false,
            pending_run: None,
            pending_run_id: None,
        };
        let resolved = resolve_live_adapter(&selection, |_, _| Ok("secret".to_owned()));
        assert!(
            matches!(resolved, LiveResolve::Failed(_, _)),
            "unconfigured dev runs fail instead of demoing"
        );
        if let LiveResolve::Failed(_, message) = resolved {
            assert!(message.contains("no model configured"));
            assert!(!message.contains("--demo"));
        }
        // The same selection with the flag serves the scripted demo.
        selection.demo = true;
        assert!(matches!(
            resolve_live_adapter(&selection, |_, _| Ok("secret".to_owned())),
            LiveResolve::Demo
        ));
    }

    #[test]
    fn no_selection_serves_the_demo_script() {
        let selection = LiveSelection {
            config: UserConfig::default_config(),
            config_path: None,
            provider_settings: Default::default(),
            active_model: None,
            demo: true,
            pending_run: None,
            pending_run_id: None,
        };
        assert!(
            matches!(
                resolve_live_adapter(&selection, |_, _| Ok("secret".to_owned())),
                LiveResolve::Demo
            ),
            "nothing selected resolves to the demo, never a network call"
        );
    }

    #[test]
    fn unknown_model_is_an_explicit_failure_not_a_fake() {
        let selection = selection_with(Some("ghost"));
        assert!(
            matches!(
                resolve_live_adapter(&selection, |_, _| Ok("secret".to_owned())),
                LiveResolve::Failed(ErrorCategory::InvalidInput, _)
            ),
            "a dangling selection must fail loudly instead of serving the demo"
        );
    }

    #[test]
    fn wiring_notice_defers_provider_validation_and_reports_real_writes() {
        let notice = wiring_notice(
            &selection_with(Some("ghost")),
            Some(std::path::Path::new("/project")),
            ExecutionMode::Local,
        );
        assert!(notice.contains("selected model (ghost); provider validated on submission"));
        assert!(!notice.contains("demo script"));
        assert!(notice.contains("real file tools + exec at /project"));
        assert!(notice.contains("approval and sandbox policy depends on permission mode"));
        assert!(!notice.contains("writes/exec require approval"));
    }

    #[test]
    fn container_wiring_notice_does_not_claim_isolation() {
        let notice = wiring_notice(
            &selection_with(None),
            Some(std::path::Path::new("/project")),
            ExecutionMode::Container,
        );
        assert!(notice.contains("UNVALIDATED container tools"));
        assert!(notice.contains("isolation is not established"));
        assert!(!notice.contains("real file tools + exec"));
    }

    #[test]
    fn execution_report_display_is_mode_accurate_and_never_infers_unknown() {
        let root = std::path::Path::new("/project");
        let strict = execution_report_policy_text(Some(ExecutionReport::Strict), Some(root));
        assert!(strict.contains("permission_mode=strict"));
        assert!(strict.contains("writes/exec require approval"));
        assert!(strict.contains("sandbox required"));
        assert!(!strict.contains("automatic project/temp"));

        let development =
            execution_report_policy_text(Some(ExecutionReport::Development), Some(root));
        assert!(development.contains("permission_mode=development"));
        assert!(development.contains("automatic project/temp"));
        assert!(development.contains("sandboxed exec"));
        assert!(development.contains("external paths require approval"));
        assert!(!development.contains("writes/exec require approval"));

        let unrestricted =
            execution_report_policy_text(Some(ExecutionReport::Unrestricted), Some(root));
        assert!(unrestricted.contains("permission_mode=unrestricted"));
        assert!(unrestricted.contains("native file access and commands"));
        assert!(unrestricted.contains("without sandbox or approvals"));
        assert!(!unrestricted.contains("sandboxed exec"));
        assert!(!unrestricted.contains("require approval"));

        let container = execution_report_policy_text(Some(ExecutionReport::Container), Some(root));
        assert!(container.contains("UNVALIDATED container tools"));
        assert!(container.contains("isolation is not established"));
        assert_eq!(
            execution_report_policy_text(Some(ExecutionReport::None), Some(root)),
            "workspace tools disabled"
        );
        let unknown = execution_report_policy_text(None, Some(root));
        assert_eq!(unknown, "execution report unavailable (unknown)");
        assert!(!unknown.contains("real file tools"));
        assert!(!unknown.contains("container tools"));
    }

    fn report_config(
        settings: nxa_config::EffectiveSettings,
        execution: ExecutionMode,
        root: Option<&str>,
        strict_tools: bool,
    ) -> SessionConfig {
        let mut config = SessionConfig::local(
            shared_user_config(UserConfig::default_config(), None),
            settings,
            None,
        );
        config.tools_root = root.map(std::path::PathBuf::from);
        config.execution = execution;
        config.strict_tools = strict_tools;
        config
    }

    #[test]
    fn effective_config_includes_resolved_execution_after_launch_validation() {
        let defaults = || {
            nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[])
                .expect("default settings load")
        };
        let doc = |config: &SessionConfig| -> serde_json::Value {
            serde_json::from_str(&effective_config_json(config)).expect("effective JSON")
        };
        assert_eq!(
            doc(&report_config(
                defaults(),
                ExecutionMode::Local,
                Some("/project"),
                false
            ))["execution"],
            serde_json::json!({"backend": "local", "permission_mode": "development"})
        );
        assert_eq!(
            doc(&report_config(
                defaults(),
                ExecutionMode::Local,
                Some("/project"),
                true
            ))["execution"],
            serde_json::json!({"backend": "local", "permission_mode": "strict"})
        );
        assert_eq!(
            doc(&report_config(
                defaults(),
                ExecutionMode::Container,
                Some("/project"),
                false
            ))["execution"],
            serde_json::json!({"backend": "container", "permission_mode": null})
        );
        assert_eq!(
            doc(&report_config(
                defaults(),
                ExecutionMode::Local,
                None,
                false
            ))["execution"],
            serde_json::json!({"backend": "none", "permission_mode": null})
        );

        let directory = test_directory("effective-permission-mode");
        let base = directory.join("base.json");
        std::fs::write(
            &base,
            r#"{"revision":1,"profiles":{"tui":{"tools":{"permission_mode":"unrestricted"}}}}"#,
        )
        .expect("settings fixture writes");
        let explicit =
            nxa_config::load_settings(nxa_config::SettingsProfile::Tui, Some(&base), &[])
                .expect("explicit settings load");
        let explicit_doc = doc(&report_config(
            explicit,
            ExecutionMode::Local,
            Some("/project"),
            false,
        ));
        assert_eq!(
            explicit_doc["execution"],
            serde_json::json!({"backend": "local", "permission_mode": "unrestricted"})
        );
        assert_eq!(explicit_doc["tools"]["permission_mode"], "unrestricted");
        std::fs::remove_dir_all(directory).expect("temporary directory removed");
    }

    #[test]
    fn paired_display_uses_reported_execution_and_marks_unknown_without_inference() {
        let defaults = || {
            nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[])
                .expect("default settings load")
        };
        let config = report_config(defaults(), ExecutionMode::Local, Some("/project"), false);
        let mut front = Frontend::with_config(
            SessionId::new("sess-display").expect("valid session"),
            config.clone(),
        );
        // Production keeps the presentation model and shared selection in
        // sync; attach_live mirrors the presentation model into the binding.
        front.active_model = Some("ghost".to_owned());
        front.execution_report = Some(ExecutionReport::Unrestricted);
        let selection =
            RunSelection::from_handle(Arc::new(Mutex::new(selection_with(Some("ghost")))));
        front.attach_live(
            selection,
            Some(std::path::Path::new("/project")),
            ExecutionMode::Local,
        );
        let text = front.state.transcript().join("\n");
        assert!(text.contains("selected model (ghost)"));
        assert!(text.contains("permission_mode=unrestricted"));
        assert!(text.contains("without sandbox or approvals"));
        assert!(!text.contains("permission_mode=development"));

        let mut unknown = Frontend::with_config(
            SessionId::new("sess-unknown").expect("valid session"),
            config,
        );
        unknown.active_model = Some("ghost".to_owned());
        unknown.execution_report = None;
        let selection =
            RunSelection::from_handle(Arc::new(Mutex::new(selection_with(Some("ghost")))));
        unknown.attach_live(
            selection,
            Some(std::path::Path::new("/project")),
            ExecutionMode::Local,
        );
        let text = unknown.state.transcript().join("\n");
        assert!(text.contains("execution report unavailable (unknown)"));
        assert!(!text.contains("real file tools + exec"));
        assert!(!text.contains("container tools"));
        assert!(!text.contains("tool network"));
    }

    #[test]
    fn live_wrapper_delivers_text_before_the_http_turn_finishes() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("mock binds");
        let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
        let (observed, wait_observed) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("mock accepts");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut head = Vec::new();
            let mut byte = [0];
            while !head.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                head.push(byte[0]);
            }
            let head = String::from_utf8(head).unwrap();
            let length: usize = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            stream.read_exact(&mut vec![0; length]).unwrap();
            stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\ndata: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"early\"},\"finish_reason\":null}]}\n\n").unwrap();
            // Do not finish the response until the wrapper's caller has
            // observed the prefix. A batch-only wrapper cannot satisfy this.
            wait_observed
                .recv_timeout(Duration::from_secs(5))
                .expect("early sink delivery");
            stream.write_all(b"data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n").unwrap();
        });
        let request = ModelRequest::new(
            RunId::new("run-stream").unwrap(),
            nxa_core::TurnId::new("turn-stream").unwrap(),
            "test-profile",
            Vec::new(),
            None,
            4096,
        )
        .unwrap();
        let wrapper = PerRunProvider::new();
        {
            let mut current = wrapper.current.lock().unwrap();
            current.run = Some(request.run().clone());
            current.provider = ActiveProvider::Live(Box::new(
                OpenAiProvider::new(
                    &endpoint,
                    nxa_config::CredentialRef::env_var("PATH").unwrap(),
                    "test-model",
                )
                .unwrap(),
            ));
        }
        let events = wrapper.stream_with_sink(
            &request,
            &ProviderContext::new(Duration::from_secs(10), false, None),
            &|event| {
                if let ProviderEvent::TextDelta { text, .. } = event {
                    assert_eq!(text, "early");
                    observed.send(()).unwrap();
                } else {
                    assert!(!event.is_terminal());
                }
            },
        );
        assert!(wrapper.supports_incremental_streaming());
        assert!(matches!(
            events.last(),
            Some(ProviderEvent::TurnFinished(_))
        ));
        server.join().expect("mock finishes");
    }

    #[test]
    fn live_wrapper_allows_concurrent_model_requests_for_one_run() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("mock binds");
        let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
        listener.set_nonblocking(true).unwrap();
        fn read_request(stream: &mut std::net::TcpStream) {
            stream
                .set_nonblocking(false)
                .expect("accepted stream blocks for reads");
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut head = Vec::new();
            let mut byte = [0];
            while !head.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                head.push(byte[0]);
            }
            let head = String::from_utf8(head).unwrap();
            let length: usize = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            stream.read_exact(&mut vec![0; length]).unwrap();
        }
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut streams = Vec::new();
            while streams.len() < 2 {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        read_request(&mut stream);
                        streams.push(stream);
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(
                            Instant::now() < deadline,
                            "second provider call was serialized behind the first"
                        );
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("mock accept failed: {error}"),
                }
            }
            for stream in &mut streams {
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\ndata: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"ok\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n",
                    )
                    .unwrap();
                stream.flush().unwrap();
            }
        });
        let request = ModelRequest::new(
            RunId::new("run-concurrent").unwrap(),
            nxa_core::TurnId::new("turn-concurrent").unwrap(),
            "test-profile",
            Vec::new(),
            None,
            4096,
        )
        .unwrap();
        let wrapper = Arc::new(PerRunProvider::new());
        {
            let mut current = wrapper.current.lock().unwrap();
            current.run = Some(request.run().clone());
            current.provider = ActiveProvider::Live(Box::new(
                OpenAiProvider::new(
                    &endpoint,
                    nxa_config::CredentialRef::env_var("PATH").unwrap(),
                    "test-model",
                )
                .unwrap(),
            ));
        }
        let first = {
            let wrapper = Arc::clone(&wrapper);
            let request = request.clone();
            std::thread::spawn(move || {
                wrapper.stream(
                    &request,
                    &ProviderContext::new(Duration::from_secs(10), false, None),
                )
            })
        };
        let second = {
            let wrapper = Arc::clone(&wrapper);
            std::thread::spawn(move || {
                wrapper.stream_summary(
                    &request,
                    &ProviderContext::new(Duration::from_secs(10), false, None),
                )
            })
        };
        let first = first.join().expect("first request joined");
        let second = second.join().expect("second request joined");
        assert!(matches!(first.last(), Some(ProviderEvent::TurnFinished(_))));
        assert!(matches!(
            second.last(),
            Some(ProviderEvent::TurnFinished(_))
        ));
        server.join().expect("mock finishes after both requests");
    }

    #[test]
    fn wrapper_forwards_reasoning_policy_and_summary_context_settings() {
        let mut config = UserConfig::from_json(
            r#"{
            "revision": 2,
            "providers": [{
                "id": "p", "display_name": "P", "adapter": "direct",
                "protocol": "chat_completions", "endpoint": "https://example.invalid/v1",
                "credential": {"env": "PATH"}, "default_model": "deepseek-chat"
            }],
            "models": [
                {"id": "task", "provider": "p", "name": "deepseek-chat"},
                {"id": "sum", "provider": "p", "name": "plain-model", "context_window_tokens": 32768}
            ],
            "context_management": {"summary_model": "sum", "summary_max_output_tokens": 1024},
            "favourites": [], "recent": []
        }"#,
        )
        .unwrap();
        let selection = LiveSelection {
            config: config.clone(),
            config_path: None,
            provider_settings: Default::default(),
            active_model: Some("task".into()),
            demo: false,
            pending_run: None,
            pending_run_id: None,
        };
        let provider = PerRunProvider::live(Arc::new(Mutex::new(selection)));
        assert_eq!(
            provider.reasoning_replay_policy(),
            nxa_core::ReasoningReplayPolicy::Required,
            "DeepSeek chat requires echoed reasoning"
        );
        let settings = provider
            .summary_context_management_for_run(&RunId::new("route-policy").unwrap())
            .expect("separate summary settings are forwarded");
        assert_eq!(settings.window.map(|window| window.tokens()), Some(32768));
        assert_eq!(
            provider.summary_max_output_tokens_for_run(&RunId::new("route-policy").unwrap()),
            Some(1024)
        );
        config.set_summary_model(None).unwrap();
        config.set_summary_max_output_tokens(None).unwrap();
        for (protocol, model, expected) in [
            (
                "chat_completions",
                "plain-model",
                nxa_core::ReasoningReplayPolicy::RecentTurns { turns: 2 },
            ),
            (
                "openai_responses",
                "plain-model",
                nxa_core::ReasoningReplayPolicy::Omit,
            ),
            (
                "anthropic_messages",
                "plain-model",
                nxa_core::ReasoningReplayPolicy::Omit,
            ),
        ] {
            let mut document: serde_json::Value = serde_json::from_str(&config.to_json()).unwrap();
            document["providers"][0]["protocol"] = serde_json::json!(protocol);
            document["providers"][0]["default_model"] = serde_json::json!(model);
            document["models"][0]["name"] = serde_json::json!(model);
            let config = UserConfig::from_json(&document.to_string()).unwrap();
            let selection = LiveSelection {
                config,
                config_path: None,
                provider_settings: Default::default(),
                active_model: Some("task".into()),
                demo: false,
                pending_run: None,
                pending_run_id: None,
            };
            let provider = PerRunProvider::live(Arc::new(Mutex::new(selection)));
            assert_eq!(provider.reasoning_replay_policy(), expected, "{protocol}");
        }
    }

    #[test]
    fn missing_credential_is_an_explicit_retryable_failure() {
        let selection = selection_with(Some("m0"));
        assert!(
            matches!(
                resolve_live_adapter(&selection, |_, credential| {
                    nxa_config::resolve_with(credential, |_| None)
                }),
                LiveResolve::Failed(ErrorCategory::Authentication, _)
            ),
            "without a credential the run fails; it must not silently fake"
        );
        assert!(
            matches!(
                resolve_live_adapter(&selection, |_, credential| {
                    nxa_config::resolve_with(credential, |_| Some(String::new()))
                }),
                LiveResolve::Failed(ErrorCategory::Authentication, _)
            ),
            "an empty credential value counts as missing"
        );
    }

    #[test]
    fn present_credential_resolves_the_live_adapter_without_network() {
        let selection = selection_with(Some("m0"));
        match resolve_live_adapter(&selection, |_, _| Ok("secret".to_owned())) {
            LiveResolve::Live(adapter) => {
                assert_eq!(adapter.model(), "demo-model");
                assert!(
                    adapter.uses_tls(),
                    "the https test endpoint resolves to the TLS bridge"
                );
            }
            LiveResolve::Demo => panic!("a complete selection must not serve the demo"),
            LiveResolve::Failed(_, message) => {
                panic!("a complete selection must resolve: {message}")
            }
        }
    }

    #[test]
    fn stored_credential_beside_a_non_default_config_path_resolves_the_main_adapter() {
        let directory = test_directory("stored-credential");
        let config_path = directory.join("provider.json");
        std::fs::write(
            directory.join("credentials.json"),
            r#"{"demo-provider":"from-file"}"#,
        )
        .expect("credentials file written");
        let mut config = UserConfig::default_config();
        let profile = nxa_config::ProviderProfile::new(
            "demo-provider",
            "Demo provider",
            nxa_config::AdapterKind::Direct,
            Some("https://example.invalid".to_owned()),
            nxa_config::CredentialRef::stored("demo-provider").expect("credential reference"),
            "demo-model",
        )
        .expect("test provider profile is valid");
        config.add_provider(profile).expect("provider admits");
        config
            .add_model(
                nxa_config::ModelEntry::new("m0", "demo-provider", "demo-model")
                    .expect("test model entry is valid"),
            )
            .expect("model admits");
        let selection = LiveSelection {
            config,
            config_path: Some(config_path),
            provider_settings: Default::default(),
            active_model: Some("m0".to_owned()),
            demo: false,
            pending_run: None,
            pending_run_id: None,
        };
        match resolve_live_adapter_with_config(&selection) {
            LiveResolve::Live(adapter) => assert_eq!(adapter.model(), "demo-model"),
            LiveResolve::Demo => panic!("a configured selection is not the demo"),
            LiveResolve::Failed(_, message) => {
                panic!("the stored credential beside the document must resolve: {message}")
            }
        }
        std::fs::remove_dir_all(directory).expect("temporary directory removed");
    }

    #[test]
    fn unparsable_endpoint_is_an_explicit_failure() {
        // An empty host passes the document shape check but cannot become
        // an adapter: resolution must fail instead of serving the demo.
        let mut config = UserConfig::default_config();
        let profile = nxa_config::ProviderProfile::new(
            "empty-host",
            "Empty host",
            nxa_config::AdapterKind::Direct,
            Some("https://:8080".to_owned()),
            nxa_config::CredentialRef::env_var("NXA_TUI_TEST_KEY")
                .expect("credential reference is valid"),
            "demo-model",
        )
        .expect("the document shape accepts an empty host");
        config.add_provider(profile).expect("provider admits");
        let entry = nxa_config::ModelEntry::new("m0", "empty-host", "demo-model")
            .expect("test model entry is valid");
        config.add_model(entry).expect("model admits");
        let selection = LiveSelection {
            config,
            config_path: None,
            provider_settings: Default::default(),
            active_model: Some("m0".to_owned()),
            demo: true,
            pending_run: None,
            pending_run_id: None,
        };
        assert!(
            matches!(
                resolve_live_adapter(&selection, |_, _| Ok("secret".to_owned())),
                LiveResolve::Failed(ErrorCategory::InvalidInput, _)
            ),
            "an endpoint the adapter rejects fails instead of faking"
        );
    }

    #[test]
    fn failure_events_are_terminal_with_static_diagnostics() {
        for (category, retry) in [
            (ErrorCategory::Authentication, RetryGuidance::SafeToRetry),
            (ErrorCategory::InvalidInput, RetryGuidance::DoNotRetry),
        ] {
            match live_failure(category, "static diagnostic") {
                ProviderEvent::Failed(error) => {
                    assert_eq!(error.category(), category);
                    assert_eq!(error.retry(), retry);
                }
                _ => panic!("resolution failures are terminal"),
            }
        }
    }

    #[test]
    fn live_roots_must_exist_as_directories() {
        let missing = std::path::PathBuf::from("/nonexistent-nxa-tui-jail");
        let session = SessionConfig {
            diagnostics: None,
            user_config: shared_user_config(UserConfig::default_config(), None),
            settings: nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[])
                .unwrap(),
            active_model: None,
            tools_root: Some(missing),
            demo: false,
            strict_tools: true,
            execution: ExecutionMode::Local,
            gateway_image: None,
            workload_image: None,
        };
        assert!(
            build_live_runtime(&session).is_err(),
            "a missing jail is a startup error, never silent scripted reads"
        );
        let file = std::path::PathBuf::from("/dev/null");
        let session = SessionConfig {
            tools_root: Some(file),
            ..session
        };
        assert!(
            build_live_runtime(&session).is_err(),
            "a non-directory jail is a startup error"
        );
    }

    #[tokio::test]
    async fn configured_tool_bounds_execute_in_strict_and_development_runtimes() {
        use std::io::{Read, Write};

        for strict_tools in [true, false] {
            let root = std::env::temp_dir().join(format!(
                "nxa-tui-tool-settings-{}-{strict_tools}",
                std::process::id()
            ));
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join("a"), "prefix needle\n").unwrap();
            std::fs::write(root.join("b"), "prefix needle\n").unwrap();
            let settings_path = root.join("settings.json");
            std::fs::write(&settings_path, r#"{"revision":1,"defaults":{"runtime":{"run_timeout_seconds":5,"tool_timeout_seconds":3},"provider":{"connect_timeout_seconds":1,"fallback_call_timeout_seconds":5,"retry_backoff_seconds":[1]},"tools":{"list_entry_limit":1,"search_file_bytes":4}}}"#).unwrap();
            let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
            listener.set_nonblocking(true).unwrap();
            let endpoint = format!("http://{}/v1", listener.local_addr().unwrap());
            let mock = std::thread::spawn(move || {
                for turn in 0..2 {
                    let deadline = Instant::now() + Duration::from_secs(15);
                    let mut stream = loop {
                        match listener.accept() {
                            Ok((stream, _)) => break stream,
                            Err(error)
                                if error.kind() == io::ErrorKind::WouldBlock
                                    && Instant::now() < deadline =>
                            {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                            Err(error) => panic!("mock accept failed: {error}"),
                        }
                    };
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(10)))
                        .unwrap();
                    let mut head = Vec::new();
                    let mut byte = [0];
                    while !head.ends_with(b"\r\n\r\n") {
                        stream.read_exact(&mut byte).unwrap();
                        head.push(byte[0]);
                    }
                    let head = String::from_utf8(head).unwrap();
                    let length: usize = head
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length:")
                                .map(|value| value.trim().parse().unwrap())
                        })
                        .unwrap_or(0);
                    stream.read_exact(&mut vec![0; length]).unwrap();
                    let body = if turn == 0 {
                        r#"{"choices":[{"message":{"role":"assistant","tool_calls":[{"id":"list","type":"function","function":{"name":"host_list","arguments":"{\"path\":\".\"}"}},{"id":"search","type":"function","function":{"name":"host_search","arguments":"{\"path\":\".\",\"query\":\"needle\"}"}}]},"finish_reason":"tool_calls"}]}"#
                    } else {
                        r#"{"choices":[{"message":{"role":"assistant","content":"done"},"finish_reason":"stop"}]}"#
                    };
                    write!(stream, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
                }
            });
            let mut user_config = UserConfig::default_config();
            user_config
                .add_provider(
                    nxa_config::ProviderProfile::new_with_protocol(
                        "mock",
                        "Mock",
                        nxa_config::AdapterKind::Direct,
                        nxa_config::ProtocolKind::ChatCompletions,
                        Some(endpoint),
                        nxa_config::CredentialRef::env_var("PATH").unwrap(),
                        "mock-model",
                    )
                    .unwrap(),
                )
                .unwrap();
            user_config
                .add_model(nxa_config::ModelEntry::new("mock", "mock", "mock-model").unwrap())
                .unwrap();
            let config = SessionConfig {
                diagnostics: None,
                user_config: shared_user_config(user_config, None),
                settings: nxa_config::load_settings(
                    nxa_config::SettingsProfile::Tui,
                    Some(&settings_path),
                    &[],
                )
                .unwrap(),
                active_model: Some("mock".to_owned()),
                tools_root: Some(root.clone()),
                demo: false,
                strict_tools,
                execution: ExecutionMode::Local,
                gateway_image: None,
                workload_image: None,
            };
            let (runtime, mut streams, _live) = build_live_runtime(&config).unwrap();
            let runtime = BackendSession::from_runtime(runtime);
            let reply = runtime
                .handle(
                    submit_command(
                        RequestId::new("req-tool-settings").unwrap(),
                        SessionId::new("sess-tool-settings").unwrap(),
                        "inspect files",
                        DEMO_PROFILE,
                        false,
                    )
                    .unwrap(),
                )
                .await;
            assert_eq!(reply.reply(), CommandReply::Accepted);
            let mut outcomes = Vec::new();
            let mut finished = false;
            tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    let event = tokio::select! {
                        Some(event) = streams.data.recv() => event,
                        Some(event) = streams.control.recv() => event,
                    };
                    match event.payload() {
                        EventPayload::ToolFinished(info) => outcomes.push(info.outcome.clone()),
                        EventPayload::RunFinished(_) => finished = true,
                        _ => {}
                    }
                    if finished && outcomes.len() == 2 {
                        break;
                    }
                }
            })
            .await
            .unwrap();
            mock.join().unwrap();
            assert_eq!(outcomes.len(), 2);
            assert!(
                outcomes
                    .iter()
                    .all(|outcome| { outcome.status() == nxa_core::ExecutionStatus::Succeeded })
            );
            assert!(outcomes.iter().all(|outcome| outcome.is_truncated()));
            assert!(outcomes.iter().any(|outcome| outcome.content().is_empty()));
            assert!(
                outcomes
                    .iter()
                    .any(|outcome| outcome.content().lines().count() == 1)
            );
            drop(runtime);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn demo_wiring_builds_without_a_jail() {
        let session = SessionConfig {
            diagnostics: None,
            user_config: shared_user_config(UserConfig::default_config(), None),
            settings: nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[])
                .unwrap(),
            active_model: None,
            tools_root: None,
            demo: false,
            strict_tools: true,
            execution: ExecutionMode::Local,
            gateway_image: None,
            workload_image: None,
        };
        let (_runtime, _streams, live) = build_live_runtime(&session).expect("demo wiring builds");
        drop(live);
    }

    #[test]
    fn startup_defaults_to_development_and_accepts_strict_tools() {
        let args = vec!["nxa-tui".to_owned()];
        assert!(matches!(
            parse_startup_args(&args),
            StartupAction::Run(StartupArgs {
                strict_tools: false,
                ..
            })
        ));
        let args = vec!["nxa-tui".to_owned(), "--strict-tools".to_owned()];
        assert!(matches!(
            parse_startup_args(&args),
            StartupAction::Run(StartupArgs {
                strict_tools: true,
                ..
            })
        ));
    }

    #[test]
    fn launch_defaults_apply_but_explicit_cli_values_win() {
        let launch = nxa_config::LaunchSettings {
            execution: Some(nxa_config::ExecutionMode::Container),
            strict_tools: Some(true),
            tools_root: Some("configured-workspace".into()),
            ..Default::default()
        };
        let mut configured = match parse_startup_args(&["nxa-tui".into()]) {
            StartupAction::Run(args) => args,
            _ => panic!("default arguments parse"),
        };
        apply_tui_launch_defaults(&mut configured, &launch);
        assert_eq!(configured.execution, ExecutionMode::Container);
        assert!(!configured.execution_set);
        assert!(configured.strict_tools);
        assert_eq!(
            configured.tools_root.as_deref(),
            Some(std::path::Path::new("configured-workspace"))
        );

        let mut explicit = match parse_startup_args(&[
            "nxa-tui".into(),
            "--execution".into(),
            "local".into(),
            "--tools-root".into(),
            "cli-workspace".into(),
        ]) {
            StartupAction::Run(args) => args,
            _ => panic!("explicit arguments parse"),
        };
        apply_tui_launch_defaults(&mut explicit, &launch);
        assert_eq!(explicit.execution, ExecutionMode::Local);
        assert!(explicit.execution_set);
        assert_eq!(
            explicit.tools_root.as_deref(),
            Some(std::path::Path::new("cli-workspace"))
        );
        assert!(explicit.strict_tools, "configuration may tighten tool mode");
    }

    #[test]
    fn permission_mode_flags_are_single_and_resolve_explicit_only() {
        let explicit = match parse_startup_args(&argv(&["--permission-mode", "unrestricted"])) {
            StartupAction::Run(args) => args,
            StartupAction::Help | StartupAction::Usage => panic!("valid mode parses"),
        };
        assert_eq!(explicit.permission_mode, Some(PermissionMode::Unrestricted));
        for invalid in [
            vec!["--permission-mode"],
            vec!["--permission-mode", "normal"],
            vec!["--permission-mode", "strict", "--permission-mode", "strict"],
        ] {
            assert!(
                matches!(parse_startup_args(&argv(&invalid)), StartupAction::Usage),
                "{invalid:?} must be usage"
            );
        }

        let mut settings =
            nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[]).unwrap();
        let args = match parse_startup_args(&argv(&["--permission-mode", "unrestricted"])) {
            StartupAction::Run(args) => args,
            _ => panic!("explicit mode parses"),
        };
        let resolved = resolve_tui_permission_mode(&mut settings, &args, true);
        if cfg!(any(target_os = "macos", target_os = "linux")) {
            assert_eq!(resolved.unwrap(), PermissionMode::Unrestricted);
            assert_eq!(
                settings.permission_mode(),
                Some(PermissionMode::Unrestricted)
            );
        } else {
            assert!(
                resolved.is_err(),
                "unsupported platform must reject Unrestricted"
            );
            assert_eq!(settings.permission_mode(), None);
        }

        let mut legacy =
            nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[]).unwrap();
        let strict = match parse_startup_args(&argv(&["--strict-tools"])) {
            StartupAction::Run(args) => args,
            _ => panic!("legacy strict parses"),
        };
        assert_eq!(
            resolve_tui_permission_mode(&mut legacy, &strict, true).unwrap(),
            PermissionMode::Strict
        );
        assert_eq!(
            legacy.permission_mode(),
            None,
            "legacy strict is not converted into an explicit mode"
        );

        let mut no_network =
            nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[]).unwrap();
        no_network.override_tool_network(Some(false));
        let error = resolve_tui_permission_mode(&mut no_network, &args, true)
            .expect_err("offline Unrestricted must fail");
        if cfg!(any(target_os = "macos", target_os = "linux")) {
            assert!(error.to_string().contains("network"), "{error}");
        }
    }

    #[test]
    fn configured_permission_modes_reject_conflicts_before_startup_and_printing() {
        let directory = test_directory("permission-modes");
        let base = directory.join("base.json");
        std::fs::write(
            &base,
            r#"{"revision":1,"profiles":{"tui":{"tools":{"permission_mode":"development"}}}}"#,
        )
        .unwrap();
        let mut conflict =
            nxa_config::load_settings(nxa_config::SettingsProfile::Tui, Some(&base), &[]).unwrap();
        let strict = match parse_startup_args(&argv(&["--strict-tools"])) {
            StartupAction::Run(args) => args,
            _ => panic!("strict flag parses"),
        };
        assert!(resolve_tui_permission_mode(&mut conflict, &strict, true).is_err());

        let mut agreed =
            nxa_config::load_settings(nxa_config::SettingsProfile::Tui, Some(&base), &[]).unwrap();
        let explicit = match parse_startup_args(&argv(&["--permission-mode", "development"])) {
            StartupAction::Run(args) => args,
            _ => panic!("explicit mode parses"),
        };
        let resolved = resolve_tui_permission_mode(&mut agreed, &explicit, true);
        if cfg!(any(target_os = "macos", target_os = "linux")) {
            assert_eq!(resolved.unwrap(), PermissionMode::Development);
            assert_eq!(agreed.permission_mode(), Some(PermissionMode::Development));
        } else {
            assert!(
                resolved.is_err(),
                "unsupported platform must reject Development"
            );
            assert_eq!(agreed.permission_mode(), Some(PermissionMode::Development));
        }

        let mut container =
            nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[]).unwrap();
        let explicit_container = match parse_startup_args(&argv(&[
            "--permission-mode",
            "development",
            "--execution",
            "container",
        ])) {
            StartupAction::Run(args) => args,
            _ => panic!("container mode parses"),
        };
        assert!(resolve_tui_permission_mode(&mut container, &explicit_container, false).is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn launcher_mixed_legacy_strict_resolves_without_user_settings_and_forwards_strict() {
        let directory = test_directory("mixed-legacy-strict");
        let user_config_path = directory.join("config.json");
        let base = directory.join("base.json");
        let overlay = directory.join("overlay.json");
        let workspace = directory.join("workspace");
        std::fs::create_dir_all(&workspace).expect("workspace directory");
        std::fs::write(
            &user_config_path,
            nxa_config::UserConfig::default_config().to_json(),
        )
        .expect("explicit user config fixture");
        std::fs::write(
            &base,
            r#"{"revision":1,"defaults":{"launch":{"strict_tools":true}}}"#,
        )
        .expect("strict base fixture");
        std::fs::write(
            &overlay,
            r#"{"revision":1,"profiles":{"tui":{"launch":{"strict_tools":false}}}}"#,
        )
        .expect("active overlay fixture");
        let user_config = user_config_path.to_str().expect("UTF-8 path").to_owned();
        let base = base.to_str().expect("UTF-8 path").to_owned();
        let overlay = overlay.to_str().expect("UTF-8 path").to_owned();
        let workspace = workspace.to_str().expect("UTF-8 path").to_owned();
        let prepare = |extra: &[&str]| {
            let mut flags = vec![
                "--backend",
                "stdio",
                "--base-config",
                base.as_str(),
                "--config-overlay",
                overlay.as_str(),
                "--tools-root",
                workspace.as_str(),
            ];
            flags.extend_from_slice(extra);
            let StartupAction::Run(mut args) = parse_startup_args(&argv(&flags)) else {
                panic!("launcher flags parse: {flags:?}");
            };
            let loaded = load_tui_configuration(
                Some(user_config.clone()),
                args.network_access,
                args.base_config.clone(),
                args.config_overlays.clone(),
            )
            .expect("launcher settings load with explicit fixture files");
            let mut session = session_config_from_loaded(&loaded);
            apply_tui_launch_defaults(&mut args, session.settings.launch());
            session.tools_root = resolve_tools_root(args.tools_root.clone());
            (loaded, args, session)
        };
        let child_args = |args: &StartupArgs, session: &SessionConfig| {
            let launch = StdioLaunch {
                child: PathBuf::from("/install/nxa-headless"),
                entry: EntryPoint::Standalone,
                config: Some(PathBuf::from(user_config.as_str())),
                base_config: args.base_config.clone(),
                config_overlays: args.config_overlays.clone(),
                history: None,
                diagnostics: None,
                history_default: true,
                diagnostics_default: true,
                tools_root: session.tools_root.clone(),
                strict_tools: args.strict_tools,
                permission_mode: session.settings.permission_mode(),
                execution: session.execution,
                execution_set: args.execution_set,
                gateway_image: session.gateway_image.clone(),
                workload_image: session.workload_image.clone(),
                network: args.network_access,
            };
            stdio_child_args(&launch)
                .into_iter()
                .map(|arg| arg.into_string().expect("UTF-8 child arg"))
                .collect::<Vec<_>>()
        };

        let (loaded, args, mut session) = prepare(&[]);
        assert!(loaded.settings().legacy_strict_tools_required());
        assert_eq!(loaded.settings().launch().strict_tools, Some(false));
        assert!(!args.strict_tools);
        let resolved = resolve_tui_permission_mode(&mut session.settings, &args, true)
            .expect("legacy mixed strict resolves");
        assert_eq!(resolved, PermissionMode::Development);
        assert_eq!(
            session.settings.permission_mode(),
            None,
            "legacy-only layers must not synthesize an explicit mode"
        );
        session.strict_tools = resolved == PermissionMode::Strict;
        let forwarded = child_args(&args, &session);
        assert!(!forwarded.iter().any(|arg| arg == "--strict-tools"));
        assert!(!forwarded.iter().any(|arg| arg == "--permission-mode"));

        for mode in ["development", "unrestricted"] {
            let (_, args, mut session) = prepare(&["--permission-mode", mode]);
            let error = resolve_tui_permission_mode(&mut session.settings, &args, true)
                .expect_err("strict legacy layer must reject explicit non-strict modes");
            assert_eq!(
                error.to_string(),
                "permission mode conflicts with strict tools",
                "{mode}"
            );
        }

        let (_, args, mut session) = prepare(&["--strict-tools", "--network", "disabled"]);
        let resolved = resolve_tui_permission_mode(&mut session.settings, &args, true)
            .expect("legacy strict with disabled network remains valid");
        assert_eq!(resolved, PermissionMode::Strict);
        assert_eq!(session.settings.permission_mode(), None);
        session.strict_tools = true;
        let forwarded = child_args(&args, &session);
        assert!(forwarded.iter().any(|arg| arg == "--strict-tools"));
        assert!(!forwarded.iter().any(|arg| arg == "--permission-mode"));

        let (_, args, mut session) = prepare(&["--permission-mode", "strict"]);
        let resolved = resolve_tui_permission_mode(&mut session.settings, &args, true)
            .expect("explicit strict resolves");
        assert_eq!(resolved, PermissionMode::Strict);
        assert_eq!(
            session.settings.permission_mode(),
            Some(PermissionMode::Strict)
        );
        session.strict_tools = true;
        let forwarded = child_args(&args, &session);
        assert!(
            forwarded
                .windows(2)
                .any(|pair| pair[0] == "--permission-mode" && pair[1] == "strict")
        );
        assert!(!forwarded.iter().any(|arg| arg == "--strict-tools"));

        std::fs::remove_dir_all(directory).expect("temporary directory removed");
    }
}

#[cfg(all(test, feature = "in-process"))]
mod preference_tests {
    use super::*;
    use nxa_config::tui_settings::ClipboardMode;
    use std::cell::Cell;

    #[test]
    fn clipboard_modes_call_only_the_selected_backends() {
        for (mode, system_ok, expected_system, expected_osc, expected_result) in [
            (ClipboardMode::Auto, true, true, false, true),
            (ClipboardMode::Auto, false, true, true, true),
            (ClipboardMode::System, false, true, false, false),
            (ClipboardMode::Osc52, false, false, true, true),
            (ClipboardMode::Disabled, true, false, false, false),
        ] {
            let system_called = Cell::new(false);
            let osc_called = Cell::new(false);
            let result = copy_with(
                "selection",
                mode,
                |_| {
                    system_called.set(true);
                    system_ok
                },
                |_| {
                    osc_called.set(true);
                    true
                },
            );
            assert_eq!(result, expected_result);
            assert_eq!(system_called.get(), expected_system);
            assert_eq!(osc_called.get(), expected_osc);
        }
        assert!(!copy_with(
            "",
            ClipboardMode::Auto,
            |_| panic!("empty copy"),
            |_| panic!("empty copy")
        ));
    }

    #[test]
    fn disabled_mouse_leaves_presentation_untouched() {
        let mut front = Frontend::new(SessionId::new("preferences").unwrap());
        let mut settings = nxa_config::TuiSettings::default();
        settings.input.mouse_capture = false;
        front.state.set_settings(settings).unwrap();
        front.state.composer_type('x');
        assert!(!handle_mouse(
            &mut front,
            MouseEvent {
                kind: MouseEventKind::ScrollUp,
                column: 0,
                row: 0,
                modifiers: crossterm::event::KeyModifiers::NONE,
            }
        ));
        assert_eq!(front.state.composer(), "x");
    }

    #[test]
    fn wheel_distance_and_copy_on_select_are_configurable() {
        let mut front = Frontend::new(SessionId::new("preferences").unwrap());
        let mut settings = nxa_config::TuiSettings::default();
        settings.input.scroll_lines = 7;
        settings.input.copy_on_select = false;
        front.state.set_settings(settings).unwrap();
        for _ in 0..30 {
            front.state.notice("history");
        }
        front.state.set_viewport(80, 5);
        let event = |kind| MouseEvent {
            kind,
            column: 0,
            row: 0,
            modifiers: crossterm::event::KeyModifiers::NONE,
        };
        assert!(handle_mouse(&mut front, event(MouseEventKind::ScrollUp)));
        assert_eq!(front.state.scrollback(), 7);
        front.state.composer_type('x');
        front.state.begin_composer_selection(0);
        front.state.extend_composer_selection(1);
        assert!(handle_mouse(
            &mut front,
            event(MouseEventKind::Up(MouseButton::Left))
        ));
        assert!(front.state.text_selection().is_some());
        assert!(front.state.toast().is_none());
    }
}

#[cfg(all(test, feature = "in-process"))]
mod stdio_backend_tests {
    //! Unit coverage for the non-default stdio path: flag parsing, sibling
    //! resolution, launch-to-child argument mapping, and the control/data
    //! split that lets the existing merger and reconciliation run unchanged.

    use super::backend::{EventChannel, event_channel};
    use super::*;
    use nxa_core::{
        AssistantText, EventPayload, PersistenceState, RunFinished, RunOutcome, TurnId,
    };

    fn argv(args: &[&str]) -> Vec<String> {
        let mut argv = vec!["nxa-tui".to_owned()];
        argv.extend(args.iter().map(|arg| (*arg).to_owned()));
        argv
    }

    fn parsed(args: &[&str]) -> StartupArgs {
        match parse_startup_args(&argv(args)) {
            StartupAction::Run(args) => args,
            _ => panic!("expected a run action for {args:?}"),
        }
    }

    #[test]
    fn backend_flag_defaults_to_in_process_and_accepts_stdio() {
        assert_eq!(parsed(&[]).backend, BackendMode::InProcess);
        assert_eq!(
            parsed(&["--backend", "in-process"]).backend,
            BackendMode::InProcess
        );
        assert_eq!(parsed(&["--backend", "stdio"]).backend, BackendMode::Stdio);
        for invalid in [
            vec!["--backend"],
            vec!["--backend", "remote"],
            vec!["--backend", "stdio", "--backend", "stdio"],
        ] {
            assert!(
                matches!(parse_startup_args(&argv(&invalid)), StartupAction::Usage),
                "{invalid:?} must be usage"
            );
        }
    }

    #[test]
    fn stdio_container_selection_does_not_require_an_in_process_container_build() {
        let mut args = parsed(&[
            "--backend",
            "stdio",
            "--execution",
            "container",
            "--gateway-image",
            "gateway:fixture",
            "--container-image",
            "workload:fixture",
        ]);
        assert!(validate_execution_args(&args, true, false).is_ok());
        assert!(validate_execution_args(&args, false, false).is_err());

        args.backend = BackendMode::InProcess;
        let error = validate_execution_args(&args, true, false).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    }

    #[test]
    fn sibling_child_resolution_requires_the_file_beside_the_executable() {
        let directory = std::env::temp_dir().join(format!(
            "nxa-tui-stdio-child-{}-{}",
            std::process::id(),
            SESSION_NONCE.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let exe = directory.join("nxa-tui");
        let error = sibling_child_from_exe(&exe).expect_err("missing child is an error");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(
            error.to_string().contains("nxa-headless"),
            "clear message names the child: {error}"
        );
        let child = directory.join(child_program_name());
        std::fs::write(&child, b"").unwrap();
        assert_eq!(
            sibling_child_from_exe(&exe).unwrap(),
            std::fs::canonicalize(&child).unwrap()
        );
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn launch_settings_map_to_the_documented_child_arguments() {
        let launch = StdioLaunch {
            child: PathBuf::from("/install/nxa-headless"),
            entry: EntryPoint::Standalone,
            config: Some(PathBuf::from("/config/user.json")),
            base_config: Some(PathBuf::from("/config/base.json")),
            config_overlays: vec![
                PathBuf::from("/config/one.json"),
                PathBuf::from("/config/two.json"),
            ],
            history: Some(PathBuf::from("/data/sessions")),
            diagnostics: Some(PathBuf::from("/data/logs/tui-runtime.log")),
            history_default: false,
            diagnostics_default: false,
            tools_root: Some(PathBuf::from("/workspace")),
            strict_tools: true,
            permission_mode: None,
            execution: ExecutionMode::Local,
            execution_set: false,
            gateway_image: None,
            workload_image: None,
            network: Some(false),
        };
        let args: Vec<String> = stdio_child_args(&launch)
            .into_iter()
            .map(|arg| arg.into_string().expect("test arguments are UTF-8"))
            .collect();
        assert_eq!(
            args,
            [
                "--stdio",
                "--config",
                "/config/user.json",
                "--base-config",
                "/config/base.json",
                "--config-overlay",
                "/config/one.json",
                "--config-overlay",
                "/config/two.json",
                "--tools-root",
                "/workspace",
                "--strict-tools",
                "--network",
                "disabled",
                "--history",
                "/data/sessions",
                "--local-reasoning",
                "--diagnostics-log",
                "/data/logs/tui-runtime.log",
            ]
        );
    }

    #[test]
    fn history_default_is_forwarded_without_an_explicit_history_path() {
        let launch = StdioLaunch {
            child: PathBuf::from("/install/nxa-headless"),
            entry: EntryPoint::Standalone,
            config: None,
            base_config: None,
            config_overlays: Vec::new(),
            history: None,
            diagnostics: None,
            history_default: true,
            diagnostics_default: false,
            tools_root: Some(PathBuf::from("/workspace")),
            strict_tools: true,
            permission_mode: None,
            execution: ExecutionMode::Local,
            execution_set: false,
            gateway_image: None,
            workload_image: None,
            network: None,
        };
        let args: Vec<String> = stdio_child_args(&launch)
            .into_iter()
            .map(|arg| arg.into_string().expect("test arguments are UTF-8"))
            .collect();
        assert_eq!(
            args,
            [
                "--stdio",
                "--tools-root",
                "/workspace",
                "--strict-tools",
                "--history-default",
                "--local-reasoning",
            ]
        );
    }

    #[test]
    fn explicit_permission_mode_is_forwarded_without_synthesizing_legacy_strict() {
        let launch = StdioLaunch {
            child: PathBuf::from("/install/nxa-headless"),
            entry: EntryPoint::Standalone,
            config: None,
            base_config: None,
            config_overlays: Vec::new(),
            history: None,
            diagnostics: None,
            history_default: false,
            diagnostics_default: false,
            tools_root: Some(PathBuf::from("/workspace")),
            strict_tools: false,
            permission_mode: Some(PermissionMode::Strict),
            execution: ExecutionMode::Local,
            execution_set: false,
            gateway_image: None,
            workload_image: None,
            network: None,
        };
        let args: Vec<String> = stdio_child_args(&launch)
            .into_iter()
            .map(|arg| arg.into_string().expect("test arguments are UTF-8"))
            .collect();
        assert_eq!(
            args,
            [
                "--stdio",
                "--tools-root",
                "/workspace",
                "--permission-mode",
                "strict",
                "--local-reasoning",
            ]
        );
        assert!(!args.iter().any(|arg| arg == "--strict-tools"));
    }

    #[test]
    fn container_launch_settings_map_to_execution_and_image_flags() {
        let launch = StdioLaunch {
            child: PathBuf::from("/install/nxa-headless"),
            entry: EntryPoint::Standalone,
            config: None,
            base_config: None,
            config_overlays: Vec::new(),
            history: None,
            diagnostics: None,
            history_default: false,
            diagnostics_default: false,
            tools_root: Some(PathBuf::from("/workspace")),
            strict_tools: false,
            permission_mode: None,
            execution: ExecutionMode::Container,
            execution_set: true,
            gateway_image: Some("sha256:gateway".to_owned()),
            workload_image: Some("sha256:workload".to_owned()),
            network: Some(true),
        };
        let args: Vec<String> = stdio_child_args(&launch)
            .into_iter()
            .map(|arg| arg.into_string().expect("test arguments are UTF-8"))
            .collect();
        assert_eq!(
            args,
            [
                "--stdio",
                "--tools-root",
                "/workspace",
                "--execution",
                "container",
                "--gateway-image",
                "sha256:gateway",
                "--workload-image",
                "sha256:workload",
                "--network",
                "enabled",
                "--local-reasoning",
            ]
        );
    }

    #[test]
    fn explicit_local_execution_override_is_forwarded_while_legacy_argv_is_preserved() {
        let mut launch = StdioLaunch {
            child: PathBuf::from("/install/nxa-headless"),
            entry: EntryPoint::Standalone,
            config: None,
            base_config: None,
            config_overlays: Vec::new(),
            history: None,
            diagnostics: None,
            history_default: false,
            diagnostics_default: false,
            tools_root: Some(PathBuf::from("/workspace")),
            strict_tools: false,
            permission_mode: None,
            execution: ExecutionMode::Local,
            execution_set: true,
            gateway_image: None,
            workload_image: None,
            network: None,
        };
        let args: Vec<String> = stdio_child_args(&launch)
            .into_iter()
            .map(|arg| arg.into_string().expect("test arguments are UTF-8"))
            .collect();
        assert_eq!(
            args,
            [
                "--stdio",
                "--tools-root",
                "/workspace",
                "--execution",
                "local",
                "--local-reasoning",
            ]
        );
        launch.execution_set = false;
        let legacy: Vec<String> = stdio_child_args(&launch)
            .into_iter()
            .map(|arg| arg.into_string().expect("test arguments are UTF-8"))
            .collect();
        assert_eq!(
            legacy,
            ["--stdio", "--tools-root", "/workspace", "--local-reasoning",],
            "legacy/default local startup keeps its existing child argv"
        );
    }

    #[test]
    fn stdio_diagnostics_failure_is_reported_once() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("current-thread runtime");
        let session = backend::StdioSession::for_diagnostics_test(vec![true, true]);
        let backend = BackendSession::Stdio(session);
        assert!(runtime.block_on(backend.report_diagnostics_failure()));
        assert!(
            !runtime.block_on(backend.report_diagnostics_failure()),
            "the same child sink failure is reported once"
        );
    }

    #[test]
    fn in_process_backend_never_reports_child_diagnostics_failure() {
        let (runtime, _streams) =
            backend::build_demo_runtime(tui_runtime_limits()).expect("demo runtime");
        let session = BackendSession::from_runtime(runtime);
        let async_runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("current-thread runtime");
        assert!(!async_runtime.block_on(session.report_diagnostics_failure()));
    }

    #[test]
    fn events_split_into_the_runtime_control_and_data_channels() {
        let session = SessionId::new("sess-split").unwrap();
        let run = RunId::new("run-split").unwrap();
        let text = RunEvent::new(
            session.clone(),
            run.clone(),
            0,
            EventPayload::AssistantTextDelta(
                AssistantText::new(TurnId::new("turn-split").unwrap(), "item", "text").unwrap(),
            ),
        );
        assert_eq!(event_channel(&text), EventChannel::Data);
        let finished = RunEvent::new(
            session,
            run,
            1,
            EventPayload::RunFinished(
                RunFinished::new(RunOutcome::Completed, PersistenceState::Ephemeral, None).unwrap(),
            ),
        );
        assert_eq!(event_channel(&finished), EventChannel::Control);
    }

    fn helper_session(
        active_model: Option<&str>,
        tools_root: Option<std::path::PathBuf>,
        execution: ExecutionMode,
        demo: bool,
    ) -> SessionConfig {
        SessionConfig {
            diagnostics: None,
            user_config: shared_user_config(UserConfig::default_config(), None),
            settings: nxa_config::load_settings(nxa_config::SettingsProfile::Tui, None, &[])
                .unwrap(),
            active_model: active_model.map(str::to_owned),
            tools_root,
            strict_tools: true,
            execution,
            gateway_image: None,
            workload_image: None,
            demo,
        }
    }

    fn ready_with(capabilities: &[&str]) -> nxa_wire::ReadyInfo {
        nxa_wire::ReadyInfo {
            protocol: 1,
            server: "nxa-headless/0.4.0".to_owned(),
            capabilities: capabilities.iter().map(|name| (*name).to_owned()).collect(),
            limits: nxa_wire::Limits {
                max_frame_bytes: 1_048_576,
                max_pending_requests: 64,
                max_sessions: 8,
            },
            workspace: None,
        }
    }

    #[test]
    fn stdio_session_create_requests_helpers_under_in_process_conditions() {
        let ready = ready_with(&["helpers"]);
        let root = Some(std::path::PathBuf::from("/workspace"));
        assert!(backend::helpers_requested(
            &ready,
            &helper_session(Some("model-a"), root.clone(), ExecutionMode::Local, false),
        ));
        assert!(!backend::helpers_requested(
            &ready,
            &helper_session(Some("model-a"), root.clone(), ExecutionMode::Local, true),
        ));
        assert!(!backend::helpers_requested(
            &ready,
            &helper_session(
                Some("model-a"),
                root.clone(),
                ExecutionMode::Container,
                false
            ),
        ));
        assert!(!backend::helpers_requested(
            &ready,
            &helper_session(None, root.clone(), ExecutionMode::Local, false),
        ));
        assert!(!backend::helpers_requested(
            &ready,
            &helper_session(Some("model-a"), None, ExecutionMode::Local, false),
        ));
        assert!(!backend::helpers_requested(
            &ready_with(&["submit-model"]),
            &helper_session(Some("model-a"), root, ExecutionMode::Local, false),
        ));
    }

    #[test]
    fn stdio_late_helpers_require_all_three_capabilities_and_local_project() {
        let late = ready_with(&["helpers", "submit-model", "helpers-late-model-v1"]);
        let root = Some(std::path::PathBuf::from("/workspace"));
        assert!(late.supports_late_helpers());
        assert!(backend::helpers_requested(
            &late,
            &helper_session(None, root.clone(), ExecutionMode::Local, false),
        ));
        assert!(backend::helpers_requested(
            &late,
            &helper_session(Some("model-a"), root.clone(), ExecutionMode::Local, false),
        ));
        assert!(!backend::helpers_requested(
            &late,
            &helper_session(None, root.clone(), ExecutionMode::Local, true),
        ));
        assert!(!backend::helpers_requested(
            &late,
            &helper_session(None, root.clone(), ExecutionMode::Container, false),
        ));
        assert!(!backend::helpers_requested(
            &late,
            &helper_session(None, None, ExecutionMode::Local, false),
        ));
        for missing in ["helpers", "submit-model", "helpers-late-model-v1"] {
            let capabilities: Vec<&str> = ["helpers", "submit-model", "helpers-late-model-v1"]
                .into_iter()
                .filter(|capability| *capability != missing)
                .collect();
            let ready = ready_with(&capabilities);
            assert!(!ready.supports_late_helpers(), "missing {missing}");
            assert!(
                !backend::helpers_requested(
                    &ready,
                    &helper_session(None, root.clone(), ExecutionMode::Local, false),
                ),
                "missing {missing} must not request late Helpers"
            );
        }
        // An older child keeps the create-time selected-model path only.
        let old = ready_with(&["helpers"]);
        assert!(!old.supports_late_helpers());
        assert!(backend::helpers_requested(
            &old,
            &helper_session(Some("model-a"), root.clone(), ExecutionMode::Local, false),
        ));
        assert!(!backend::helpers_requested(
            &old,
            &helper_session(None, root, ExecutionMode::Local, false),
        ));
    }

    #[test]
    fn stdio_session_create_encodes_the_helpers_field() {
        let frame = nxa_wire::Frame::Request {
            id: "id-helpers".to_owned(),
            op: nxa_wire::Op::SessionCreate {
                model: Some("model-a".to_owned()),
                project_root: None,
                helpers: true,
            },
        };
        assert_eq!(nxa_wire::encode(&frame)["helpers"], true);
        let frame = nxa_wire::Frame::Request {
            id: "id-no-helpers".to_owned(),
            op: nxa_wire::Op::SessionCreate {
                model: Some("model-a".to_owned()),
                project_root: None,
                helpers: false,
            },
        };
        assert!(
            nxa_wire::encode(&frame).get("helpers").is_none(),
            "the default false value stays implicit"
        );
    }

    #[test]
    fn stdio_helpers_notice_matches_the_child_reply() {
        let capable = ready_with(&["helpers"]);
        let late = ready_with(&["helpers", "submit-model", "helpers-late-model-v1"]);
        let old = ready_with(&["submit-model"]);
        let enabled = serde_json::json!({"helpers": true});
        let disabled = serde_json::json!({"helpers": false});
        let missing = serde_json::json!({});
        assert_eq!(backend::helpers_notice(&capable, Some(&enabled)), None);
        assert_eq!(backend::helpers_notice(&late, Some(&enabled)), None);
        assert_eq!(
            backend::helpers_notice(&capable, Some(&disabled)).as_deref(),
            Some("Helpers are unavailable in stdio mode")
        );
        assert_eq!(
            backend::helpers_notice(&late, Some(&disabled)).as_deref(),
            Some("Helpers are unavailable in stdio mode")
        );
        assert_eq!(
            backend::helpers_notice(&capable, None).as_deref(),
            Some("Helpers are unavailable in stdio mode")
        );
        assert_eq!(
            backend::helpers_notice(&late, Some(&missing)).as_deref(),
            Some("Helpers are unavailable in stdio mode")
        );
        assert_eq!(
            backend::helpers_notice(&old, Some(&enabled)).as_deref(),
            Some("Helpers are unavailable in stdio mode")
        );
    }
}
