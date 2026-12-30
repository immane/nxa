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

fn startup_failure(message: &'static str) -> StartupFailure {
    StartupFailure {
        message,
        detail: None,
    }
}

fn startup_failure_exit(failure: StartupFailure) -> i32 {
    let detail = match failure.detail {
        Some(detail) => format!("{}: {detail}", failure.message),
        None => failure.message.to_owned(),
    };
    write_stderr_line(&format!("nxa-headless: startup failed: {detail}"));
    write_direct(&Frame::ProtocolError {
        code: "startup-failed".to_owned(),
        message: Some(failure.message.to_owned()),
        supported: None,
    });
    1
}

/// Rejects container CLI selections that need no configuration or image
/// lookup before the settings layers have been loaded.
fn validate_container_cli_selection(options: &Options) -> Result<(), StartupFailure> {
    if options.execution != Some(ExecutionMode::Container) {
        return Ok(());
    }
    if options.tools_root.is_none() {
        return Err(startup_failure(CONTAINER_WORKSPACE_REQUIRED));
    }
    if options.strict_tools {
        return Err(startup_failure(CONTAINER_STRICT_REFUSED));
    }
    if options.permission_mode.is_some() {
        return Err(startup_failure(CONTAINER_PERMISSION_MODE_REFUSED));
    }
    Ok(())
}

/// Validates the complete resolved launch selection before image resolution
/// can consult a backend peer.
fn validate_container_selection(options: &Options) -> Result<(), StartupFailure> {
    if options.execution != Some(ExecutionMode::Container) {
        if options.gateway_image.is_some() || options.workload_image.is_some() {
            return Err(startup_failure(CONTAINER_IMAGES_LOCAL_ONLY));
        }
        return Ok(());
    }
    if !options.tools_root.as_deref().is_some_and(Path::is_dir) {
        return Err(startup_failure(CONTAINER_WORKSPACE_REQUIRED));
    }
    if options.strict_tools {
        return Err(startup_failure(CONTAINER_STRICT_REFUSED));
    }
    if options.permission_mode.is_some() {
        return Err(startup_failure(CONTAINER_PERMISSION_MODE_REFUSED));
    }
    if options.gateway_image.is_none() || options.workload_image.is_none() {
        return Err(startup_failure(CONTAINER_IMAGES_REQUIRED));
    }
    if !cfg!(all(unix, feature = "container")) {
        return Err(startup_failure(CONTAINER_FEATURE_DISABLED));
    }
    Ok(())
}

/// Resolves both local image references to immutable `sha256:` IDs. The
/// resolved IDs are stored back in `options` for session assembly.
fn resolve_container_images(options: &mut Options) -> Result<(), StartupFailure> {
    if options.execution != Some(ExecutionMode::Container) {
        return Ok(());
    }
    #[cfg(all(unix, feature = "container"))]
    {
        nxa_bootstrap::validate_backend_location(
            options.tools_root.as_deref().expect("checked root"),
        )
        .map_err(|_| startup_failure(CONTAINER_WORKSPACE_REQUIRED))?;
        let resolve = |image: &str, label: &str| -> Result<String, StartupFailure> {
            let resolved = nxa_bootstrap::resolve_local_image(image).map_err(|error| StartupFailure {
                message: CONTAINER_RESOLUTION_FAILED,
                detail: Some(format!(
                    "{label} image resolution failed: {error}; check Docker on PATH, the local default context, daemon availability, and the installed image reference (no image was pulled)"
                )),
            })?;
            if !is_immutable_image_id(&resolved) {
                return Err(StartupFailure {
                    message: CONTAINER_RESOLUTION_FAILED,
                    detail: Some(format!(
                        "{label} image did not resolve to an immutable sha256 digest"
                    )),
                });
            }
            Ok(resolved)
        };
        let gateway = options
            .gateway_image
            .as_deref()
            .expect("presence checked above");
        let workload = options
            .workload_image
            .as_deref()
            .expect("presence checked above");
        options.gateway_image = Some(resolve(gateway, "gateway")?);
        options.workload_image = Some(resolve(workload, "workload")?);
    }
    Ok(())
}

#[cfg(all(unix, feature = "container"))]
fn is_immutable_image_id(image: &str) -> bool {
    image
        .strip_prefix("sha256:")
        .is_some_and(|digest| digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn next_value(args: &[String], index: &mut usize) -> Result<String, ()> {
    let value = args.get(*index + 1).ok_or(())?.clone();
    if value.is_empty() {
        return Err(());
    }
    *index += 2;
    Ok(value)
}

fn env_timeout(name: &str, fallback: Duration) -> Duration {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .map(Duration::from_millis)
        .unwrap_or(fallback)
}

fn load_configuration(options: &Options) -> Result<LoadedConfiguration, BootstrapError> {
    let request = LaunchRequest {
        config: options.config.clone(),
        base_config: options.base_config.clone(),
        config_overlays: options.config_overlays.clone(),
        network_access: options.network_access,
        windows_beta: false,
        port: None,
        tools: Some(if options.tools_root.is_some() {
            ServerToolsMode::Real
        } else {
            ServerToolsMode::Disabled
        }),
        strict_tools: options.strict_tools,
        permission_mode: options.permission_mode,
        tools_root: options.tools_root.as_ref().map(|p| p.display().to_string()),
        execution: options.execution,
        gateway_image: options.gateway_image.clone(),
        workload_image: options.workload_image.clone(),
        auth_token_env: None,
        benchmark_pilot: false,
        session_store: None,
        settings_profile: Some(SettingsProfile::Tui),
    };
    let mut loaded = nxa_bootstrap::load_configuration(&request)?;
    for notice in loaded.take_notices() {
        write_stderr_line(&format!("nxa-headless: note: {notice}"));
    }
    Ok(loaded)
}

fn effective_execution(
    settings: &EffectiveSettings,
    cli_execution: Option<ExecutionMode>,
) -> ExecutionMode {
    cli_execution.unwrap_or(match settings.launch().execution {
        Some(ExecutionMode::Container) => ExecutionMode::Container,
        Some(ExecutionMode::Local) | None => ExecutionMode::Local,
    })
}

fn effective_strict_tools(settings: &EffectiveSettings, cli_strict: bool) -> bool {
    match settings.permission_mode() {
        Some(PermissionMode::Strict) => true,
        Some(_) => false,
        None => cli_strict || settings.launch().strict_tools == Some(true),
    }
}

/// The effective local permission mode, or `None` when local tools are not
/// enabled. Explicit selections come from the bootstrap-resolved settings;
/// legacy startup keeps its existing strict CLI/settings behavior.
fn effective_permission_mode(
    settings: &EffectiveSettings,
    cli_strict: bool,
    execution: ExecutionMode,
    tools_root: Option<&Path>,
) -> Option<PermissionMode> {
    (execution == ExecutionMode::Local && tools_root.is_some()).then(|| {
        settings
            .permission_mode()
            .unwrap_or(if effective_strict_tools(settings, cli_strict) {
                PermissionMode::Strict
            } else {
                PermissionMode::Development
            })
    })
}

fn execution_report(
    execution: ExecutionMode,
    permission_mode: Option<PermissionMode>,
    workspace_root: Option<&str>,
) -> nxa_wire::ExecutionReport {
    match execution {
        ExecutionMode::Container => nxa_wire::ExecutionReport::Container,
        ExecutionMode::Local if workspace_root.is_none() => nxa_wire::ExecutionReport::None,
        ExecutionMode::Local => match permission_mode.unwrap_or(PermissionMode::Development) {
            PermissionMode::Strict => nxa_wire::ExecutionReport::Strict,
            PermissionMode::Development => nxa_wire::ExecutionReport::Development,
            PermissionMode::Unrestricted => nxa_wire::ExecutionReport::Unrestricted,
        },
    }
}

fn report_permission_mode(
    settings: &EffectiveSettings,
    execution: ExecutionMode,
    permission_mode: Option<PermissionMode>,
) {
    write_stderr_line(&format!(
        "nxa-headless: tool network {} ({execution:?}; permission_mode={})",
        if settings.tools().network_access {
            "enabled"
        } else {
            "disabled"
        },
        permission_mode.map_or("null", PermissionMode::as_str)
    ));
    if permission_mode == Some(PermissionMode::Unrestricted) {
        write_stderr_line(UNRESTRICTED_WARNING);
    }
}

fn write_stderr_line(line: &str) {
    let mut stderr = io::stderr().lock();
    let _ = writeln!(stderr, "{line}");
    let _ = stderr.flush();
}

fn write_direct(frame: &Frame) {
    let mut stdout = io::stdout().lock();
    let _ = write_frame(&mut stdout, &encode(frame));
}

enum Inbound {
    Frame(Map<String, Value>),
    Eof,
    Broken(FrameError),
}

fn spawn_reader(sender: mpsc::Sender<Inbound>) {
    let _ = thread::Builder::new()
        .name("nxa-stdio-reader".to_owned())
        .spawn(move || {
            let stdin = io::stdin();
            let mut reader = stdin.lock();
            loop {
                let inbound = match read_frame(&mut reader) {
                    Ok(Some(frame)) => Inbound::Frame(frame),
                    Ok(None) => Inbound::Eof,
                    Err(error) => Inbound::Broken(error),
                };
                let terminal = !matches!(inbound, Inbound::Frame(_));
                if sender.blocking_send(inbound).is_err() || terminal {
                    break;
                }
            }
        });
}

enum Handshake {
    Ready,
    Exit(i32),
}

async fn handshake(
    inbound: &mut mpsc::Receiver<Inbound>,
    timeout: Duration,
    history: bool,
    workspace_root: Option<String>,
    execution: ExecutionMode,
    permission_mode: Option<PermissionMode>,
) -> Handshake {
    let first = match tokio::time::timeout(timeout, inbound.recv()).await {
        Ok(Some(inbound)) => inbound,
        Ok(None) => return Handshake::Exit(3),
        Err(_) => return Handshake::Exit(3),
    };
    let map = match first {
        Inbound::Frame(map) => map,
        Inbound::Eof => return Handshake::Exit(3),
        Inbound::Broken(error) => {
            write_direct(&frame_error(error));
            return Handshake::Exit(3);
        }
    };
    match nxa_wire::decode(map) {
        Ok(Frame::Hello { min, max, .. }) if min <= WIRE_REVISION && WIRE_REVISION <= max => {
            let mut capabilities = vec![
                "sessions".to_owned(),
                "submit".to_owned(),
                "submit-model".to_owned(),
                "submit-read-only".to_owned(),
                "helpers".to_owned(),
                "helpers-late-model-v1".to_owned(),
                "skills".to_owned(),
                "cancel".to_owned(),
                "approvals".to_owned(),
                "snapshot".to_owned(),
                "config".to_owned(),
                "skills-catalog".to_owned(),
                "project-complete".to_owned(),
                "diagnostics".to_owned(),
                "steer-v1".to_owned(),
                "execution-report-v1".to_owned(),
            ];
            if history {
                capabilities.push("history".to_owned());
            }
            #[cfg(all(
                feature = "session-tasks-internal",
                any(target_os = "macos", target_os = "linux")
            ))]
            capabilities.push(TASK_VIEWS_CAPABILITY.to_owned());
            write_direct(&Frame::Ready {
                protocol: WIRE_REVISION,
                server: format!("nxa-headless/{}", env!("CARGO_PKG_VERSION")),
                capabilities,
                limits: nxa_wire::Limits {
                    max_frame_bytes: nxa_wire::MAX_FRAME_BYTES as u64,
                    max_pending_requests: MAX_PENDING_REQUESTS as u64,
                    max_sessions: MAX_SESSIONS as u64,
                },
                workspace: Some(nxa_wire::WorkspaceInfo {
                    report: Some(execution_report(
                        execution,
                        permission_mode,
                        workspace_root.as_deref(),
                    )),
                    root: workspace_root,
                    execution: Some(
                        match execution {
                            ExecutionMode::Local => "local",
                            ExecutionMode::Container => "container",
                        }
                        .to_owned(),
                    ),
                }),
            });
            Handshake::Ready
        }
        Ok(Frame::Hello { .. }) | Err(nxa_wire::DecodeError::InvalidVersion) => {
            write_direct(&Frame::ProtocolError {
                code: "unsupported-version".to_owned(),
                message: None,
                supported: Some(ProtocolRange {
                    min: WIRE_REVISION,
                    max: WIRE_REVISION,
                }),
            });
            Handshake::Exit(3)
        }
        _ => {
            write_direct(&Frame::ProtocolError {
                code: "invalid-frame".to_owned(),
                message: None,
                supported: None,
            });
            Handshake::Exit(3)
        }
    }
}

fn frame_error(error: FrameError) -> Frame {
    let code = match error {
        FrameError::TooLarge => "frame-too-large",
        _ => "invalid-frame",
    };
    Frame::ProtocolError {
        code: code.to_owned(),
        message: None,
        supported: None,
    }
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

impl SessionReservation {
    fn reserve(shared: &Arc<Shared>) -> Option<Self> {
        let mut pending = shared.pending_creates.lock().expect("sessions lockable");
        let sessions = shared.sessions.lock().expect("sessions lockable");
        if sessions.len() + *pending >= MAX_SESSIONS {
            return None;
        }
        *pending += 1;
        Some(Self {
            shared: Arc::clone(shared),
            committed: false,
        })
    }

    fn commit(mut self, session: SessionId, model: Option<String>, built: BuiltSession) -> bool {
        #[cfg(all(
            feature = "session-tasks-internal",
            any(target_os = "macos", target_os = "linux")
        ))]
        let task_views = built.commands.is_some();
        #[cfg(not(all(
            feature = "session-tasks-internal",
            any(target_os = "macos", target_os = "linux")
        )))]
        let task_views = false;
        let entry = Arc::new(SessionEntry {
            runtime: built.runtime,
            last_run: Mutex::new(None),
            model,
            live_provider: built.live.clone(),
            submit_lock: Arc::new(tokio::sync::Mutex::new(())),
            #[cfg(all(
                feature = "session-tasks-internal",
                any(target_os = "macos", target_os = "linux")
            ))]
            commands: built.commands,
        });
        let mut pending = self
            .shared
            .pending_creates
            .lock()
            .expect("sessions lockable");
        let mut sessions = self.shared.sessions.lock().expect("sessions lockable");
        *pending -= 1;
        self.committed = true;
        if sessions.contains_key(&session)
            || (task_views && self.shared.shutting_down.load(Ordering::Acquire))
        {
            return false;
        }
        sessions.insert(session.clone(), entry);
        drop(sessions);
        drop(pending);
        spawn_forwarder(
            session,
            built.streams,
            Arc::clone(&self.shared.active),
            self.shared.data_clone_for_forwarder(),
            built.live,
        );
        true
    }
}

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

fn session_limit_reply(id: &str) -> Value {
    reply(
        id,
        CommandReply::Rejected,
        Some(static_error(
            ErrorCategory::ResourceLimit,
            "session-limit",
            "session capacity is full",
            RetryGuidance::RetryAfterBackoff,
        )),
        None,
    )
}

impl Shared {
    fn new(
        loaded: LoadedConfiguration,
        options: &Options,
        history: Option<SessionStoreHandle>,
        diagnostics: Option<nxa_session::diagnostics::DiagnosticLog>,
        diagnostics_failed: bool,
    ) -> Self {
        #[cfg(unix)]
        let workspace_root = options
            .tools_root
            .as_deref()
            .filter(|root| root.is_dir())
            .and_then(|root| root.to_str().map(str::to_owned));
        #[cfg(not(unix))]
        let workspace_root = canonical_tools_root(options.tools_root.as_deref());
        let execution = effective_execution(loaded.settings(), options.execution);
        let strict_tools = effective_strict_tools(loaded.settings(), options.strict_tools);
        let permission_mode = effective_permission_mode(
            loaded.settings(),
            options.strict_tools,
            execution,
            options.tools_root.as_deref(),
        );
        Self {
            config: Mutex::new(ConfigState {
                config: loaded.config().clone(),
                revision: 0,
            }),
            config_path: loaded.config_path().map(Path::to_owned),
            provider_settings: loaded.settings().provider().clone(),
            limits: loaded.settings().limits(),
            tools_settings: loaded.settings().tools().clone(),
            #[cfg(unix)]
            mutation_ownership: nxa_tools::MutationOwnership::default(),
            exploration_models: loaded.settings().server().exploration_models.clone(),
            tools_root: options.tools_root.clone(),
            workspace_root,
            strict_tools,
            permission_mode,
            execution,
            gateway_image: options.gateway_image.clone(),
            workload_image: options.workload_image.clone(),
            #[cfg(any(test, feature = "testing"))]
            scripted_provider: options.scripted_provider,
            local_reasoning: options.local_reasoning,
            diagnostics,
            diagnostics_failed,
            history,
            history_legacy_present: options.history_legacy_present.unwrap_or_else(|| {
                options
                    .history
                    .as_ref()
                    .is_some_and(|directory| directory.join("session-store.json").is_file())
            }),
            #[cfg(any(test, feature = "testing"))]
            test_hold_requests: test_hold_requests_path(options.scripted_provider),
            sessions: Mutex::new(HashMap::new()),
            pending_creates: Mutex::new(0),
            next_request: AtomicU64::new(1),
            shutting_down: Arc::new(AtomicBool::new(false)),
            active: Arc::new(ActiveState::new()),
            forwarder_data: OnceLock::new(),
        }
    }

    fn session_plan(
        &self,
        session: SessionId,
        live_provider: bool,
        project_root: Option<String>,
        helpers: bool,
        task_views: bool,
    ) -> CreatePlan {
        CreatePlan {
            session,
            task_views,
            shutting_down: Arc::clone(&self.shutting_down),
            tools_settings: self.tools_settings.clone(),
            #[cfg(unix)]
            mutation_ownership: self.mutation_ownership.clone(),
            limits: self.limits,
            history: self.history.clone(),
            exploration_models: self.exploration_models.clone(),
            tools_root: self.tools_root.clone(),
            strict_tools: self.strict_tools,
            permission_mode: self.permission_mode,
            execution: self.execution,
            gateway_image: self.gateway_image.clone(),
            workload_image: self.workload_image.clone(),
            #[cfg(any(test, feature = "testing"))]
            scripted_provider: self.scripted_provider,
            live_provider,
            project_root,
            helpers,
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn tui_workspace_onboarding_requested() -> Result<bool, &'static str> {
    parse_tui_workspace_onboarding(
        std::env::var_os(nxa_config::TUI_WORKSPACE_ONBOARD_ENV).as_deref(),
    )
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn parse_tui_workspace_onboarding(value: Option<&std::ffi::OsStr>) -> Result<bool, &'static str> {
    match value {
        None => Ok(false),
        Some(value) if value.to_str() == Some("1") => Ok(true),
        Some(_) => Err("invalid TUI workspace onboarding intent"),
    }
}

/// Reads the TUI parent's internal shared-history environment. Direct
/// `nxa-headless --stdio` invocations carry none of these variables and keep
/// their existing local-only behavior. An unknown explicit value fails
/// startup instead of silently ignoring a parent request.
fn tui_history_source(
    history_requested: bool,
    workspace_root: Option<&Path>,
) -> Result<Option<nxa_session::SharedHistorySource>, &'static str> {
    let Some(source) = std::env::var_os(TUI_SESSION_SOURCE_ENV) else {
        return Ok(None);
    };
    let source = source
        .to_str()
        .ok_or("invalid TUI session source environment")?;
    match nxa_config::TuiSessionSource::parse(source) {
        Some(nxa_config::TuiSessionSource::Local) => return Ok(None),
        Some(nxa_config::TuiSessionSource::Shared) => {}
        None => return Err("invalid TUI session source environment"),
    }
    if !history_requested {
        return Ok(None);
    }
    let path = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        if path(TUI_SHARED_STORE_ENV).is_some()
            || path(TUI_SHARED_PROJECTS_ENV).is_some()
            || path(TUI_SHARED_DEFAULT_PROJECT_ENV).is_some()
        {
            return Err("explicit shared session paths are unavailable on Windows");
        }
        Ok(Some(nxa_session::SharedHistorySource::scoped(
            None,
            workspace_root,
            None,
            None,
        )))
    }
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        let shared = nxa_session::SharedHistorySource::scoped(
            path(TUI_SHARED_STORE_ENV),
            workspace_root,
            path(TUI_SHARED_PROJECTS_ENV),
            path(TUI_SHARED_DEFAULT_PROJECT_ENV),
        );
        Ok(Some(shared))
    }
}

fn canonical_tools_root_path(root: Option<&Path>) -> Option<PathBuf> {
    let root = root?;
    let canonical = std::fs::canonicalize(root).ok()?;
    canonical.is_dir().then_some(canonical)
}

#[cfg(not(unix))]
fn canonical_tools_root(root: Option<&Path>) -> Option<String> {
    let root = root?;
    std::fs::canonicalize(root)
        .ok()?
        .to_str()
        .map(str::to_owned)
}

/// Test-only: resolves the hold hook's release marker, only with
/// `--scripted-provider`.
#[cfg(any(test, feature = "testing"))]
fn test_hold_requests_path(scripted_provider: bool) -> Option<PathBuf> {
    if !scripted_provider {
        return None;
    }
    std::env::var_os("NXA_STDIO_TEST_HOLD_REQUESTS").map(PathBuf::from)
}

#[derive(Default)]
struct ActiveInner {
    // At most eight sessions. Lookup by either ID already requires a scan.
    active: Vec<(SessionId, RunId)>,
    /// One pending registration per session (`submit_lock` serializes them):
    /// `None` while admission runs, `Some(run)` if its terminal came first.
    pending: Vec<(SessionId, Option<RunId>)>,
}

impl ActiveInner {
    fn end_admission(&mut self, session: &SessionId) -> Option<RunId> {
        let index = self.pending.iter().position(|(id, _)| id == session)?;
        self.pending.swap_remove(index).1
    }
}

struct ActiveState {
    inner: Mutex<ActiveInner>,
    notify: tokio::sync::Notify,
}

impl ActiveState {
    fn new() -> Self {
        Self {
            inner: Mutex::new(ActiveInner::default()),
            notify: tokio::sync::Notify::new(),
        }
    }

    fn begin_admission(&self, session: &SessionId) {
        self.inner
            .lock()
            .expect("active state lockable")
            .pending
            .push((session.clone(), None));
    }

    fn abandon_admission(&self, session: &SessionId) {
        let mut inner = self.inner.lock().expect("active state lockable");
        inner.end_admission(session);
        drop(inner);
        self.notify.notify_waiters();
    }

    /// Registers an admitted run. Returns whether its terminal arrived early.
    fn register(&self, session: SessionId, run: RunId) -> bool {
        let mut inner = self.inner.lock().expect("active state lockable");
        let early = inner.end_admission(&session).as_ref() == Some(&run);
        if !early {
            inner.active.push((session, run));
        }
        drop(inner);
        self.notify.notify_waiters();
        early
    }

    fn finish(&self, session: &SessionId, run: &RunId) {
        let mut inner = self.inner.lock().expect("active state lockable");
        if let Some(index) = inner
            .active
            .iter()
            .position(|(id, active)| id == session && active == run)
        {
            inner.active.swap_remove(index);
        } else if let Some((_, early)) = inner.pending.iter_mut().find(|(id, _)| id == session) {
            *early = Some(run.clone());
        }
        drop(inner);
        self.notify.notify_waiters();
    }

    fn has_session(&self, session: &SessionId) -> bool {
        self.inner
            .lock()
            .expect("active state lockable")
            .active
            .iter()
            .any(|(active, _)| active == session)
    }

    fn snapshot(&self) -> Vec<(SessionId, RunId)> {
        self.inner
            .lock()
            .expect("active state lockable")
            .active
            .clone()
    }

    fn session_for_run(&self, run: &RunId) -> Option<SessionId> {
        self.inner
            .lock()
            .expect("active state lockable")
            .active
            .iter()
            .find_map(|(session, active)| (active == run).then(|| session.clone()))
    }
}

struct PendingState {
    ids: Mutex<HashSet<String>>,
    notify: tokio::sync::Notify,
}

impl PendingState {
    fn new() -> Self {
        Self {
            ids: Mutex::new(HashSet::new()),
            notify: tokio::sync::Notify::new(),
        }
    }

    fn insert(&self, id: &str) -> bool {
        let mut ids = self.ids.lock().expect("pending requests lockable");
        if ids.contains(id) {
            return false;
        }
        if ids.len() >= MAX_PENDING_REQUESTS {
            return false;
        }
        ids.insert(id.to_owned());
        true
    }

    fn contains(&self, id: &str) -> bool {
        self.ids
            .lock()
            .expect("pending requests lockable")
            .contains(id)
    }

    fn len(&self) -> usize {
        self.ids.lock().expect("pending requests lockable").len()
    }

    fn remove(&self, id: &str) {
        self.ids
            .lock()
            .expect("pending requests lockable")
            .remove(id);
        self.notify.notify_waiters();
    }

    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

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

fn spawn_writer(
    mut control: mpsc::Receiver<WriterMsg>,
    mut data: mpsc::Receiver<WriterMsg>,
    status: mpsc::UnboundedSender<WriterStatus>,
    writing: Arc<Mutex<Option<Instant>>>,
) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("nxa-stdio-writer".to_owned())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build();
            let result = match runtime {
                Ok(runtime) => runtime.block_on(async move {
                    let stdout = io::stdout();
                    let mut out = stdout.lock();
                    write_stdout(&mut control, &mut data, &writing, &mut out).await
                }),
                Err(error) => Err(io::Error::other(error)),
            };
            let _ = status.send(match result {
                Ok(()) => WriterStatus::Stopped,
                Err(error) => WriterStatus::WriteError(error),
            });
        })
        .expect("writer thread starts")
}

async fn write_stdout<W: Write>(
    control: &mut mpsc::Receiver<WriterMsg>,
    data: &mut mpsc::Receiver<WriterMsg>,
    writing: &Mutex<Option<Instant>>,
    out: &mut W,
) -> io::Result<()> {
    let mut control_open = true;
    let mut data_open = true;
    loop {
        if !control_open && !data_open {
            return Ok(());
        }
        let next = tokio::select! {
            biased;
            msg = control.recv(), if control_open => (true, msg),
            msg = data.recv(), if data_open => (false, msg),
        };
        let message = match next {
            (true, None) => {
                control_open = false;
                continue;
            }
            (false, None) => {
                data_open = false;
                continue;
            }
            (_, Some(message)) => message,
        };
        match message {
            WriterMsg::Frame(value) => write_one(writing, out, &value)?,
            WriterMsg::Barrier(ack) => {
                let _ = ack.send(());
            }
            WriterMsg::Stop => {
                // `shutdown` sends Stop only after it observes no active runs
                // and no pending requests, so every terminal event and reply
                // is already queued. The biased select above gives control
                // priority; drain data here instead of returning with a
                // terminal event stranded behind the control Stop.
                while let Ok(message) = data.try_recv() {
                    match message {
                        WriterMsg::Frame(value) => write_one(writing, out, &value)?,
                        WriterMsg::Barrier(ack) => {
                            let _ = ack.send(());
                        }
                        WriterMsg::Stop => {}
                    }
                }
                return Ok(());
            }
        }
    }
}

fn write_one<W: Write>(
    writing: &Mutex<Option<Instant>>,
    out: &mut W,
    value: &Value,
) -> io::Result<()> {
    *writing.lock().expect("stall state lockable") = Some(Instant::now());
    let written = write_frame(out, value);
    *writing.lock().expect("stall state lockable") = None;
    written.map_err(io::Error::other)
}

fn spawn_stall_watchdog(
    shared: Arc<Shared>,
    writing: Arc<Mutex<Option<Instant>>>,
    timeout: Duration,
    handle: tokio::runtime::Handle,
) -> thread::JoinHandle<()> {
    thread::Builder::new()
        .name("nxa-stdio-watchdog".to_owned())
        .spawn(move || {
            let poll = (timeout / 10).max(Duration::from_millis(10));
            loop {
                thread::sleep(poll);
                let stalled = writing
                    .lock()
                    .expect("stall state lockable")
                    .is_some_and(|started| started.elapsed() > timeout);
                if !stalled {
                    continue;
                }
                shared.shutting_down.store(true, Ordering::Release);
                #[cfg(all(
                    feature = "session-tasks-internal",
                    any(target_os = "macos", target_os = "linux")
                ))]
                request_close_task_owners(&shared);
                for (session, run) in shared.active.snapshot() {
                    if let Some(entry) = shared
                        .sessions
                        .lock()
                        .expect("sessions lockable")
                        .get(&session)
                    {
                        let runtime = entry.runtime.clone();
                        let request = RequestId::new(format!(
                            "req-stall-{}",
                            shared.next_request.fetch_add(1, Ordering::SeqCst)
                        ))
                        .expect("counter request id is valid");
                        handle.spawn(async move {
                            let _ = runtime.cancel(CancelCommand { request, run }).await;
                        });
                    }
                }
                thread::sleep(Duration::from_millis(100));
                // A closed or stalled stdout is a teardown path too: never
                // exit with an owned command process group still unreaped.
                #[cfg(all(
                    feature = "session-tasks-internal",
                    any(target_os = "macos", target_os = "linux")
                ))]
                close_task_owners(&shared);
                std::process::exit(1);
            }
        })
        .expect("watchdog thread starts")
}

async fn supervise(
    context: Context,
    inbound: &mut mpsc::Receiver<Inbound>,
    mut status: mpsc::UnboundedReceiver<WriterStatus>,
) -> i32 {
    loop {
        tokio::select! {
            message = inbound.recv() => {
                match message {
                    Some(Inbound::Frame(map)) => {
                        if process_frame(&context, map).await {
                            let code = shutdown(&context, SHUTDOWN_TIMEOUT, true).await;
                            return code;
                        }
                    }
                    Some(Inbound::Broken(error)) => {
                        send_control(&context, encode(&frame_error(error))).await;
                        let _ = shutdown(&context, SHUTDOWN_TIMEOUT, true).await;
                        return 3;
                    }
                    Some(Inbound::Eof) | None => {
                        let _ = shutdown(&context, SHUTDOWN_TIMEOUT, true).await;
                        return 0;
                    }
                }
            }
            message = status.recv() => {
                match message {
                    Some(WriterStatus::WriteError(error)) => {
                        write_stderr_line(&format!("nxa-headless: stdout write failed: {error}"));
                        let _ = shutdown(&context, SHUTDOWN_TIMEOUT, false).await;
                        return 1;
                    }
                    Some(WriterStatus::Stopped) | None => {
                        return 1;
                    }
                }
            }
        }
    }
}

/// Returns true when dispatch must stop after a protocol violation.
async fn process_frame(context: &Context, map: Map<String, Value>) -> bool {
    match nxa_wire::decode(map) {
        Ok(Frame::Request { id, op }) => {
            dispatch_request(context, id, Some(op)).await;
            false
        }
        Err(nxa_wire::DecodeError::UnknownOp { id }) => {
            dispatch_request(context, id, None).await;
            false
        }
        Err(_) => {
            send_control(
                context,
                encode(&Frame::ProtocolError {
                    code: "invalid-frame".to_owned(),
                    message: None,
                    supported: None,
                }),
            )
            .await;
            true
        }
        Ok(_) => {
            send_control(
                context,
                encode(&Frame::ProtocolError {
                    code: "invalid-frame".to_owned(),
                    message: None,
                    supported: None,
                }),
            )
            .await;
            true
        }
    }
}

async fn dispatch_request(context: &Context, id: String, op: Option<Op>) {
    if context.pending.contains(&id) {
        send_control(
            context,
            reply(
                &id,
                CommandReply::Rejected,
                Some(static_error(
                    ErrorCategory::InvalidInput,
                    "duplicate-request",
                    "request id is already in flight",
                    RetryGuidance::DoNotRetry,
                )),
                None,
            ),
        )
        .await;
        return;
    }
    if context.pending.len() >= MAX_PENDING_REQUESTS {
        send_control(
            context,
            reply(
                &id,
                CommandReply::Busy,
                Some(static_error(
                    ErrorCategory::ResourceLimit,
                    "too-many-requests",
                    "too many unanswered requests",
                    RetryGuidance::RetryAfterBackoff,
                )),
                None,
            ),
        )
        .await;
        return;
    }
    if !context.pending.insert(&id) {
        return;
    }
    let context_control = context.control.clone();
    let shared = Arc::clone(&context.shared);
    let pending = Arc::clone(&context.pending);
    let request_id = id.clone();
    tokio::spawn(async move {
        // Test-only hook: with `--scripted-provider`, hold the handler until
        // the marker named by `NXA_STDIO_TEST_HOLD_REQUESTS` exists so a test
        // can fill the pending-request bound deterministically.
        #[cfg(any(test, feature = "testing"))]
        if let Some(marker) = shared.test_hold_requests.clone() {
            wait_for_test_release(&marker).await;
        }
        let frame = match op {
            Some(op) => process_op(&shared, &request_id, op).await,
            None => reply(
                &request_id,
                CommandReply::Rejected,
                Some(static_error(
                    ErrorCategory::UnsupportedCapability,
                    "unsupported",
                    "request operation is not supported",
                    RetryGuidance::DoNotRetry,
                )),
                None,
            ),
        };
        let _ = context_control.send(WriterMsg::Frame(frame)).await;
        pending.remove(&request_id);
    });
}

/// Test-only bounded release wait for `NXA_STDIO_TEST_HOLD_REQUESTS`.
#[cfg(any(test, feature = "testing"))]
async fn wait_for_test_release(marker: &Path) {
    let deadline = Instant::now() + TEST_HOLD_TIMEOUT;
    while !marker.exists() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn process_op(shared: &Arc<Shared>, id: &str, op: Op) -> Value {
    match op {
        Op::SessionCreate {
            model,
            project_root,
            helpers,
        } => create_session(shared, id, model, project_root, helpers).await,
        Op::TaskSessionCreate {
            model,
            project_root,
            helpers,
        } => create_task_session(shared, id, model, project_root, helpers).await,
        Op::SessionClose { session } => close_session(shared, id, &session).await,
        Op::Submit {
            command,
            skill,
            model,
        } => submit(shared, id, command, skill, model).await,
        Op::Steer {
            session,
            run,
            request,
            text,
        } => steer(shared, id, &session, &run, request, &text).await,
        Op::Cancel(command) => {
            let Some((session, entry)) = session_for_run(shared, &command.run) else {
                return stale_reply(id, "run is unknown");
            };
            let _ = session;
            let response = entry.runtime.cancel(command).await;
            response_reply(id, response, None)
        }
        Op::Approve(command) => approval(shared, id, command, ApprovalKind::Approve).await,
        Op::ApproveSessionDirectory(command) => {
            approval(shared, id, command, ApprovalKind::ApproveDirectory).await
        }
        Op::Deny(command) => {
            let Some((_, entry)) = session_for_run(shared, &command.run) else {
                return stale_reply(id, "run is unknown");
            };
            let response = entry.runtime.deny(command).await;
            response_reply(id, response, None)
        }
        Op::Snapshot(command) => {
            let Some((_, entry)) = session_for_run(shared, &command.run) else {
                return stale_reply(id, "run is unknown");
            };
            let (response, snapshot) = entry.runtime.get_snapshot(command).await;
            let result = snapshot.as_ref().map(nxa_wire::encode_snapshot);
            response_reply(id, response, result)
        }
        Op::HistoryList { command, cursor } => history_list(shared, id, command, cursor).await,
        Op::HistoryRestore { target } => history_restore(shared, id, &target).await,
        Op::HistoryStatus => history_status(shared, id),
        Op::HistoryImport => history_import(shared, id).await,
        Op::HistoryDelete { target } => history_delete(shared, id, &target).await,
        Op::ConfigGet => config_get(shared, id),
        Op::ConfigReload => config_reload(shared, id),
        Op::ConfigRecordUse { model } => config_record_use(shared, id, &model),
        Op::ConfigSetShowReasoning { show } => config_set_show_reasoning(shared, id, show),
        Op::SkillsList => skills_list(shared, id),
        Op::SkillsPreview { skill } => skills_preview(shared, id, &skill),
        Op::DiagnosticsStatus => diagnostics_status(shared, id),
        Op::ProjectComplete { prefix, limit } => project_complete(shared, id, &prefix, limit),
        Op::TaskInspect {
            session,
            action,
            task_id,
            stream,
            offset,
        } => {
            task_inspect(
                shared,
                id,
                &session,
                &action,
                task_id.as_deref(),
                stream.as_deref(),
                offset,
            )
            .await
        }
    }
}

fn task_views_unavailable(id: &str) -> Value {
    reply(
        id,
        CommandReply::Rejected,
        Some(static_error(
            ErrorCategory::UnsupportedCapability,
            TASK_VIEWS_UNAVAILABLE_CODE,
            TASK_VIEWS_UNAVAILABLE_MESSAGE,
            RetryGuidance::DoNotRetry,
        )),
        None,
    )
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
fn task_request_invalid(id: &str, message: &'static str) -> Value {
    reply(
        id,
        CommandReply::Rejected,
        Some(static_error(
            ErrorCategory::InvalidInput,
            "invalid-task-request",
            message,
            RetryGuidance::DoNotRetry,
        )),
        None,
    )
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
        Err(SkillPreviewError::InvalidId) => reply(
            id,
            CommandReply::Rejected,
            Some(static_error(
                ErrorCategory::InvalidInput,
                "invalid-skill",
                "skill identity is invalid",
                RetryGuidance::DoNotRetry,
            )),
            None,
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

fn skills_unavailable(id: &str) -> Value {
    reply(
        id,
        CommandReply::Rejected,
        Some(static_error(
            ErrorCategory::StorageFailure,
            "skills-unavailable",
            "skills could not be read",
            RetryGuidance::DoNotRetry,
        )),
        None,
    )
}

/// Reports the child's shared runtime diagnostics sink state. A sink that
/// could not be opened at startup stays failed for the whole process.
fn diagnostics_status(shared: &Arc<Shared>, id: &str) -> Value {
    let write_failed = shared.diagnostics_failed
        || shared
            .diagnostics
            .as_ref()
            .is_some_and(nxa_session::diagnostics::DiagnosticLog::write_failed);
    reply(
        id,
        CommandReply::Accepted,
        None,
        Some(json!({ "write_failed": write_failed })),
    )
}

/// Completes an `@path` prefix beneath the child's canonical workspace root.
fn project_complete(shared: &Arc<Shared>, id: &str, prefix: &str, limit: usize) -> Value {
    let completion = match shared.workspace_root.as_deref() {
        Some(root) => {
            nxa_tools::project_complete::complete_project_paths(Path::new(root), prefix, limit)
        }
        None => nxa_tools::project_complete::ProjectCompletion::default(),
    };
    let completion = nxa_wire::ProjectCompletion {
        paths: completion.paths,
        truncated: completion.truncated,
    };
    reply(
        id,
        CommandReply::Accepted,
        None,
        Some(nxa_wire::encode_project_completion(&completion)),
    )
}

async fn create_session(
    shared: &Arc<Shared>,
    id: &str,
    model: Option<String>,
    project_root: Option<String>,
    helpers: bool,
) -> Value {
    create_session_with(shared, id, model, project_root, helpers, false).await
}

/// Only a new local development workspace session in an internal macOS/Linux
/// build may explicitly negotiate task views. Scripted, strict, container,
/// restored and older-peer sessions never acquire them.
#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
fn task_views_eligible(shared: &Shared) -> bool {
    #[cfg(any(test, feature = "testing"))]
    if shared.scripted_provider {
        return false;
    }
    !shared.strict_tools
        && shared.permission_mode == Some(PermissionMode::Development)
        && shared.execution == ExecutionMode::Local
        && shared
            .tools_root
            .as_deref()
            .is_some_and(|root| root.is_dir())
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

async fn create_session_with(
    shared: &Arc<Shared>,
    id: &str,
    model: Option<String>,
    project_root: Option<String>,
    helpers: bool,
    task_views: bool,
) -> Value {
    // Saved sessions outlive this child. A process-local counter can alias a
    // saved identity and prevent it from being restored after restart.
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        return create_failure(
            id,
            CreateFailure::internal("session identity could not be generated"),
        );
    }
    let session = SessionId::new(format!("sess-stdio-{:032x}", u128::from_be_bytes(bytes)))
        .expect("random session id is valid");
    let reservation = match SessionReservation::reserve(shared) {
        Some(reservation) => reservation,
        None => return session_limit_reply(id),
    };
    // A project opened before onboarding can receive a model on a later submit.
    let tools_available = shared.tools_root.is_some();
    #[cfg(any(test, feature = "testing"))]
    let tools_available = tools_available && !shared.scripted_provider;
    let live = model.is_some() || tools_available;
    let assembled = match assemble_session(
        shared,
        session.clone(),
        live,
        project_root,
        helpers,
        task_views,
    )
    .await
    {
        Ok(assembled) => assembled,
        Err(error) if task_views && error.category == ErrorCategory::UnsupportedCapability => {
            return task_views_unavailable(id);
        }
        Err(error) => return create_failure(id, error),
    };
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    let views_enabled = assembled.commands.is_some();
    #[cfg(not(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    )))]
    let views_enabled = false;
    if task_views && !views_enabled {
        return create_failure(
            id,
            CreateFailure::internal("task views could not be enabled"),
        );
    }
    let (writable, helpers) = (assembled.writable, assembled.helpers);
    if !reservation.commit(session.clone(), model.clone(), assembled) {
        if task_views && shared.shutting_down.load(Ordering::Acquire) {
            return task_views_unavailable(id);
        }
        return already_open_reply(id);
    }
    let mut result = json!({
        "session": session.as_str(),
        "model": model,
        "writable": writable,
        "helpers": helpers,
    });
    if task_views {
        result["task_views"] = json!(true);
    }
    reply(id, CommandReply::Accepted, None, Some(result))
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
fn task_id_is_valid(task_id: &str) -> bool {
    !task_id.is_empty()
        && task_id.len() <= MAX_TASK_ID_BYTES
        && !task_id.chars().any(char::is_control)
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
fn validate_task_request(
    action: &str,
    task_id: Option<&str>,
    stream: Option<&str>,
    offset: u64,
) -> Result<(), &'static str> {
    match action {
        "list" => {
            if task_id.is_some() || stream.is_some() || offset != 0 {
                return Err("invalid task arguments");
            }
        }
        "stop" => {
            if !task_id.is_some_and(task_id_is_valid) || stream.is_some() || offset != 0 {
                return Err("invalid task arguments");
            }
        }
        "output" => {
            if !task_id.is_some_and(task_id_is_valid) {
                return Err("invalid task arguments");
            }
            if !matches!(stream, None | Some("stdout" | "stderr")) {
                return Err("invalid task arguments");
            }
        }
        _ => return Err("invalid task action"),
    }
    Ok(())
}

#[cfg(all(
    feature = "session-tasks-internal",
    any(target_os = "macos", target_os = "linux")
))]
fn task_inspect_error(id: &str, message: &'static str) -> Value {
    match message {
        "unknown or expired task" => stale_reply(id, "task is unknown"),
        "invalid task action"
        | "invalid task arguments"
        | "missing task id"
        | "unexpected argument for task action"
        | "invalid stream"
        | "cursor beyond stream" => task_request_invalid(id, message),
        message if message == TASK_VIEWS_UNAVAILABLE_MESSAGE => task_views_unavailable(id),
        "session closed" | "inactive task scope" => task_views_unavailable(id),
        _ => reply(
            id,
            CommandReply::Rejected,
            Some(static_error(
                ErrorCategory::Internal,
                "task-inspect-failed",
                "task inspection failed",
                RetryGuidance::DoNotRetry,
            )),
            None,
        ),
    }
}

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

async fn assemble_session(
    shared: &Arc<Shared>,
    session: SessionId,
    live_provider: bool,
    project_root: Option<String>,
    helpers: bool,
    task_views: bool,
) -> Result<BuiltSession, CreateFailure> {
    let plan = shared.session_plan(session, live_provider, project_root, helpers, task_views);
    let runtime_handle = tokio::runtime::Handle::try_current().ok();
    let mut built = tokio::task::spawn_blocking(move || plan.build_with_handle(runtime_handle))
        .await
        .map_err(|_| CreateFailure::internal("session assembly failed"))??;
    if shared.local_reasoning {
        built.runtime.enable_local_reasoning();
    }
    if let Some(log) = &shared.diagnostics {
        built.runtime = built.runtime.with_diagnostic_writer(log.clone());
    }
    Ok(built)
}

// The forwarder channel is captured when the writer starts; these helpers
// keep `create_session` free of transport plumbing details.
impl Shared {
    fn data_clone_for_forwarder(&self) -> mpsc::Sender<WriterMsg> {
        self.forwarder_data
            .get()
            .expect("forwarder data channel is installed")
            .clone()
    }
}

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

impl CreateFailure {
    fn invalid(message: &'static str) -> Self {
        Self {
            category: ErrorCategory::InvalidInput,
            message,
        }
    }

    fn internal(message: &'static str) -> Self {
        Self {
            category: ErrorCategory::Internal,
            message,
        }
    }

    #[cfg(not(feature = "container"))]
    fn unavailable(message: &'static str) -> Self {
        Self {
            category: ErrorCategory::Unavailable,
            message,
        }
    }

    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    fn unsupported(message: &'static str) -> Self {
        Self {
            category: ErrorCategory::UnsupportedCapability,
            message,
        }
    }
}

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

fn submit_model_error(error: SessionBuildError) -> WireError {
    let (category, retry) = match error.kind() {
        SessionBuildErrorKind::CredentialUnavailable => {
            (ErrorCategory::Authentication, RetryGuidance::SafeToRetry)
        }
        _ => (ErrorCategory::InvalidInput, RetryGuidance::DoNotRetry),
    };
    static_error(category, "model-unavailable", error.message(), retry)
}

/// Resolves the requested model before acceptance. No run is started and no
/// binding is left behind when this fails.
fn prepare_live_run(
    config: &UserConfig,
    config_path: Option<&Path>,
    _project: Option<&Path>,
    provider_settings: &ProviderSettings,
    limits: &Limits,
    model: &str,
) -> Result<PreparedRun, WireError> {
    let provider_id = if nxa_config::presets::free_model(model).is_some() {
        nxa_config::presets::FREE.id
    } else {
        config
            .model(model)
            .ok_or_else(|| {
                static_error(
                    ErrorCategory::InvalidInput,
                    "model-unavailable",
                    "selected model is unknown",
                    RetryGuidance::DoNotRetry,
                )
            })?
            .provider
            .as_str()
    };
    let (adapter, binding) = prepare_provider(
        config,
        provider_id,
        Some(model),
        provider_settings,
        limits,
        |config, credential| {
            #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
            if config_path.is_none()
                && let Some(root) = _project
                && let nxa_config::CredentialRef::Stored { provider } = credential
            {
                return nxa_config::WindowsConfigStore::open_for_project(root)?
                    .resolve_stored(config, provider);
            }
            crate::resolve_credential(config, config_path, credential)
        },
    )
    .map_err(submit_model_error)?;
    let settings = adapter.context_management();
    let protocol = binding
        .as_ref()
        .map_or(ProtocolKind::ChatCompletions, |(profile, _)| {
            profile.protocol
        });
    let discovery = if adapter.supports_context_discovery() {
        binding.map(|(profile, entry)| {
            let cache_key = format!("{:?}", (&entry.provider, &entry.id, &profile.endpoint));
            DiscoveryPlan {
                cache_key,
                profile,
                model_name: entry.name.clone(),
                provider_settings: provider_settings.clone(),
            }
        })
    } else {
        None
    };
    Ok(PreparedRun {
        adapter: Arc::new(adapter),
        settings,
        discovery,
        protocol,
        parent: ParentSelection {
            config: config.clone(),
            config_path: config_path.map(Path::to_owned),
            provider_settings: provider_settings.clone(),
            active_model: model.to_owned(),
        },
    })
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

impl LiveRunProvider {
    fn new(allowed_models: Vec<String>) -> Self {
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
            state: Mutex::new(LiveRunState::default()),
            discovered_context: Arc::new(Mutex::new(HashMap::new())),
            protocol: AtomicU8::new(0),
            allowed_models,
        }
    }

    /// Stores a resolved binding unless a previous accepted run still owns an
    /// unconsumed one. Returns whether this submit owns the stored binding.
    fn prepare(&self, prepared: PreparedRun) -> bool {
        let protocol = prepared.protocol;
        let mut state = self.state.lock().expect("live provider lockable");
        if state.pending.is_some() {
            return false;
        }
        state.pending = Some(prepared);
        state.pending_run = None;
        self.protocol
            .store(protocol_code(protocol), Ordering::SeqCst);
        true
    }

    fn accept(&self, run: &RunId) {
        let mut state = self.state.lock().expect("live provider lockable");
        let parent = state.pending.as_ref().map(|pending| pending.parent.clone());
        if let Some(parent) = parent {
            state.pending_run = Some(run.clone());
            state.parents.insert(run.clone(), parent);
        }
    }

    fn discard(&self) {
        let mut state = self.state.lock().expect("live provider lockable");
        if state.pending_run.is_none() {
            state.pending = None;
        }
    }

    fn release(&self, run: &RunId) {
        let mut state = self.state.lock().expect("live provider lockable");
        state.active.remove(run);
        state.parents.remove(run);
        if state.pending_run.as_ref() == Some(run) {
            state.pending = None;
            state.pending_run = None;
        }
    }

    fn adapter_for_run(&self, run: &RunId) -> Option<Arc<OpenAiProvider>> {
        let mut state = self.state.lock().expect("live provider lockable");
        if let Some(adapter) = state.active.get(run) {
            return Some(Arc::clone(adapter));
        }
        let prepared = state.pending.take()?;
        state.pending_run = None;
        state.parents.insert(run.clone(), prepared.parent.clone());
        state
            .active
            .insert(run.clone(), Arc::clone(&prepared.adapter));
        Some(prepared.adapter)
    }

    fn run_turn(
        &self,
        request: &ModelRequest,
        context: &ProviderContext,
        sink: Option<&(dyn Fn(ProviderEvent) + Send + Sync)>,
        summary: bool,
    ) -> Vec<ProviderEvent> {
        let Some(adapter) = self.adapter_for_run(request.run()) else {
            return vec![ProviderEvent::Failed(
                AgentError::new(
                    ErrorCategory::InvalidInput,
                    NO_MODEL_MESSAGE,
                    RetryGuidance::DoNotRetry,
                )
                .expect("static no-model message builds"),
            )];
        };
        match (summary, sink) {
            (true, Some(sink)) => adapter.stream_summary_with_sink(request, context, sink),
            (true, None) => adapter.stream_summary(request, context),
            (false, Some(sink)) => adapter.stream_with_sink(request, context, sink),
            (false, None) => adapter.stream(request, context),
        }
    }
}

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

impl CreatePlan {
    fn build_with_handle(
        self,
        runtime_handle: Option<tokio::runtime::Handle>,
    ) -> Result<BuiltSession, CreateFailure> {
        let CreatePlan {
            session,
            task_views,
            shutting_down,
            tools_settings,
            #[cfg(unix)]
            mutation_ownership,
            limits,
            history,
            exploration_models,
            tools_root,
            strict_tools,
            permission_mode,
            execution,
            gateway_image: _gateway_image,
            workload_image: _workload_image,
            #[cfg(any(test, feature = "testing"))]
            scripted_provider,
            live_provider,
            project_root,
            helpers: requested_helpers,
        } = self;
        let project_root = match project_root {
            Some(requested)
                if history.is_some()
                    || (cfg!(all(
                        target_os = "windows",
                        target_arch = "x86_64",
                        target_env = "msvc"
                    )) && tools_root.is_some()) =>
            {
                #[cfg(unix)]
                let effective = tools_root
                    .clone()
                    .ok_or_else(|| CreateFailure::invalid("session workspace is unavailable"))?;
                #[cfg(not(unix))]
                let effective = canonical_tools_root_path(tools_root.as_deref())
                    .ok_or_else(|| CreateFailure::invalid("session workspace is unavailable"))?;
                let canonical = std::fs::canonicalize(&requested)
                    .map_err(|_| CreateFailure::invalid("session project root is unavailable"))?;
                let Some(canonical_text) = canonical.to_str() else {
                    return Err(CreateFailure::invalid(
                        "session project root does not match the workspace",
                    ));
                };
                if canonical != effective || !canonical.is_dir() {
                    return Err(CreateFailure::invalid(
                        "session project root does not match the workspace",
                    ));
                }
                Some(canonical_text.to_owned())
            }
            Some(requested) => Some(requested),
            None => None,
        };
        let (provider, live): (
            Arc<dyn ProviderPort + Send + Sync>,
            Option<Arc<LiveRunProvider>>,
        ) = match live_provider {
            true => {
                // Resolve the model at submit so picker changes apply to later runs.
                let live = Arc::new(LiveRunProvider::new(exploration_models.clone()));
                (live.clone(), Some(live))
            }
            #[cfg(any(test, feature = "testing"))]
            false if scripted_provider => (Arc::new(PerRunProvider::new()), None),
            false => (Arc::new(NoModelProvider::new()), None),
        };
        let mode = match execution {
            ExecutionMode::Container => {
                #[cfg(feature = "container")]
                {
                    let root = tools_root
                        .clone()
                        .ok_or_else(|| CreateFailure::invalid(CONTAINER_WORKSPACE_REQUIRED))?;
                    let gateway_image = _gateway_image
                        .clone()
                        .ok_or_else(|| CreateFailure::invalid(CONTAINER_IMAGES_REQUIRED))?;
                    let workload_image = _workload_image
                        .clone()
                        .ok_or_else(|| CreateFailure::invalid(CONTAINER_IMAGES_REQUIRED))?;
                    ToolsMode::Container {
                        root,
                        gateway_image,
                        workload_image,
                    }
                }
                #[cfg(not(feature = "container"))]
                {
                    return Err(CreateFailure::unavailable(CONTAINER_FEATURE_DISABLED));
                }
            }
            ExecutionMode::Local => {
                let disabled = !live_provider;
                #[cfg(any(test, feature = "testing"))]
                let disabled = scripted_provider || disabled;
                match (tools_root.as_deref(), permission_mode) {
                    #[cfg(unix)]
                    (Some(root), Some(PermissionMode::Unrestricted)) => ToolsMode::Unrestricted {
                        root: root.to_owned(),
                    },
                    #[cfg(not(unix))]
                    (Some(_), Some(PermissionMode::Unrestricted)) => {
                        return Err(CreateFailure::invalid(
                            "explicit unrestricted permission mode is unavailable on this platform",
                        ));
                    }
                    (Some(root), Some(PermissionMode::Strict)) => ToolsMode::RealFiles {
                        root: root.to_owned(),
                    },
                    (Some(root), Some(PermissionMode::Development)) => ToolsMode::Development {
                        root: root.to_owned(),
                    },
                    (Some(root), None) if strict_tools => ToolsMode::RealFiles {
                        root: root.to_owned(),
                    },
                    (Some(root), None) => ToolsMode::Development {
                        root: root.to_owned(),
                    },
                    (None, _) if disabled => ToolsMode::Disabled,
                    (None, _) => {
                        return Err(CreateFailure::invalid("session tools require --tools-root"));
                    }
                }
            }
        };
        let writable = !matches!(mode, ToolsMode::Disabled);
        #[allow(unused_mut)]
        let mut assembly = SessionAssembly::prepare(SessionToolsRequest {
            mode: &mode,
            project_root: project_root.as_deref().map(Path::new),
            settings: &tools_settings,
            #[cfg(unix)]
            mutation_ownership: Some(&mutation_ownership),
            #[cfg(all(
                target_os = "windows",
                target_arch = "x86_64",
                target_env = "msvc",
                feature = "windows-beta"
            ))]
            windows_beta: None,
            desktop_launcher: false,
        })?;
        #[cfg(all(
            feature = "session-tasks-internal",
            any(target_os = "macos", target_os = "linux")
        ))]
        let commands = if task_views {
            let root = assembly
                .workspace
                .as_deref()
                .ok_or_else(|| CreateFailure::unsupported(TASK_VIEWS_UNAVAILABLE_MESSAGE))?;
            let owner =
                nxa_tools::SessionTasks::new(session.clone(), root, tools_settings.network_access)
                    .map_err(|_| CreateFailure::unsupported(TASK_VIEWS_UNAVAILABLE_MESSAGE))?;
            let shutdown = Arc::clone(&shutting_down);
            let owner = owner.with_authorization(move || !shutdown.load(Ordering::Acquire));
            assembly
                .install_commands(&owner)
                .map_err(|_| CreateFailure::unsupported(TASK_VIEWS_UNAVAILABLE_MESSAGE))?;
            Some(owner)
        } else {
            None
        };
        #[cfg(not(all(
            feature = "session-tasks-internal",
            any(target_os = "macos", target_os = "linux")
        )))]
        let _ = (&session, task_views, &shutting_down);
        // Test-only hook, active only with `--scripted-provider` in fake mode:
        // the `eof-block` script calls this tool so a test can observe EOF
        // while a tool is still executing. Production configurations never
        // register it.
        #[cfg(any(test, feature = "testing"))]
        if scripted_provider && !live_provider && matches!(mode, ToolsMode::Disabled) {
            assembly.tools.extend(nxa_fakes::session_tools());
            assembly
                .tools
                .push(ToolRegistration::new(Arc::new(BlockingTestTool::new())));
        }
        #[cfg(all(test, unix))]
        let tools = assembly
            .tools
            .iter()
            .map(|tool| ToolRegistration::classified(Arc::clone(tool.port()), tool.access()))
            .collect::<Vec<_>>();
        let workspace = assembly.workspace.as_deref();
        let helpers = requested_helpers && live_provider && workspace.is_some();
        #[cfg(any(test, feature = "testing"))]
        let helpers = helpers && !scripted_provider;
        let (controls, helper_registration) = if helpers {
            let root = workspace
                .ok_or_else(|| CreateFailure::internal("helper project root is unavailable"))?;
            let reads = nxa_tools::project_read_tools(root, &tools_settings)
                .map_err(|_| CreateFailure::internal("helper tool wiring is invalid"))?;
            let handle = runtime_handle
                .ok_or_else(|| CreateFailure::internal("helper runtime is unavailable"))?;
            let live = live
                .as_ref()
                .ok_or_else(|| CreateFailure::internal("helper model binding is unavailable"))?;
            let live_handle: Arc<LiveRunProvider> = Arc::clone(live);
            let models: Arc<dyn nxa_bootstrap::delegation::ChildModels> = live_handle;
            let controls = nxa_bootstrap::delegation::Controls::new(handle, models, reads);
            // v1 Helpers are read-only project readers. A writable Helper
            // edit schema is never installed on this transport, including
            // under Unrestricted operator selection.
            let registration = HelperRegistration {
                tools: controls.registrations(),
                note: nxa_bootstrap::delegation::DELEGATION_NOTE,
                edit_schema: None,
            };
            (Some(controls), Some(registration))
        } else {
            (None, None)
        };
        let (runtime, streams) = assembly
            .build(limits, provider, history, "", helper_registration)
            .map_err(CreateFailure::from)?;
        #[cfg(all(
            feature = "session-tasks-internal",
            any(target_os = "macos", target_os = "linux")
        ))]
        if commands.is_some() {
            runtime.bind_commands(None);
        }
        if let Some(controls) = controls {
            controls.bind(&runtime);
        }
        Ok(BuiltSession {
            runtime,
            streams,
            live,
            writable,
            helpers,
            #[cfg(all(
                feature = "session-tasks-internal",
                any(target_os = "macos", target_os = "linux")
            ))]
            commands,
            #[cfg(all(test, unix))]
            tools,
        })
    }

    #[cfg(all(test, unix))]
    fn build(self) -> Result<BuiltSession, CreateFailure> {
        self.build_with_handle(None)
    }
}

fn create_failure(id: &str, error: CreateFailure) -> Value {
    reply(
        id,
        CommandReply::Rejected,
        Some(static_error(
            error.category,
            "session-create-failed",
            error.message,
            RetryGuidance::DoNotRetry,
        )),
        None,
    )
}

async fn forward_event(
    data: &mpsc::Sender<WriterMsg>,
    active: &ActiveState,
    live: Option<&LiveRunProvider>,
    session: &SessionId,
    event: RunEvent,
) -> bool {
    let terminal = event.is_terminal();
    let run = event.run().clone();
    let frame = encode(&Frame::Event(event));
    if data.send(WriterMsg::Frame(frame)).await.is_err() {
        return false;
    }
    if terminal {
        active.finish(session, &run);
        if let Some(live) = live {
            live.release(&run);
        }
    }
    true
}

fn spawn_forwarder(
    session: SessionId,
    mut streams: EventStreams,
    active: Arc<ActiveState>,
    data: mpsc::Sender<WriterMsg>,
    live: Option<Arc<LiveRunProvider>>,
) {
    tokio::spawn(async move {
        let live = live.as_deref();
        let mut control_open = true;
        let mut data_open = true;
        let mut consumer = OrderedEventConsumer::new(ORDERED_EVENT_BUFFER_CAPACITY);
        // At most one refused event is retained; the runtime's bounded
        // channels provide the remaining backpressure.
        let mut retry: Option<(bool, RunEvent)> = None;
        loop {
            while let Some(event) = consumer.peek_ready() {
                let event = event.clone();
                consumer.pop_ready();
                if !forward_event(&data, &active, live, &session, event).await {
                    return;
                }
            }
            if let Some((from_control, event)) = retry.take() {
                match consumer.enqueue(event) {
                    Ok(()) => continue,
                    Err(event) => retry = Some((from_control, *event)),
                }
            }
            if !control_open && !data_open {
                // The runtime is gone. Flush sorted retained events once so a
                // closing producer cannot strand a terminal behind a gap.
                for event in consumer.flush() {
                    if !forward_event(&data, &active, live, &session, event).await {
                        return;
                    }
                }
                if let Some((_, event)) = retry.take()
                    && consumer.enqueue(event).is_ok()
                {
                    for event in consumer.flush() {
                        if !forward_event(&data, &active, live, &session, event).await {
                            return;
                        }
                    }
                }
                return;
            }
            // Both runtime channels are FIFO. Only when read-ahead is full
            // can the missing predecessor be known to be on the other side.
            let pressured =
                retry.is_some() || consumer.pending_len() >= ORDERED_EVENT_BUFFER_CAPACITY;
            let missing_control = if pressured {
                let lowest_is_control = match (&retry, consumer.first_pending()) {
                    (Some((from_control, retry_event)), Some(pending)) => {
                        if retry_event.seq() < pending.seq() {
                            *from_control
                        } else {
                            is_control_payload(pending.payload())
                        }
                    }
                    (Some((from_control, _)), None) => *from_control,
                    (None, Some(pending)) => is_control_payload(pending.payload()),
                    (None, None) => false,
                };
                Some(!lowest_is_control)
            } else {
                None
            };
            let next = tokio::select! {
                biased;
                event = streams.control.recv(), if control_open && missing_control != Some(false) => (true, event),
                event = streams.data.recv(), if data_open && missing_control != Some(true) => (false, event),
                else => {
                    // The only permitted side is closed. Release retained
                    // events and re-evaluate without the reservation.
                    if let Some((_, event)) = retry.take() {
                        let _ = consumer.enqueue(event);
                    }
                    for event in consumer.flush() {
                        if !forward_event(&data, &active, live, &session, event).await {
                            return;
                        }
                    }
                    continue;
                }
            };
            let (from_control, event) = match next {
                (true, None) => {
                    control_open = false;
                    continue;
                }
                (false, None) => {
                    data_open = false;
                    continue;
                }
                (from_control, Some(event)) => (from_control, event),
            };
            if consumer.active_run() != Some(event.run()) {
                // A run cannot overlap its predecessor, so flush any retained
                // predecessor events before adopting the next run.
                for event in consumer.flush() {
                    if !forward_event(&data, &active, live, &session, event).await {
                        return;
                    }
                }
                consumer.adopt(event.run());
            }
            if let Err(event) = consumer.enqueue(event) {
                retry = Some((from_control, *event));
            }
        }
    });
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
        return reply(
            id,
            CommandReply::Rejected,
            Some(static_error(
                ErrorCategory::InvalidInput,
                "run-active",
                "session has an active run",
                RetryGuidance::DoNotRetry,
            )),
            None,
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

async fn steer(
    shared: &Arc<Shared>,
    id: &str,
    session: &SessionId,
    run: &RunId,
    request: RequestId,
    text: &str,
) -> Value {
    if text.is_empty() || text.len() > nxa_core::commands::MAX_INPUT_BYTES {
        return reply(
            id,
            CommandReply::Rejected,
            Some(static_error(
                ErrorCategory::InvalidInput,
                "invalid-steer-request",
                "steering input is invalid",
                RetryGuidance::DoNotRetry,
            )),
            None,
        );
    }
    // Ownership is exact: the active run must belong to this live session.
    if shared.active.session_for_run(run).as_ref() != Some(session) {
        return stale_reply(id, "run is unknown");
    }
    let entry = shared
        .sessions
        .lock()
        .expect("sessions lockable")
        .get(session)
        .cloned();
    let Some(entry) = entry else {
        return stale_reply(id, "session is unknown");
    };
    match entry.runtime.steer(run, request, text).await {
        Some(_receipt) => reply(id, CommandReply::Accepted, None, None),
        None => stale_reply(id, "the run no longer accepts steering"),
    }
}

async fn submit(
    shared: &Arc<Shared>,
    id: &str,
    command: SubmitCommand,
    skill: Option<String>,
    model: Option<String>,
) -> Value {
    let Some((entry, _lock)) = lock_session_entry(shared, &command.session).await else {
        return stale_reply(id, "session is unknown");
    };
    let run_model = model.or_else(|| entry.model.clone());
    let live_binding = match (entry.live_provider.as_ref(), run_model.as_deref()) {
        (Some(live), Some(requested)) => Some((live, requested)),
        // A scripted session without a live binding keeps its existing
        // provider even when the client sends an explicit model field.
        #[cfg(any(test, feature = "testing"))]
        (None, _) if shared.scripted_provider => None,
        _ => {
            return reply(
                id,
                CommandReply::Rejected,
                Some(static_error(
                    ErrorCategory::InvalidInput,
                    "no-model",
                    NO_MODEL_MESSAGE,
                    RetryGuidance::DoNotRetry,
                )),
                None,
            );
        }
    };
    let skill_body = match skill.as_deref() {
        None => None,
        Some(skill) => match load_skill(shared, skill) {
            Ok(body) => Some((skill.to_owned(), body)),
            Err(message) => {
                return reply(
                    id,
                    CommandReply::Rejected,
                    Some(static_error(
                        ErrorCategory::InvalidInput,
                        "skill-unavailable",
                        message,
                        RetryGuidance::DoNotRetry,
                    )),
                    None,
                );
            }
        },
    };
    let mut prepared_owned = false;
    if let Some((live, requested)) = live_binding {
        // Preparing another protocol changes adapter_identity. The submit
        // lock covers registration, but not the accepted run's later turns.
        if shared.active.has_session(&command.session) {
            return reply(id, CommandReply::Busy, None, None);
        }
        let prepared = {
            let state = shared.config.lock().expect("configuration lockable");
            prepare_live_run(
                &state.config,
                shared.config_path.as_deref(),
                shared.tools_root.as_deref(),
                &shared.provider_settings,
                &shared.limits,
                requested,
            )
        };
        match prepared {
            Ok(prepared) => {
                if !live.prepare(prepared) {
                    // The previous accepted run still owns its unconsumed
                    // binding until its terminal is forwarded. Admitting now
                    // could silently bind the new run to the wrong model.
                    return reply(id, CommandReply::Busy, None, None);
                }
                prepared_owned = true;
            }
            Err(error) => {
                return reply(id, CommandReply::Rejected, Some(error), None);
            }
        }
    }
    let session = command.session.clone();
    shared.active.begin_admission(&session);
    let response = match skill_body.as_ref() {
        Some((skill_id, body)) => {
            entry
                .runtime
                .submit_with_skill(command, skill_id, body)
                .await
        }
        None => entry.runtime.submit(command).await,
    };
    let mut result = None;
    if response.reply() == CommandReply::Accepted
        && let Some(run) = response.run()
    {
        if prepared_owned {
            live_accept(&entry, run);
        }
        *entry.last_run.lock().expect("last run lockable") = Some(run.clone());
        let ended_early = shared.active.register(session, run.clone());
        if ended_early {
            live_release(&entry, run);
        }
        result = Some(json!({ "run": run.as_str(), "model": run_model }));
    } else {
        shared.active.abandon_admission(&session);
        if prepared_owned {
            live_discard(&entry);
        }
    }
    response_reply(id, response, result)
}

fn live_accept(entry: &SessionEntry, run: &RunId) {
    if let Some(live) = &entry.live_provider {
        live.accept(run);
    }
}

fn live_discard(entry: &SessionEntry) {
    if let Some(live) = &entry.live_provider {
        live.discard();
    }
}

fn live_release(entry: &SessionEntry, run: &RunId) {
    if let Some(live) = &entry.live_provider {
        live.release(run);
    }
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

async fn approval(
    shared: &Arc<Shared>,
    id: &str,
    command: nxa_core::ApproveCommand,
    kind: ApprovalKind,
) -> Value {
    let Some((_, entry)) = session_for_run(shared, &command.run) else {
        return stale_reply(id, "run is unknown");
    };
    let response = match kind {
        ApprovalKind::Approve => entry.runtime.approve(command).await,
        ApprovalKind::ApproveDirectory => entry.runtime.approve_session_directory(command).await,
    };
    response_reply(id, response, None)
}

fn session_for_run(shared: &Arc<Shared>, run: &RunId) -> Option<(SessionId, Arc<SessionEntry>)> {
    let sessions = shared.sessions.lock().expect("sessions lockable");
    if let Some(session) = shared.active.session_for_run(run)
        && let Some(entry) = sessions.get(&session)
    {
        return Some((session, Arc::clone(entry)));
    }
    sessions
        .iter()
        .find(|(_, entry)| entry.last_run.lock().expect("last run lockable").as_ref() == Some(run))
        .map(|(session, entry)| (session.clone(), Arc::clone(entry)))
}

async fn history_list(
    shared: &Arc<Shared>,
    id: &str,
    command: ListSessionsCommand,
    cursor: Option<String>,
) -> Value {
    let Some(store) = shared.history.clone() else {
        return history_unavailable(id);
    };
    let request = command.request.clone();
    let limit = command.limit;
    if store.indexed() {
        let cursor = match cursor {
            Some(token) => match nxa_core::store::SessionCursor::decode(&token) {
                Some(cursor) => Some(cursor),
                None => return stale_reply(id, "invalid history cursor"),
            },
            None => None,
        };
        let page = match tokio::task::spawn_blocking(move || {
            store.list_page(cursor.as_ref(), limit)
        })
        .await
        {
            Ok(Ok(page)) => page,
            Ok(Err(error)) => return history_error_reply(id, Some(&error)),
            Err(_) => return history_failure(id),
        };
        let response = nxa_core::CommandResponse::new(request, CommandReply::Accepted, None)
            .with_sessions(page.sessions)
            .with_session_titles(page.titles);
        let mut result = nxa_wire::encode_command_response(&response);
        if let Some(next) = page.next {
            result["cursor"] = json!(next.encode())
        }
        return response_reply(id, response, Some(result));
    }
    let response = {
        let sessions = shared.sessions.lock().expect("sessions lockable");
        sessions.values().next().map(|entry| entry.runtime.clone())
    };
    let response = match response {
        Some(runtime) => {
            let (response, _) = runtime.handle(Command::ListSessions(command)).await;
            Some(response)
        }
        None => {
            let listed = tokio::task::spawn_blocking(move || store.session_listing(limit)).await;
            match listed {
                Ok(Ok(listing)) => Some(
                    nxa_core::CommandResponse::new(request, CommandReply::Accepted, None)
                        .with_session_listing(listing),
                ),
                Ok(Err(error)) => Some(
                    nxa_core::CommandResponse::new(request, CommandReply::Rejected, None)
                        .with_error(error),
                ),
                Err(_) => None,
            }
        }
    };
    match response {
        Some(response) => {
            let mut result = nxa_wire::encode_command_response(&response);
            if let Some(cursor) = cursor {
                result["cursor"] = json!(cursor);
            }
            response_reply(id, response, Some(result))
        }
        None => history_failure(id),
    }
}

async fn history_restore(shared: &Arc<Shared>, id: &str, target: &SessionId) -> Value {
    if shared.history.is_none() {
        return history_unavailable(id);
    }
    if shared
        .sessions
        .lock()
        .expect("sessions lockable")
        .contains_key(target)
    {
        return already_open_reply(id);
    }
    let reservation = match SessionReservation::reserve(shared) {
        Some(reservation) => reservation,
        None => return session_limit_reply(id),
    };
    // A restore has no default model. Wire the workspace's live provider so
    // a later explicit submit can choose one without resolving it on restore.
    let live_provider = shared.tools_root.is_some();
    #[cfg(any(test, feature = "testing"))]
    let live_provider = live_provider && !shared.scripted_provider;
    let assembled =
        match assemble_session(shared, target.clone(), live_provider, None, false, false).await {
            Ok(assembled) => assembled,
            Err(error) => return create_failure(id, error),
        };
    let request = RequestId::new(format!(
        "req-restore-{}",
        shared.next_request.fetch_add(1, Ordering::SeqCst)
    ))
    .expect("counter request id is valid");
    let response = restore_history(&assembled.runtime, request, target.clone()).await;
    if response.reply() != CommandReply::Accepted {
        return history_error_reply(id, response.error());
    }
    if !reservation.commit(target.clone(), None, assembled) {
        return already_open_reply(id);
    }
    history_restore_reply(id, target, &response)
}

fn history_restore_reply(
    id: &str,
    target: &SessionId,
    response: &nxa_core::CommandResponse,
) -> Value {
    let mut restored = nxa_wire::encode_command_response(response);
    // Size the envelope with the largest possible omission count. Only the
    // display suffix is frame-limited; the runtime keeps its own projection.
    let history = response.restored_history();
    let omitted = response.restored_omitted_items();
    let mut items = if history.is_empty() {
        Vec::new()
    } else {
        restored["restored_omitted_items"] = json!(omitted + history.len());
        std::mem::take(
            restored["restored_history"]
                .as_array_mut()
                .expect("encoded history"),
        )
    };
    let mut frame = reply(
        id,
        CommandReply::Accepted,
        None,
        Some(json!({
            "session": target.as_str(),
            "restored": restored,
        })),
    );
    if items.is_empty() {
        return frame;
    }
    let mut bytes = frame.to_string().len() + 1; // terminating newline
    let mut start = items.len();
    for (index, item) in items.iter().enumerate().rev() {
        bytes += item.to_string().len() + usize::from(index + 1 < items.len());
        if bytes > nxa_wire::MAX_FRAME_BYTES {
            break;
        }
        if history[index].starts_exchange() {
            start = index;
        }
    }
    items.drain(..start);
    let restored = &mut frame["result"]["restored"];
    restored["restored_history"] = Value::Array(items);
    restored["restored_omitted_items"] = json!(omitted + start);
    frame
}

fn history_status(shared: &Arc<Shared>, id: &str) -> Value {
    if shared.history.is_none() {
        return history_unavailable(id);
    }
    reply(
        id,
        CommandReply::Accepted,
        None,
        Some(json!({ "legacy_present": shared.history_legacy_present })),
    )
}

fn already_open_reply(id: &str) -> Value {
    reply(
        id,
        CommandReply::Rejected,
        Some(static_error(
            ErrorCategory::InvalidInput,
            "already-open",
            "session is already open",
            RetryGuidance::DoNotRetry,
        )),
        None,
    )
}

async fn history_import(shared: &Arc<Shared>, id: &str) -> Value {
    if shared.history.is_none() {
        return history_unavailable(id);
    }
    reply(
        id,
        CommandReply::Rejected,
        Some(static_error(
            ErrorCategory::UnsupportedCapability,
            "migration-required",
            "unified history does not support legacy import",
            RetryGuidance::DoNotRetry,
        )),
        None,
    )
}

async fn history_delete(shared: &Arc<Shared>, id: &str, target: &SessionId) -> Value {
    let Some(store) = shared.history.clone() else {
        return history_unavailable(id);
    };
    let target = target.clone();
    match tokio::task::spawn_blocking(move || store.delete_session(&target)).await {
        Ok(Ok(())) => reply(id, CommandReply::Accepted, None, None),
        Ok(Err(error)) => history_error_reply(id, Some(&error)),
        Err(_) => history_failure(id),
    }
}

fn history_unavailable(id: &str) -> Value {
    reply(
        id,
        CommandReply::Rejected,
        Some(static_error(
            ErrorCategory::UnsupportedCapability,
            "history-unavailable",
            "history is not enabled",
            RetryGuidance::DoNotRetry,
        )),
        None,
    )
}

fn history_failure(id: &str) -> Value {
    reply(
        id,
        CommandReply::Rejected,
        Some(static_error(
            ErrorCategory::StorageFailure,
            "history-unavailable",
            "history operation failed",
            RetryGuidance::DoNotRetry,
        )),
        None,
    )
}

fn history_error_reply(id: &str, error: Option<&AgentError>) -> Value {
    let Some(error) = error else {
        return history_failure(id);
    };
    if error.category() == ErrorCategory::InvalidInput {
        return stale_reply(id, "saved session is unknown");
    }
    let code = match error.category() {
        ErrorCategory::ResourceLimit => "session-limit",
        _ if error.retry() == nxa_core::RetryGuidance::RetryAfterBackoff => "session-busy",
        _ => "history-unavailable",
    };
    reply(
        id,
        CommandReply::Rejected,
        Some(WireError::from_agent_error(error).with_code(code)),
        None,
    )
}

/// Failure classes for a configuration mutation. `UnknownModel` leaves the
/// document unchanged; `SaveFailed` keeps the validated in-memory change.
enum ConfigApplyError {
    UnknownModel,
    SaveFailed,
}

/// The safe view a terminal client receives. Only presentation identities and
/// preferences are copied: never a credential value, reference, or endpoint.
fn config_snapshot(state: &ConfigState) -> nxa_wire::ConfigSnapshot {
    nxa_wire::ConfigSnapshot {
        models: state
            .config
            .models()
            .iter()
            .map(|entry| nxa_wire::ConfigModel {
                id: entry.id.clone(),
                provider: entry.provider.clone(),
                name: entry.name.clone(),
                context_window_tokens: entry.context_window_tokens,
                max_output_tokens: entry.max_output_tokens,
                task_reasoning_effort: entry.task_reasoning_effort.map(|e| e.as_str().to_owned()),
            })
            .collect(),
        providers: state
            .config
            .providers()
            .iter()
            .map(|profile| nxa_wire::ConfigProvider {
                id: profile.id.clone(),
                display_name: profile.display_name.clone(),
                enabled: profile.enabled,
            })
            .collect(),
        favourites: state.config.favourites().to_vec(),
        recent: state.config.recent().to_vec(),
        modes: state
            .config
            .modes()
            .iter()
            .map(|mode| nxa_wire::ConfigMode {
                id: mode.id.clone(),
                label: mode.label.clone(),
                read_only: mode.read_only,
            })
            .collect(),
        default_mode: state.config.default_mode().map(str::to_owned),
        show_reasoning: state.config.show_reasoning(),
        revision: state.revision,
    }
}

fn config_reply(
    id: &str,
    state: &ConfigState,
    outcome: CommandReply,
    error: Option<WireError>,
) -> Value {
    reply(
        id,
        outcome,
        error,
        Some(nxa_wire::encode_config_snapshot(&config_snapshot(state))),
    )
}

fn config_get(shared: &Arc<Shared>, id: &str) -> Value {
    let state = shared.config.lock().expect("configuration lockable");
    config_reply(id, &state, CommandReply::Accepted, None)
}

fn config_reload(shared: &Arc<Shared>, id: &str) -> Value {
    let mut state = shared.config.lock().expect("configuration lockable");
    let loaded = match &shared.config_path {
        Some(path) => nxa_config::load(path),
        #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
        None if shared.tools_root.is_some() => nxa_config::WindowsConfigStore::open_for_project(
            shared.tools_root.as_deref().expect("checked project"),
        )
        .and_then(|store| store.load()),
        None => Ok(None),
    };
    let Ok(Some(config)) = loaded else {
        return config_reply(
            id,
            &state,
            CommandReply::Rejected,
            Some(static_error(
                ErrorCategory::StorageFailure,
                "config-reload-failed",
                "configuration could not be reloaded",
                RetryGuidance::DoNotRetry,
            )),
        );
    };
    if config != state.config {
        state.config = config;
        state.revision += 1;
    }
    config_reply(id, &state, CommandReply::Accepted, None)
}

fn config_record_use(shared: &Arc<Shared>, id: &str, model: &str) -> Value {
    edit_config(shared, id, |config| config.record_use(model))
}

fn config_set_show_reasoning(shared: &Arc<Shared>, id: &str, show: bool) -> Value {
    edit_config(shared, id, |config| {
        config.set_show_reasoning(show);
        Ok(())
    })
}

fn edit_config(
    shared: &Arc<Shared>,
    id: &str,
    edit: impl Fn(&mut UserConfig) -> Result<(), ConfigError>,
) -> Value {
    let mut state = shared.config.lock().expect("configuration lockable");
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    let save_project_config = shared.config_path.is_none();
    #[cfg(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc",
        any(test, feature = "testing")
    ))]
    let save_project_config = save_project_config && !shared.scripted_provider;
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    if save_project_config && let Some(root) = &shared.tools_root {
        let mut next = state.config.clone();
        let outcome = edit(&mut next)
            .map_err(|_| ConfigApplyError::UnknownModel)
            .and_then(|()| {
                if next != state.config {
                    nxa_config::WindowsConfigStore::open_for_project(root)
                        .and_then(|store| store.update(&state.config, &next, None))
                        .map_err(|_| ConfigApplyError::SaveFailed)?;
                    state.config = next;
                    state.revision += 1;
                }
                Ok(())
            });
        return config_change_reply(id, &state, outcome);
    }
    let outcome = change_config(&mut state, shared.config_path.as_deref(), edit);
    config_change_reply(id, &state, outcome)
}

fn config_change_reply(
    id: &str,
    state: &ConfigState,
    outcome: Result<(), ConfigApplyError>,
) -> Value {
    match outcome {
        Ok(()) => config_reply(id, state, CommandReply::Accepted, None),
        Err(ConfigApplyError::UnknownModel) => config_reply(
            id,
            state,
            CommandReply::Rejected,
            Some(static_error(
                ErrorCategory::InvalidInput,
                "unknown-model",
                "selected model is unknown",
                RetryGuidance::DoNotRetry,
            )),
        ),
        Err(ConfigApplyError::SaveFailed) => config_reply(
            id,
            state,
            CommandReply::Rejected,
            Some(static_error(
                ErrorCategory::StorageFailure,
                "config-save-failed",
                "configuration could not be saved",
                RetryGuidance::DoNotRetry,
            )),
        ),
    }
}

/// Applies one validated change under the document lock. With a path, the D4
/// update re-reads the latest file, applies the change, and saves atomically
/// so a concurrent external edit survives. A save-stage failure keeps the
/// edited in-memory document, matching the in-process TUI. A lock failure also
/// keeps the validated change in memory, because the document is still
/// readable but cannot be written.
fn change_config(
    state: &mut ConfigState,
    path: Option<&Path>,
    edit: impl Fn(&mut UserConfig) -> Result<(), ConfigError>,
) -> Result<(), ConfigApplyError> {
    let before = state.config.clone();
    let result = match path {
        None => edit(&mut state.config).map_err(|_| ConfigApplyError::UnknownModel),
        Some(path) => {
            // Validate against a copy first: a lock failure never reaches the
            // edit closure, yet the caller still observes the accepted change.
            let mut validated = state.config.clone();
            if edit(&mut validated).is_err() {
                return Err(ConfigApplyError::UnknownModel);
            }
            match nxa_config::update(path, &mut state.config, edit) {
                Ok(()) => Ok(()),
                Err(UpdateError::Edit(_)) => Err(ConfigApplyError::UnknownModel),
                Err(UpdateError::Save(_) | UpdateError::Load(_)) => {
                    Err(ConfigApplyError::SaveFailed)
                }
                Err(UpdateError::Lock(_)) => {
                    state.config = validated;
                    Err(ConfigApplyError::SaveFailed)
                }
            }
        }
    };
    if state.config != before {
        state.revision += 1;
    }
    result
}

fn stale_reply(id: &str, message: &'static str) -> Value {
    reply(
        id,
        CommandReply::StaleOrUnknownTarget,
        Some(static_error(
            ErrorCategory::InvalidInput,
            "unknown-target",
            message,
            RetryGuidance::DoNotRetry,
        )),
        None,
    )
}

fn response_reply(id: &str, response: nxa_core::CommandResponse, result: Option<Value>) -> Value {
    let result = if response.reply() == CommandReply::Accepted {
        result
    } else {
        None
    };
    reply(
        id,
        response.reply(),
        response.error().map(WireError::from_agent_error),
        result,
    )
}

fn reply(id: &str, reply: CommandReply, error: Option<WireError>, result: Option<Value>) -> Value {
    encode(&Frame::Reply {
        id: id.to_owned(),
        reply,
        error,
        result,
    })
}

fn static_error(
    category: ErrorCategory,
    code: &'static str,
    message: &'static str,
    retry: RetryGuidance,
) -> WireError {
    WireError {
        category,
        code: code.to_owned(),
        message: Some(message.to_owned()),
        retry,
    }
}

async fn send_control(context: &Context, value: Value) {
    let _ = context.control.send(WriterMsg::Frame(value)).await;
}

impl Shared {
    fn capture_forwarder_channels(&self, data: mpsc::Sender<WriterMsg>) {
        let _ = self.forwarder_data.set(data);
    }

    fn cancel_one(&self, session: &SessionId, run: &RunId) {
        if let Some(entry) = self
            .sessions
            .lock()
            .expect("sessions lockable")
            .get(session)
            .cloned()
        {
            let request = RequestId::new(format!(
                "req-shutdown-{}",
                self.next_request.fetch_add(1, Ordering::SeqCst)
            ))
            .expect("counter request id is valid");
            let runtime = entry.runtime.clone();
            let run = run.clone();
            tokio::spawn(async move {
                let _ = runtime.cancel(CancelCommand { request, run }).await;
            });
        }
    }
}

async fn shutdown(context: &Context, budget: Duration, wait_for_delivery: bool) -> i32 {
    context.shared.shutting_down.store(true, Ordering::Release);
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    request_close_task_owners(&context.shared);
    // The active-run snapshot excludes Helpers whose parent already ended.
    for entry in context
        .shared
        .sessions
        .lock()
        .expect("sessions lockable")
        .values()
    {
        entry.runtime.stop_explorations();
    }
    if wait_for_delivery {
        let deadline = Instant::now() + budget;
        loop {
            let active_notify = context.shared.active.notify.notified();
            let pending_notify = context.pending.notify.notified();
            let active = context.shared.active.snapshot();
            if active.is_empty() && context.pending.is_empty() {
                break;
            }
            for (session, run) in &active {
                context.shared.cancel_one(session, run);
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            tokio::select! {
                () = active_notify => {}
                () = pending_notify => {}
                () = tokio::time::sleep(remaining) => break,
            }
        }
    } else {
        for (session, run) in context.shared.active.snapshot() {
            context.shared.cancel_one(&session, &run);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // EOF, framing loss and stdout failure all release ownership here. Stop
    // admission and wait for every owned command process group before exit.
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    {
        let shared = Arc::clone(&context.shared);
        let _ = tokio::task::spawn_blocking(move || close_task_owners(&shared)).await;
    }

    let (ack_tx, ack_rx) = oneshot::channel();
    if context
        .control
        .send(WriterMsg::Barrier(ack_tx))
        .await
        .is_ok()
    {
        let _ = tokio::time::timeout(Duration::from_secs(1), ack_rx).await;
    }
    let _ = context.control.send(WriterMsg::Stop).await;
    0
}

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
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn sessions_share_process_local_mutation_ownership() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "nxa-stdio-ownership-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let workspace = std::fs::canonicalize(&workspace).unwrap();
        std::fs::write(workspace.join("front.txt"), "before").unwrap();
        std::fs::write(workspace.join("back.txt"), "before").unwrap();
        let base = root.join("base.json");
        std::fs::write(&base, br#"{"revision":1}"#).unwrap();
        let options = Options {
            config: Some(
                root.join("missing-config.json")
                    .to_string_lossy()
                    .into_owned(),
            ),
            base_config: Some(base),
            tools_root: Some(workspace.clone()),
            scripted_provider: true,
            ..Options::default()
        };
        let loaded = load_configuration(&options).expect("test configuration loads");
        let shared = Shared::new(loaded, &options, None, None, false);
        let first = match shared
            .session_plan(
                SessionId::new("sess-ownership-first").expect("test session id"),
                false,
                None,
                false,
                false,
            )
            .build()
        {
            Ok(session) => session,
            Err(failure) => panic!("first session builds: {}", failure.message),
        };
        let second = match shared
            .session_plan(
                SessionId::new("sess-ownership-second").expect("test session id"),
                false,
                None,
                false,
                false,
            )
            .build()
        {
            Ok(session) => session,
            Err(failure) => panic!("second session builds: {}", failure.message),
        };
        let owner = nxa_tools::EditProject::bind(&workspace, shared.mutation_ownership.clone())
            .expect("owner binds to the shared table");
        let helper_context = nxa_core::ToolContext::new(
            4096,
            Duration::ZERO,
            false,
            nxa_core::ApprovedScope::new("helper:patch").expect("helper scope"),
        )
        .expect("helper context");
        let (_, lease) = owner
            .prepare(&["front.txt"], &helper_context)
            .expect("lease prepares");
        lease
            .activate(Instant::now() + Duration::from_secs(5))
            .expect("held claim activates");

        let invoke = |session: &BuiltSession, file: &str, content: &str, cancelled: bool| {
            let tool = session
                .tools
                .iter()
                .find(|tool| tool.port().describe().id().name() == "host_write")
                .expect("host_write tool");
            let target = workspace.join(file);
            let scope = format!("path:{}", target.display());
            let context = nxa_core::ToolContext::new(
                4096,
                Duration::ZERO,
                cancelled,
                nxa_core::ApprovedScope::new(scope).expect("path scope"),
            )
            .expect("tool context");
            let call = nxa_core::ToolCall::new(
                RunId::new("run-ownership").unwrap(),
                nxa_core::TurnId::new("turn-ownership").unwrap(),
                nxa_core::CallId::new("call-ownership").unwrap(),
                ToolId::new("host_write", M0_REVISION).unwrap(),
                nxa_core::NormalizedArgs::new(
                    json!({"path": file, "content": content}).to_string(),
                )
                .unwrap(),
            );
            tool.port().execute(&call, &context)
        };

        // The held lease belongs to the same process-local table used by both
        // independently assembled sessions.
        for session in [&first, &second] {
            let outcome = invoke(session, "front.txt", "blocked", false);
            assert_eq!(outcome.status(), ExecutionStatus::Denied);
        }
        assert_eq!(
            std::fs::read_to_string(workspace.join("front.txt")).unwrap(),
            "before"
        );

        // A disjoint target remains available while the claim is held.
        let disjoint = invoke(&second, "back.txt", "back-session", false);
        assert_eq!(disjoint.status(), ExecutionStatus::Succeeded);
        assert_eq!(
            std::fs::read_to_string(workspace.join("back.txt")).unwrap(),
            "back-session"
        );

        // A cancelled call neither writes nor leaves a claim behind.
        let cancelled = invoke(&second, "cancelled.txt", "never", true);
        assert_eq!(cancelled.status(), ExecutionStatus::Cancelled);
        assert!(!workspace.join("cancelled.txt").exists());
        let reused = invoke(&second, "cancelled.txt", "reused", false);
        assert_eq!(reused.status(), ExecutionStatus::Succeeded);
        assert_eq!(
            std::fs::read_to_string(workspace.join("cancelled.txt")).unwrap(),
            "reused"
        );

        // Revoking the holder releases the entry for both sessions.
        lease.revoke();
        let after_drain = invoke(&first, "front.txt", "first-after-drain", false);
        assert_eq!(after_drain.status(), ExecutionStatus::Succeeded);
        let second_after_drain = invoke(&second, "front.txt", "second-after-drain", false);
        assert_eq!(second_after_drain.status(), ExecutionStatus::Succeeded);
        assert_eq!(
            std::fs::read_to_string(workspace.join("front.txt")).unwrap(),
            "second-after-drain"
        );
    }

    /// The control channel is drained with priority. A `Stop` queued behind a
    /// terminal event must not cause the writer to exit before writing the
    /// already-queued data frame.
    #[test]
    fn queued_data_is_written_before_a_control_stop() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("test runtime builds");
        runtime.block_on(async {
            let (control_tx, mut control) = mpsc::channel::<WriterMsg>(4);
            let (data_tx, mut data) = mpsc::channel::<WriterMsg>(4);
            let terminal = json!({"kind": "event", "seq": 7, "payload": {"type": "run-finished"}});
            data_tx
                .send(WriterMsg::Frame(terminal))
                .await
                .expect("data queue accepts the terminal");
            // Both channels are ready when the writer first polls; the biased
            // select prefers control, so `Stop` must still flush `data`.
            control_tx
                .send(WriterMsg::Stop)
                .await
                .expect("control queue accepts stop");
            let writing = Mutex::new(None);
            let mut output = Vec::new();
            write_stdout(&mut control, &mut data, &writing, &mut output)
                .await
                .expect("writer succeeds");
            let text = String::from_utf8(output).expect("frames are UTF-8");
            assert!(
                text.contains("\"seq\":7") && text.contains("run-finished"),
                "queued terminal must be written before the writer stops: {text:?}"
            );
        });
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn workspace_onboarding_intent_requires_the_explicit_tui_value() {
        use std::ffi::OsStr;

        assert_eq!(parse_tui_workspace_onboarding(None), Ok(false));
        assert_eq!(
            parse_tui_workspace_onboarding(Some(OsStr::new("1"))),
            Ok(true)
        );
        for invalid in ["", "0", "true", "shared", " 1", "1 "] {
            assert_eq!(
                parse_tui_workspace_onboarding(Some(OsStr::new(invalid))),
                Err("invalid TUI workspace onboarding intent"),
                "value {invalid:?}"
            );
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn onboarding_requires_interactive_intent_and_a_source() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "nxa-stdio-onboard-test-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let catalog = root.join("projects.json");
        let store = root.join("sessions");
        let local_store = root.join("local-sessions");
        let source = || {
            nxa_session::SharedHistorySource::scoped(
                Some(store.clone()),
                Some(&workspace),
                Some(catalog.clone()),
                None,
            )
        };

        let refused = open_workspace_history(Some(&store), Some(source()), false, None);
        assert!(refused.is_err());
        assert!(
            !catalog.exists(),
            "a direct Headless start never registers a project"
        );

        let local = open_workspace_history(Some(&local_store), None, true, None).unwrap();
        assert!(
            !local.added,
            "a launch without a shared source registers nothing"
        );
        assert!(!catalog.exists());
        drop(local);

        let first = open_workspace_history(Some(&store), Some(source()), true, None).unwrap();
        assert!(
            first.added,
            "the TUI launch registers a fresh workspace once"
        );
        assert!(catalog.exists());
        drop(first);
        let second = open_workspace_history(Some(&store), Some(source()), true, None).unwrap();
        assert!(!second.added, "reopening reuses the existing catalog entry");
        drop(second);
        let _ = std::fs::remove_dir_all(root);
    }

    struct TestRoot(PathBuf);

    impl Drop for TestRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn test_shared_with_config(
        config: Option<Value>,
    ) -> (Arc<Shared>, mpsc::Receiver<WriterMsg>, TestRoot) {
        static NEXT_TEST: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "nxa-stdio-session-{}-{}",
            std::process::id(),
            NEXT_TEST.fetch_add(1, Ordering::SeqCst)
        ));
        let cleanup = TestRoot(root.clone());
        std::fs::create_dir_all(&root).unwrap();
        let base = root.join("base.json");
        std::fs::write(&base, br#"{"revision":1}"#).unwrap();
        let config = match config {
            Some(document) => {
                let path = root.join("config.json");
                std::fs::write(
                    &path,
                    serde_json::to_vec(&document).expect("config encodes"),
                )
                .expect("config writes");
                std::fs::write(root.join("credentials.json"), br#"{"mock":"test-key"}"#)
                    .expect("credentials write");
                Some(path.to_string_lossy().into_owned())
            }
            None => Some(
                root.join("missing-config.json")
                    .to_string_lossy()
                    .into_owned(),
            ),
        };
        let options = Options {
            config,
            base_config: Some(base),
            scripted_provider: true,
            ..Options::default()
        };
        let loaded = load_configuration(&options).expect("test configuration loads");
        let shared = Shared::new(loaded, &options, None, None, false);
        let (data, receiver) = mpsc::channel(64);
        shared
            .forwarder_data
            .set(data)
            .expect("forwarder channel installs");
        (Arc::new(shared), receiver, cleanup)
    }

    fn test_shared() -> (Arc<Shared>, mpsc::Receiver<WriterMsg>) {
        let (shared, receiver, cleanup) = test_shared_with_config(None);
        drop(cleanup);
        (shared, receiver)
    }

    async fn create_test_session(shared: &Arc<Shared>) -> SessionId {
        let reply = create_session(shared, "create-test", None, None, false).await;
        assert_eq!(reply["reply"], "accepted", "{reply:?}");
        let id = reply["result"]["session"].as_str().expect("session id");
        SessionId::new(id).expect("valid session id")
    }

    async fn cancel_and_wait(shared: &Arc<Shared>, session: &SessionId, run: &str) {
        let entry = shared
            .sessions
            .lock()
            .expect("sessions lockable")
            .get(session)
            .cloned()
            .expect("session remains open");
        let response = entry
            .runtime
            .cancel(CancelCommand {
                request: RequestId::new("req-test-cancel").expect("request id"),
                run: RunId::new(run).expect("run id"),
            })
            .await;
        assert_eq!(response.reply(), CommandReply::Accepted);
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let notified = shared.active.notify.notified();
                if shared.active.snapshot().is_empty() {
                    break;
                }
                notified.await;
            }
        })
        .await
        .expect("cancelled run reaches its terminal");
    }

    #[test]
    fn active_retention_is_bounded_and_tracks_both_terminal_orders() {
        let active = ActiveState::new();
        let session = SessionId::new("sess-retention").expect("session id");
        let normal = RunId::new("run-normal").expect("run id");
        active.begin_admission(&session);
        assert!(!active.register(session.clone(), normal.clone()));
        active.finish(&session, &normal);
        {
            let inner = active.inner.lock().expect("active state lockable");
            assert!(inner.active.is_empty());
            assert!(inner.pending.is_empty());
        }

        let early = RunId::new("run-early").expect("run id");
        active.begin_admission(&session);
        active.finish(&session, &early);
        {
            let inner = active.inner.lock().expect("active state lockable");
            assert_eq!(inner.pending, [(session.clone(), Some(early.clone()))]);
        }
        assert!(active.register(session.clone(), early));
        assert!(active.snapshot().is_empty());
        {
            let inner = active.inner.lock().expect("active state lockable");
            assert!(inner.active.is_empty());
            assert!(inner.pending.is_empty());
        }

        // A terminal outside an admission cannot ever be registered.
        let stale = RunId::new("run-stale").expect("run id");
        active.finish(&session, &stale);
        assert!(
            active
                .inner
                .lock()
                .expect("active state lockable")
                .pending
                .is_empty()
        );

        // An abandoned admission clears its early terminal.
        let abandoned = RunId::new("run-abandoned").expect("run id");
        active.begin_admission(&session);
        active.finish(&session, &abandoned);
        assert_eq!(
            active
                .inner
                .lock()
                .expect("active state lockable")
                .pending
                .len(),
            1
        );
        active.abandon_admission(&session);
        assert!(
            active
                .inner
                .lock()
                .expect("active state lockable")
                .pending
                .is_empty()
        );
    }

    #[test]
    fn many_sequential_runs_keep_retained_terminal_ids_bounded() {
        let active = ActiveState::new();
        let session = SessionId::new("sess-many").expect("session id");
        let mut high_water = 0usize;
        for index in 0..10_000u32 {
            let run = RunId::new(format!("run-{index}")).expect("run id");
            active.begin_admission(&session);
            if index % 2 == 0 {
                assert!(!active.register(session.clone(), run.clone()));
                assert_eq!(active.snapshot().len(), 1);
                assert!(
                    active
                        .inner
                        .lock()
                        .expect("active state lockable")
                        .pending
                        .is_empty()
                );
                active.finish(&session, &run);
            } else {
                active.finish(&session, &run);
                let pending_len = active
                    .inner
                    .lock()
                    .expect("active state lockable")
                    .pending
                    .len();
                high_water = high_water.max(pending_len);
                assert!(active.register(session.clone(), run.clone()));
            }
            let inner = active.inner.lock().expect("active state lockable");
            assert!(inner.active.is_empty());
            assert!(inner.pending.is_empty());
        }
        assert!(
            high_water <= 1,
            "at most one early terminal can await one admission: {high_water}"
        );
    }

    #[test]
    fn free_selection_needs_no_configured_model_or_credential() {
        let model = "free/Vireonix/auto";
        let prepared = prepare_live_run(
            &UserConfig::default_config(),
            None,
            None,
            &ProviderSettings::default(),
            &nxa_config::SettingsProfile::Tui.default_limits(),
            model,
        )
        .expect("reviewed Free selection prepares offline");
        assert_eq!(prepared.parent.active_model, model);
        assert!(prepared.discovery.is_none());
    }

    fn prepared_live_run(model: &str) -> PreparedRun {
        let adapter = OpenAiProvider::new(
            "http://127.0.0.1:1/v1",
            nxa_config::CredentialRef::EnvVar {
                var: "NXA_TEST_KEY".to_owned(),
            },
            model,
        )
        .expect("test adapter builds");
        PreparedRun {
            adapter: Arc::new(adapter),
            settings: ContextManagementSettings::default(),
            discovery: None,
            protocol: ProtocolKind::ChatCompletions,
            parent: ParentSelection {
                config: UserConfig::default_config(),
                config_path: None,
                provider_settings: ProviderSettings::default(),
                active_model: model.to_owned(),
            },
        }
    }

    #[test]
    fn early_terminal_before_live_accept_is_cleared_by_admission_release() {
        let live = LiveRunProvider::new(Vec::new());
        let run = RunId::new("run-cancelled-before-provider").expect("run id");
        assert!(live.prepare(prepared_live_run("model-a")));
        live.release(&run);
        {
            let state = live.state.lock().expect("live provider lockable");
            assert!(
                state.pending.is_some(),
                "an early terminal cannot identify the unconsumed binding"
            );
            assert!(state.pending_run.is_none());
        }
        live.accept(&run);
        live.release(&run);
        {
            let state = live.state.lock().expect("live provider lockable");
            assert!(state.pending.is_none());
            assert!(state.pending_run.is_none());
            assert!(state.parents.is_empty());
            assert!(state.active.is_empty());
        }

        let next = RunId::new("run-next").expect("run id");
        assert!(live.prepare(prepared_live_run("model-b")));
        live.accept(&next);
        live.release(&run);
        assert!(live.adapter_for_run(&next).is_some());
        let state = live.state.lock().expect("live provider lockable");
        assert!(state.pending.is_none());
        assert!(state.pending_run.is_none());
        assert!(state.parents.contains_key(&next));
        assert!(state.active.contains_key(&next));
    }

    #[test]
    fn old_run_late_terminal_does_not_clear_a_new_live_binding() {
        for release_after_new_accept in [false, true] {
            let live = LiveRunProvider::new(Vec::new());
            let old = RunId::new("run-old").expect("run id");
            assert!(live.prepare(prepared_live_run("model-old")));
            live.accept(&old);
            assert!(live.adapter_for_run(&old).is_some());

            let new = RunId::new("run-new").expect("run id");
            assert!(live.prepare(prepared_live_run("model-new")));
            if release_after_new_accept {
                live.accept(&new);
            }
            live.release(&old);
            {
                let state = live.state.lock().expect("live provider lockable");
                assert!(state.pending.is_some(), "new pending binding survives");
                assert!(!state.parents.contains_key(&old));
                assert!(!state.active.contains_key(&old));
                if release_after_new_accept {
                    assert_eq!(state.pending_run.as_ref(), Some(&new));
                    assert!(state.parents.contains_key(&new));
                } else {
                    assert!(state.pending_run.is_none());
                }
            }
            if !release_after_new_accept {
                live.accept(&new);
            }
            assert!(live.adapter_for_run(&new).is_some());
            let state = live.state.lock().expect("live provider lockable");
            assert!(state.pending.is_none());
            assert!(state.parents.contains_key(&new));
            assert!(state.active.contains_key(&new));
        }
    }

    #[test]
    fn accepted_run_terminal_before_adapter_consumption_clears_pending() {
        let live = LiveRunProvider::new(Vec::new());
        let run = RunId::new("run-accepted-cancel").expect("run id");
        assert!(live.prepare(prepared_live_run("model-a")));
        live.accept(&run);
        live.release(&run);
        let state = live.state.lock().expect("live provider lockable");
        assert!(state.pending.is_none());
        assert!(state.pending_run.is_none());
        assert!(state.parents.is_empty());
        assert!(state.active.is_empty());
    }

    #[test]
    fn close_and_submit_serialize_on_the_session_entry() {
        use std::future::Future;
        use std::task::{Context, Waker};

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("test runtime builds");
        runtime.block_on(async {
            for submit_first in [true, false] {
                let (shared, mut data) = test_shared();
                let drain = tokio::spawn(async move { while data.recv().await.is_some() {} });
                let session = create_test_session(&shared).await;
                let entry = shared
                    .sessions
                    .lock()
                    .expect("sessions lockable")
                    .get(&session)
                    .cloned()
                    .expect("session entry");
                let held = Arc::clone(&entry.submit_lock).lock_owned().await;

                let close_fut = close_session(&shared, "close-1", &session);
                tokio::pin!(close_fut);
                let submit_fut = submit(
                    &shared,
                    "submit-1",
                    SubmitCommand::new(
                        RequestId::new("req-submit-1").expect("request id"),
                        session.clone(),
                        "approval",
                        "default",
                    )
                    .expect("submit command"),
                    None,
                    None,
                );
                tokio::pin!(submit_fut);
                let mut context = Context::from_waker(Waker::noop());
                if submit_first {
                    assert!(submit_fut.as_mut().poll(&mut context).is_pending());
                    assert!(close_fut.as_mut().poll(&mut context).is_pending());
                } else {
                    assert!(close_fut.as_mut().poll(&mut context).is_pending());
                    assert!(submit_fut.as_mut().poll(&mut context).is_pending());
                }
                drop(held);
                let (submit_reply, close_reply) = tokio::join!(submit_fut, close_fut);
                if submit_first {
                    assert_eq!(submit_reply["reply"], "accepted", "{submit_reply:?}");
                    assert_eq!(close_reply["reply"], "rejected", "{close_reply:?}");
                    assert_eq!(close_reply["error"]["code"], "run-active");
                    assert!(
                        shared
                            .sessions
                            .lock()
                            .expect("sessions lockable")
                            .contains_key(&session)
                    );
                    let active = shared.active.snapshot();
                    assert!(
                        active
                            .iter()
                            .any(|(active_session, _)| active_session == &session),
                        "accepted work remains owned by an open session: {active:?}"
                    );
                    let run = submit_reply["result"]["run"].as_str().expect("run id");
                    cancel_and_wait(&shared, &session, run).await;
                } else {
                    assert_eq!(close_reply["reply"], "accepted", "{close_reply:?}");
                    assert_eq!(submit_reply["reply"], "stale", "{submit_reply:?}");
                    assert!(
                        !shared
                            .sessions
                            .lock()
                            .expect("sessions lockable")
                            .contains_key(&session)
                    );
                    assert!(shared.active.snapshot().is_empty());
                }
                drain.abort();
            }
        });
    }

    #[test]
    fn session_reservations_count_and_release_failed_slots() {
        let (shared, _data) = test_shared();
        let mut reservations = Vec::new();
        for _ in 0..MAX_SESSIONS {
            reservations.push(
                SessionReservation::reserve(&shared).expect("reservation fits the session limit"),
            );
        }
        assert_eq!(
            *shared.pending_creates.lock().expect("sessions lockable"),
            MAX_SESSIONS
        );
        assert!(
            SessionReservation::reserve(&shared).is_none(),
            "pending reservations count against the session limit"
        );
        reservations.pop();
        assert_eq!(
            *shared.pending_creates.lock().expect("sessions lockable"),
            MAX_SESSIONS - 1
        );
        let replacement =
            SessionReservation::reserve(&shared).expect("dropped reservation releases its slot");
        assert_eq!(
            *shared.pending_creates.lock().expect("sessions lockable"),
            MAX_SESSIONS
        );
        drop(replacement);
        drop(reservations);
        assert_eq!(
            *shared.pending_creates.lock().expect("sessions lockable"),
            0,
            "failed or abandoned reservations always release"
        );
        assert!(
            shared
                .sessions
                .lock()
                .expect("sessions lockable")
                .is_empty()
        );
    }

    #[test]
    fn failed_session_assembly_releases_its_reservation() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("test runtime builds");
        runtime.block_on(async {
            let (shared, _data) = test_shared();
            let failed = create_session(
                &shared,
                "failed-create",
                None,
                Some("forbidden-project".to_owned()),
                false,
            )
            .await;
            assert_eq!(failed["reply"], "rejected", "{failed:?}");
            assert_eq!(
                failed["error"]["code"], "session-create-failed",
                "{failed:?}"
            );
            assert_eq!(
                *shared.pending_creates.lock().expect("sessions lockable"),
                0
            );
            assert!(
                shared
                    .sessions
                    .lock()
                    .expect("sessions lockable")
                    .is_empty()
            );

            let created = create_session(&shared, "next-create", None, None, false).await;
            assert_eq!(created["reply"], "accepted", "{created:?}");
            assert_eq!(
                *shared.pending_creates.lock().expect("sessions lockable"),
                0
            );
            assert_eq!(shared.sessions.lock().expect("sessions lockable").len(), 1);
        });
    }

    // This fixture uses the Unix credentials.json store.
    #[cfg(unix)]
    #[test]
    fn busy_live_pending_submit_does_not_admit_or_rebind_the_next_run() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .expect("test runtime builds");
        runtime.block_on(async {
            let config = json!({
                "revision": 2,
                "providers": [{
                    "id": "mock",
                    "display_name": "Mock",
                    "adapter": "direct",
                    "protocol": "chat_completions",
                    "endpoint": "http://127.0.0.1:1/v1",
                    "credential": { "stored": "mock" },
                    "default_model": "a-model"
                }],
                "models": [
                    { "id": "model-a", "provider": "mock", "name": "a-model" },
                    { "id": "model-b", "provider": "mock", "name": "b-model" }
                ]
            });
            let (shared, _data, _cleanup) = test_shared_with_config(Some(config));
            let created = create_session(
                &shared,
                "create-live",
                Some("model-a".to_owned()),
                None,
                false,
            )
            .await;
            assert_eq!(created["reply"], "accepted", "{created:?}");
            let session =
                SessionId::new(created["result"]["session"].as_str().expect("session id"))
                    .expect("valid session id");
            let entry = shared
                .sessions
                .lock()
                .expect("sessions lockable")
                .get(&session)
                .cloned()
                .expect("session entry");
            let live = Arc::clone(entry.live_provider.as_ref().expect("live provider"));
            let old = RunId::new("run-old-pending").expect("run id");
            assert!(live.prepare(prepared_live_run("model-a")));
            live.accept(&old);

            let command = SubmitCommand::new(
                RequestId::new("req-busy-submit").expect("request id"),
                session.clone(),
                "hello",
                "default",
            )
            .expect("submit command");
            let reply = submit(
                &shared,
                "submit-busy",
                command,
                None,
                Some("model-b".to_owned()),
            )
            .await;
            assert_eq!(reply["reply"], "busy", "{reply:?}");
            assert!(reply.get("result").is_none(), "{reply:?}");
            assert!(reply.get("error").is_none(), "{reply:?}");
            {
                let state = live.state.lock().expect("live provider lockable");
                assert_eq!(
                    state
                        .pending
                        .as_ref()
                        .map(|pending| pending.parent.active_model.as_str()),
                    Some("model-a"),
                    "the old unconsumed binding must remain unchanged"
                );
                assert_eq!(state.pending_run.as_ref(), Some(&old));
                assert!(state.parents.contains_key(&old));
            }
            assert!(
                shared.active.snapshot().is_empty(),
                "busy submit must not admit a runtime run"
            );
            assert!(entry.last_run.lock().expect("last run lockable").is_none());

            // Once the first request consumes the pending adapter, an
            // overlapping submit must still leave the live protocol alone.
            live.release(&old);
            let mut responses = prepared_live_run("model-a");
            responses.protocol = ProtocolKind::OpenAiResponses;
            assert!(live.prepare(responses));
            live.accept(&old);
            assert!(live.adapter_for_run(&old).is_some());
            shared.active.begin_admission(&session);
            assert!(!shared.active.register(session.clone(), old.clone()));
            let command = SubmitCommand::new(
                RequestId::new("overlap").unwrap(),
                session.clone(),
                "hello",
                "default",
            )
            .unwrap();
            let reply = submit(&shared, "overlap", command, None, Some("model-b".into())).await;
            assert_eq!(reply["reply"], "busy");
            assert_eq!(live.adapter_identity(), "openai-responses-v1");
            shared.active.finish(&session, &old);
            live.release(&old);
            assert!(
                live.prepare(prepared_live_run("model-b")),
                "forwarding the old terminal releases the binding"
            );
        });
    }

    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    #[test]
    fn task_views_eligibility_requires_local_development_workspace() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "nxa-stdio-task-eligibility-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let base = root.join("base.json");
        std::fs::write(&base, br#"{"revision":1}"#).unwrap();
        let make = |edit: &dyn Fn(&mut Options)| {
            let mut options = Options {
                base_config: Some(base.clone()),
                tools_root: Some(workspace.clone()),
                ..Options::default()
            };
            edit(&mut options);
            let loaded = load_configuration(&options).expect("test configuration loads");
            Shared::new(loaded, &options, None, None, false)
        };
        assert!(task_views_eligible(&make(&|_: &mut Options| {})));
        assert!(!task_views_eligible(&make(&|options: &mut Options| {
            options.scripted_provider = true;
        })));
        assert!(!task_views_eligible(&make(&|options: &mut Options| {
            options.strict_tools = true;
        })));
        assert!(task_views_eligible(&make(&|options: &mut Options| {
            options.permission_mode = Some(PermissionMode::Development);
        })));
        assert!(!task_views_eligible(&make(&|options: &mut Options| {
            options.permission_mode = Some(PermissionMode::Strict);
        })));
        assert!(!task_views_eligible(&make(&|options: &mut Options| {
            options.permission_mode = Some(PermissionMode::Unrestricted);
        })));
        assert!(!task_views_eligible(&make(&|options: &mut Options| {
            options.execution = Some(ExecutionMode::Container);
        })));
        assert!(!task_views_eligible(&make(&|options: &mut Options| {
            options.tools_root = None;
        })));
    }

    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    #[test]
    fn task_inspect_validation_matches_the_client_contract() {
        for (action, task_id, stream, offset) in [
            ("list", None, None, 0),
            ("stop", Some("t1"), None, 0),
            ("output", Some("t1"), None, 0),
            ("output", Some("t1"), Some("stdout"), 0),
            ("output", Some("t1"), Some("stderr"), 64),
        ] {
            assert_eq!(
                validate_task_request(action, task_id, stream, offset),
                Ok(()),
                "{action}"
            );
        }
        for (action, task_id, stream, offset) in [
            ("list", Some("t1"), None, 0),
            ("list", None, Some("stdout"), 0),
            ("list", None, None, 1),
            ("stop", None, None, 0),
            ("stop", Some(""), None, 0),
            ("stop", Some("t1"), Some("stdout"), 0),
            ("stop", Some("t1"), None, 1),
            ("output", None, None, 0),
            ("output", Some("t1"), Some("bogus"), 0),
            ("wait", Some("t1"), None, 0),
            ("start", None, None, 0),
        ] {
            assert!(
                validate_task_request(action, task_id, stream, offset).is_err(),
                "{action} {task_id:?} {stream:?} {offset}"
            );
        }
        assert!(validate_task_request("stop", Some(&"t".repeat(129)), None, 0).is_err());
        assert!(validate_task_request("stop", Some(&"t".repeat(128)), None, 0).is_ok());
        assert!(validate_task_request("stop", Some("t\n1"), None, 0).is_err());
    }

    #[test]
    fn permission_mode_flag_is_single_case_sensitive_and_unique() {
        let parse = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
            parse_args(&args, false)
        };
        let options = parse(&[]).expect("defaults parse");
        assert!(options.permission_mode.is_none());
        for (value, expected) in [
            ("strict", PermissionMode::Strict),
            ("development", PermissionMode::Development),
            ("unrestricted", PermissionMode::Unrestricted),
        ] {
            let options = parse(&["--permission-mode", value]).expect("mode parses");
            assert_eq!(options.permission_mode, Some(expected));
        }
        for invalid in [
            vec!["--permission-mode"],
            vec!["--permission-mode", ""],
            vec!["--permission-mode", "Strict"],
            vec!["--permission-mode", "DEVELOPMENT"],
            vec!["--permission-mode", "auto"],
            vec!["--permission-mode", "strict", "--permission-mode", "strict"],
            vec![
                "--permission-mode",
                "strict",
                "--permission-mode",
                "development",
            ],
            vec!["--permission-mode", "--strict-tools"],
        ] {
            assert!(parse(&invalid).is_err(), "{invalid:?}");
        }
        let options =
            parse(&["--strict-tools", "--permission-mode", "strict"]).expect("strict agrees");
        assert!(options.strict_tools);
        assert_eq!(options.permission_mode, Some(PermissionMode::Strict));
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn permission_mode_resolution_preserves_legacy_and_requires_local_tools() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "nxa-stdio-permission-modes-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let base = root.join("base.json");
        let overlay = root.join("overlay.json");
        let missing = root.join("missing-config.json");
        let make = |edit: &dyn Fn(&mut Options)| {
            let mut options = Options {
                config: Some(missing.to_string_lossy().into_owned()),
                base_config: Some(base.clone()),
                tools_root: Some(workspace.clone()),
                ..Options::default()
            };
            edit(&mut options);
            options
        };
        let shared_for = |options: &Options| {
            let loaded = load_configuration(options).expect("test configuration loads");
            Shared::new(loaded, options, None, None, false)
        };

        std::fs::write(&base, br#"{"revision":1}"#).unwrap();
        let options = make(&|_: &mut Options| {});
        let shared = shared_for(&options);
        assert_eq!(shared.permission_mode, Some(PermissionMode::Development));
        assert!(!shared.strict_tools);

        let options = make(&|options| options.strict_tools = true);
        let shared = shared_for(&options);
        assert_eq!(shared.permission_mode, Some(PermissionMode::Strict));
        assert!(shared.strict_tools);

        for (requested, expected) in [
            (PermissionMode::Strict, PermissionMode::Strict),
            (PermissionMode::Development, PermissionMode::Development),
            (PermissionMode::Unrestricted, PermissionMode::Unrestricted),
        ] {
            let options = make(&|options| options.permission_mode = Some(requested));
            let loaded = load_configuration(&options).expect("explicit mode loads");
            assert_eq!(loaded.settings().permission_mode(), Some(expected));
            let shared = Shared::new(loaded, &options, None, None, false);
            assert_eq!(shared.permission_mode, Some(expected));
            assert_eq!(shared.strict_tools, expected == PermissionMode::Strict);
        }

        let no_root = Options {
            config: Some(missing.to_string_lossy().into_owned()),
            base_config: Some(base.clone()),
            permission_mode: Some(PermissionMode::Development),
            ..Options::default()
        };
        assert!(load_configuration(&no_root).is_err());

        let offline = make(&|options| {
            options.permission_mode = Some(PermissionMode::Unrestricted);
            options.network_access = Some(false);
        });
        assert!(load_configuration(&offline).is_err());

        let conflict = make(&|options| {
            options.strict_tools = true;
            options.permission_mode = Some(PermissionMode::Development);
        });
        assert!(load_configuration(&conflict).is_err());

        let container = make(&|options| options.execution = Some(ExecutionMode::Container));
        let shared = shared_for(&container);
        assert_eq!(shared.permission_mode, None);

        let container_mode = make(&|options| {
            options.execution = Some(ExecutionMode::Container);
            options.permission_mode = Some(PermissionMode::Development);
        });
        assert!(load_configuration(&container_mode).is_err());

        std::fs::write(
            &base,
            br#"{"revision":1,"defaults":{"tools":{"permission_mode":"development"}}}"#,
        )
        .unwrap();
        let options = make(&|options| options.strict_tools = true);
        assert!(load_configuration(&options).is_err());
        let options = make(&|_: &mut Options| {});
        assert_eq!(
            shared_for(&options).permission_mode,
            Some(PermissionMode::Development)
        );

        std::fs::write(
            &base,
            br#"{"revision":1,"defaults":{"launch":{"strict_tools":true}}}"#,
        )
        .unwrap();
        let options = make(&|_: &mut Options| {});
        let shared = shared_for(&options);
        assert_eq!(shared.permission_mode, Some(PermissionMode::Strict));
        assert!(shared.strict_tools);

        std::fs::write(
            &overlay,
            br#"{"revision":1,"profiles":{"tui":{"launch":{"strict_tools":false}}}}"#,
        )
        .unwrap();
        let options = make(&|options| options.config_overlays = vec![overlay.clone()]);
        let shared = shared_for(&options);
        assert_eq!(shared.permission_mode, Some(PermissionMode::Development));
        assert!(!shared.strict_tools);

        let options = make(&|options| {
            options.config_overlays = vec![overlay.clone()];
            options.permission_mode = Some(PermissionMode::Unrestricted);
        });
        assert!(load_configuration(&options).is_err());
    }

    #[test]
    fn launch_execution_default_is_not_downgraded_and_disabled_tools_reject_explicit_mode() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock after epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "nxa-stdio-launch-defaults-{}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let base = root.join("base.json");
        let missing = root.join("missing-config.json");

        std::fs::write(
            &base,
            br#"{"revision":1,"defaults":{"launch":{"execution":"container"}}}"#,
        )
        .unwrap();
        let options = Options {
            config: Some(missing.to_string_lossy().into_owned()),
            base_config: Some(base.clone()),
            ..Options::default()
        };
        let loaded = load_configuration(&options).expect("launch default loads");
        assert_eq!(
            effective_execution(loaded.settings(), options.execution),
            ExecutionMode::Container
        );
        assert_eq!(
            effective_execution(loaded.settings(), Some(ExecutionMode::Local)),
            ExecutionMode::Local,
            "explicit CLI backend wins over the configured default"
        );
        let shared = Shared::new(loaded, &options, None, None, false);
        assert_eq!(shared.execution, ExecutionMode::Container);
        assert_eq!(shared.permission_mode, None);

        // Server-only launch defaults must not enable headless workspace tools
        // when no --tools-root supplies a workspace.
        std::fs::write(
            &base,
            br#"{"revision":1,"defaults":{"launch":{"server_tools":"real"}}}"#,
        )
        .unwrap();
        let no_root_mode = Options {
            config: Some(missing.to_string_lossy().into_owned()),
            base_config: Some(base.clone()),
            permission_mode: Some(PermissionMode::Development),
            ..Options::default()
        };
        match load_configuration(&no_root_mode) {
            Err(BootstrapError::PermissionMode(message)) => {
                assert_eq!(message, "permission mode requires enabled local tools");
            }
            Err(other) => panic!("unexpected startup error: {other:?}"),
            Ok(_) => panic!("explicit mode must fail with disabled tools"),
        }

        // Explicit modes remain incompatible with configured Container
        // execution even when a root exists.
        let container_mode = Options {
            config: Some(missing.to_string_lossy().into_owned()),
            base_config: Some(base.clone()),
            tools_root: Some(workspace.clone()),
            permission_mode: Some(PermissionMode::Development),
            execution: None,
            ..Options::default()
        };
        std::fs::write(
            &base,
            br#"{"revision":1,"defaults":{"launch":{"execution":"container"}}}"#,
        )
        .unwrap();
        match load_configuration(&container_mode) {
            Err(BootstrapError::PermissionMode(message)) => {
                assert_eq!(message, "permission mode requires enabled local tools");
            }
            Err(other) => panic!("unexpected startup error: {other:?}"),
            Ok(_) => panic!("explicit mode must fail with configured container execution"),
        }
    }
}
