//! `nxa-server` binary: loopback HTTP frontend for the agent runtime.
//!
//! Binds `127.0.0.1` only. Real tools/providers require bearer authentication;
//! inference requires an explicit provider selection.
//! Do not expose this server to a network.

#![forbid(unsafe_code)]

mod arguments;
use arguments::*;
mod startup;
use startup::*;
mod limits;
#[cfg(test)]
use limits::*;

use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use crate::{Server, ToolsMode};
#[cfg(all(
    target_os = "windows",
    target_arch = "x86_64",
    target_env = "msvc",
    feature = "windows-beta"
))]
use nxa_bootstrap::initialize_windows_configuration;
use nxa_bootstrap::{
    BootstrapError, DEFAULT_PORT, ExecutionMode, LaunchRequest, ResolvedLaunch, load_configuration,
    open_server_history, resolve_launch,
};
#[cfg(test)]
const BENCHMARK_MAX_MODEL_TURNS: u32 = 500;
#[cfg(test)]
const BENCHMARK_MAX_TOOL_CALLS: u32 = 4_096;
#[cfg(test)]
const BENCHMARK_MAX_TOOL_CALLS_PER_TURN: u32 = 64;
#[cfg(test)]
const BENCHMARK_TOOL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60 * 60);

#[cfg(test)]
const BENCHMARK_RETAINED_CONTEXT_ITEMS: usize = 8_192;
/// Maximum simultaneously serviced sockets; excess connections are closed
/// immediately instead of creating another unbounded thread.
const MAX_CONNECTIONS: usize = 64;

/// CLI outcome: run with a port, or print usage and exit. Splitting the
/// decision from the exit keeps every rejection path unit-testable.
// The startup parser constructs this once; boxing its owned arguments would
// add allocation without reducing any steady-state footprint.
#[allow(clippy::large_enum_variant)]
enum CliAction {
    /// Serve on this loopback port with this optional explicit config path
    /// and tool wiring.
    Run {
        network_access: Option<bool>,
        windows_beta: bool,
        port: Option<u16>,
        config: Option<String>,
        tools: Option<nxa_config::ServerToolsMode>,
        tools_root: Option<String>,
        strict_tools: bool,
        permission_mode: Option<nxa_config::PermissionMode>,
        execution: Option<ExecutionMode>,
        gateway_image: Option<String>,
        workload_image: Option<String>,
        auth_token_env: Option<String>,
        benchmark_pilot: bool,
        session_store: Option<String>,
        history_default: bool,
        base_config: Option<PathBuf>,
        config_overlays: Vec<PathBuf>,
        check_config: bool,
        print_effective_config: bool,
    },
    /// Print the obsolete tool-mode migration diagnostic and exit 2.
    ObsoleteToolsMode,
    /// Print usage and exit 2.
    Usage,
}

/// Runs the Server CLI, including its existing process exit behavior.
///
/// `argv` includes the command name at index zero.
pub fn run(argv: &[String]) {
    #[cfg(unix)]
    let peer_spec = if argv.get(1).is_some_and(|arg| arg == "--peer-runtime") {
        Some(argv.get(2).unwrap_or_else(|| usage()))
    } else {
        None
    };
    #[cfg(unix)]
    let argv = if peer_spec.is_some() {
        // parse_args skips argv[0]; keep the peer specification out of config.
        &argv[2..]
    } else {
        argv
    };
    #[cfg(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc",
        feature = "windows-beta"
    ))]
    if let [_, flag, source, root_flag, project] = argv
        && flag == "--initialize-windows-config"
        && root_flag == "--tools-root"
    {
        match initialize_windows_configuration(source, project) {
            Ok(()) => println!("Initialized private Windows provider configuration."),
            Err(error) => bootstrap_failure(error),
        }
        return;
    }
    if let [_, flag, path] = argv
        && flag == "--check-project-root"
    {
        let path = std::path::Path::new(path);
        #[cfg(unix)]
        let valid = desktop_project(path).is_some();
        #[cfg(not(unix))]
        let valid =
            nxa_tools::windows_workspace_read_tools(path, &nxa_config::ToolsSettings::default())
                .is_ok();
        if !valid {
            eprintln!("nxa-server: project directory is unavailable or is not an allowed root");
            std::process::exit(2);
        }
        return;
    }
    let (
        network_access,
        windows_beta,
        port,
        explicit_config,
        tools,
        tools_root,
        strict_tools,
        permission_mode,
        execution,
        gateway_image,
        workload_image,
        auth_token_env,
        benchmark_pilot,
        session_store,
        history_default,
        base_config,
        config_overlays,
        check_config,
        print_effective_config,
    ) = match parse_args(argv) {
        CliAction::Run {
            network_access,
            windows_beta,
            port,
            config,
            tools,
            tools_root,
            strict_tools,
            permission_mode,
            execution,
            gateway_image,
            workload_image,
            auth_token_env,
            benchmark_pilot,
            session_store,
            history_default,
            base_config,
            config_overlays,
            check_config,
            print_effective_config,
        } => (
            network_access,
            windows_beta,
            port,
            config,
            tools,
            tools_root,
            strict_tools,
            permission_mode,
            execution,
            gateway_image,
            workload_image,
            auth_token_env,
            benchmark_pilot,
            session_store,
            history_default,
            base_config,
            config_overlays,
            check_config,
            print_effective_config,
        ),
        CliAction::ObsoleteToolsMode => {
            eprintln!("nxa-server: obsolete tool mode; use --tools none");
            std::process::exit(2);
        }
        CliAction::Usage => usage(),
    };
    #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
    debug_assert!(!history_default);
    let request = LaunchRequest {
        config: explicit_config,
        base_config,
        config_overlays,
        network_access,
        windows_beta,
        port,
        tools,
        strict_tools,
        permission_mode,
        tools_root,
        execution,
        gateway_image,
        workload_image,
        auth_token_env,
        benchmark_pilot,
        session_store,
        settings_profile: None,
    };
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    let (windows_desktop_handoff, wants_webview_profile) =
        match std::env::var("NXA_WINDOWS_DESKTOP_HANDOFF").as_deref() {
            Ok("1") => (true, false),
            Ok("2") => (true, true),
            _ => (false, false),
        };
    #[cfg(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc",
        feature = "windows-beta"
    ))]
    let (request, loaded, desktop_token) = if windows_beta
        && wants_webview_profile
        && request.tools_root.is_none()
        && !check_config
        && !print_effective_config
    {
        if request.port != Some(0) || request.auth_token_env.is_some() {
            eprintln!(
                "nxa-server: Windows desktop handoff requires an ephemeral port and private stdin credential"
            );
            std::process::exit(2);
        }
        if request.tools != Some(nxa_config::ServerToolsMode::Real)
            || (!request.strict_tools
                && request.permission_mode != Some(nxa_config::PermissionMode::Strict))
            || request.session_store.is_some()
            || request.execution == Some(ExecutionMode::Container)
            || request.gateway_image.is_some()
            || request.workload_image.is_some()
            || request.benchmark_pilot
        {
            bootstrap_failure(BootstrapError::WindowsBetaRequiresStrictStartupProject);
        }
        let token = desktop_credential();
        let mut request = request;
        let loaded = nxa_bootstrap::load_windows_desktop_configuration(&mut request);
        (request, loaded, Some(token))
    } else {
        let loaded = load_configuration(&request);
        (request, loaded, None)
    };
    #[cfg(not(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc",
        feature = "windows-beta"
    )))]
    let loaded = load_configuration(&request);
    let mut loaded = loaded.unwrap_or_else(|error| bootstrap_failure(error));
    for notice in loaded.take_notices() {
        eprintln!("nxa-server: {notice}");
    }
    #[cfg(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc",
        feature = "windows-beta"
    ))]
    let managed_config = loaded.take_managed_configuration();
    let resolved =
        resolve_launch(&loaded, &request).unwrap_or_else(|error| bootstrap_failure(error));
    print_config_check(&resolved, check_config, print_effective_config);
    let needs_auth = resolved.tools_real || !resolved.config.providers().is_empty();
    let env_token = || match resolved.auth_token_env.as_deref() {
        Some(name) => match std::env::var(name) {
            Ok(value) => match crate::server::validate_auth_token(&value) {
                Ok(()) => Some(value),
                Err(error) => {
                    eprintln!("nxa-server: invalid bearer credential ({error})");
                    std::process::exit(1);
                }
            },
            Err(_) => {
                eprintln!("nxa-server: authentication environment variable is unavailable");
                std::process::exit(1);
            }
        },
        None if needs_auth => {
            eprintln!("nxa-server: real tools/providers require --auth-token-env");
            std::process::exit(1);
        }
        None => None,
    };
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    let token = if windows_desktop_handoff {
        if resolved.port != 0 || resolved.auth_token_env.is_some() {
            eprintln!(
                "nxa-server: Windows desktop handoff requires an ephemeral port and private stdin credential"
            );
            std::process::exit(2);
        }
        #[cfg(not(feature = "windows-beta"))]
        let desktop_token = None;
        Some(desktop_token.unwrap_or_else(desktop_credential))
    } else {
        env_token()
    };
    #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
    let token = env_token();
    #[cfg(unix)]
    if peer_spec.is_some()
        && (token.is_none() || !resolved.tools_real || request.tools_root.is_none())
    {
        eprintln!("nxa-server: peer mode requires --auth-token-env, --tools real and --tools-root");
        std::process::exit(2);
    }
    let ResolvedLaunch {
        config,
        config_path: path,
        settings,
        port,
        tools_real,
        strict_tools,
        tools_root,
        execution,
        gateway_image,
        workload_image,
        benchmark_pilot,
        windows_beta,
        project_catalog,
        projects_path,
        session_store,
        ..
    } = resolved;
    // These are consumed by platform/feature-specific startup branches below.
    let _ = (&gateway_image, &workload_image, windows_beta);
    let explicit_permission_mode = settings.permission_mode();
    let effective_permission_mode = (execution == ExecutionMode::Local && tools_real).then(|| {
        explicit_permission_mode.unwrap_or(if strict_tools {
            nxa_config::PermissionMode::Strict
        } else {
            nxa_config::PermissionMode::Development
        })
    });
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    let managed_history = {
        if history_default && (!tools_real || !strict_tools || tools_root.is_none()) {
            eprintln!(
                "nxa-server: --history-default requires --tools real --strict-tools --tools-root DIR"
            );
            std::process::exit(2);
        }
        history_default || (windows_beta && windows_desktop_handoff)
    };
    #[cfg(unix)]
    let desktop_launcher =
        std::env::var_os("NXA_DESKTOP_LAUNCHER").is_some_and(|value| value == "1");
    #[cfg(unix)]
    let tools_root = tools_real.then(|| {
        if desktop_launcher || (tools_root.is_none() && execution == ExecutionMode::Local) {
            let root = match tools_root.as_deref() {
                Some(path) => desktop_project(std::path::Path::new(path)),
                None => crate::projects::default_workspace(),
            };
            return root.unwrap_or_else(|| {
                eprintln!("nxa-server: startup workspace unavailable; specify --tools-root DIR");
                std::process::exit(2);
            });
        }
        // Standalone container launches retain their existing working directory.
        let root = tools_root.as_deref().unwrap_or(".");
        std::fs::canonicalize(root).unwrap_or_else(|error| {
            eprintln!("nxa-server: real tool root is unusable ({error}): {root}");
            std::process::exit(1);
        })
    });
    let history = open_server_history(session_store.as_deref())
        .unwrap_or_else(|error| bootstrap_failure(error));
    let listener = TcpListener::bind(("127.0.0.1", port)).unwrap_or_else(|error| {
        eprintln!("nxa-server: cannot bind 127.0.0.1:{port} ({error})");
        std::process::exit(1);
    });
    let port = listener.local_addr().map_or(port, |address| address.port());
    crate::logging::event(
        "server.starting",
        format_args!("version={} port={port}", env!("CARGO_PKG_VERSION")),
    );
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    let shutdown_signals = if tools_real
        && !strict_tools
        && execution == ExecutionMode::Local
        && explicit_permission_mode != Some(nxa_config::PermissionMode::Unrestricted)
    {
        use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
        Some(
            signal_hook::iterator::Signals::new([SIGINT, SIGTERM, SIGHUP]).unwrap_or_else(
                |error| {
                    eprintln!("nxa-server: cannot install shutdown signals ({error})");
                    std::process::exit(1);
                },
            ),
        )
    } else {
        None
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_time()
        .build()
        .unwrap_or_else(|error| {
            eprintln!("nxa-server: executor failed to start ({error})");
            std::process::exit(1);
        });
    let mut server = Server::new(runtime.handle().clone());
    #[cfg(unix)]
    {
        server.auth_token_env = resolved.auth_token_env;
    }
    #[cfg(unix)]
    if desktop_launcher {
        server.set_desktop_launcher();
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    if windows_beta && windows_desktop_handoff {
        server.set_desktop_launcher();
    }
    if let Err(error) = server.set_limits(settings.limits()) {
        eprintln!("nxa-server: invalid runtime limits ({error})");
        std::process::exit(2);
    }
    if let Err(error) = server.set_provider_settings(settings.provider()) {
        eprintln!("nxa-server: invalid provider settings ({error})");
        std::process::exit(2);
    }
    if let Err(error) = server.set_server_settings(settings.server()) {
        eprintln!("nxa-server: invalid server settings ({error})");
        std::process::exit(2);
    }
    if let Err(error) = server.set_tools_settings(settings.tools()) {
        eprintln!("nxa-server: invalid tool settings ({error})");
        std::process::exit(2);
    }
    server.set_projects(project_catalog, projects_path);
    if benchmark_pilot {
        eprintln!(
            "nxa-server: finite benchmark pilot limits enabled ({} turns, {} tool calls, {} seconds, {} seconds per tool)",
            settings.limits().max_model_turns_per_run,
            settings.limits().max_tool_calls_per_run,
            settings.limits().run_duration.as_secs(),
            settings.limits().per_tool_timeout.as_secs(),
        );
    }
    if let Some(token) = token.as_deref()
        && let Err(error) = server.set_auth_token(token)
    {
        eprintln!("nxa-server: invalid bearer credential ({error})");
        std::process::exit(1);
    }
    // Keep provider identities out of the startup banner.
    let configured = config.providers().len();
    server.set_config(config, path);
    #[cfg(all(
        target_os = "windows",
        target_arch = "x86_64",
        target_env = "msvc",
        feature = "windows-beta"
    ))]
    if let Some(store) = managed_config {
        server.set_windows_config_store(store);
    }
    let providers = if configured == 0 {
        "no configured providers; select Free or configure a provider".to_owned()
    } else {
        format!("{configured} configured provider(s) available for bound sessions")
    };
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    let mut webview_profile = None;
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    if wants_webview_profile && !tools_real {
        eprintln!("nxa-server: the desktop workspace requires a real project");
        std::process::exit(2);
    }
    if let Some(opened) = history {
        server.set_session_store(opened.handle);
        if server
            .load_session_projects(std::path::Path::new(&opened.directory))
            .is_err()
        {
            eprintln!("nxa-server: cannot open session project bindings");
            std::process::exit(1);
        }
    }
    if tools_real {
        #[cfg(unix)]
        eprintln!(
            "nxa-server: tool network {} ({execution:?}; permission_mode={})",
            if settings.tools().network_access {
                "enabled"
            } else {
                "disabled"
            },
            effective_permission_mode.map_or("null", nxa_config::PermissionMode::as_str)
        );
        #[cfg(unix)]
        if effective_permission_mode == Some(nxa_config::PermissionMode::Unrestricted) {
            eprintln!(
                "SECURITY WARNING: unrestricted native execution bypasses sandbox isolation and can access the operator's files and inherited environment."
            );
        }
        // Fail fast on an unreadable jail before accepting sessions.
        #[cfg(unix)]
        let root = tools_root.expect("real tools resolved before opening history");
        #[cfg(not(unix))]
        let root = tools_root
            .map_or_else(crate::projects::default_workspace, |path| {
                std::path::absolute(path).ok()
            })
            .unwrap_or_else(|| {
                eprintln!("nxa-server: Windows project directory must be an absolute NTFS path");
                std::process::exit(2);
            });
        let mode = match execution {
            #[cfg(unix)]
            ExecutionMode::Local
                if explicit_permission_mode == Some(nxa_config::PermissionMode::Unrestricted) =>
            {
                ToolsMode::Unrestricted { root: root.clone() }
            }
            #[cfg(not(unix))]
            ExecutionMode::Local
                if explicit_permission_mode == Some(nxa_config::PermissionMode::Unrestricted) =>
            {
                eprintln!(
                    "nxa-server: explicit unrestricted permission mode is unavailable on this platform"
                );
                std::process::exit(2);
            }
            ExecutionMode::Local if strict_tools => ToolsMode::RealFiles { root: root.clone() },
            ExecutionMode::Local => ToolsMode::Development { root: root.clone() },
            ExecutionMode::Container => {
                #[cfg(feature = "container")]
                {
                    #[cfg(unix)]
                    if let Err(message) = nxa_container::WorkloadLimits::configured() {
                        eprintln!("nxa-server: {message}");
                        std::process::exit(1);
                    }
                    let canonical_root = std::fs::canonicalize(&root).unwrap_or_else(|error| {
                        eprintln!("nxa-server: container workspace is unusable ({error})");
                        std::process::exit(1);
                    });
                    #[cfg(unix)]
                    let mounts = std::env::var_os("NXA_CONTAINER_MOUNTS");
                    #[cfg(unix)]
                    let fixed_grants = std::env::var_os("NXA_CONTAINER_PROJECTS");
                    #[cfg(unix)]
                    if mounts.is_some() && fixed_grants.is_some() {
                        eprintln!("nxa-server: cannot combine fixed grants and catalog mounts");
                        std::process::exit(1);
                    }
                    #[cfg(unix)]
                    match std::env::var_os("NXA_CONTAINER_ALLOCATION") {
                        Some(value) => {
                            let allocation = match value.to_str() {
                                Some("shared") => nxa_container::ContainerAllocation::Shared,
                                Some("dedicated") => nxa_container::ContainerAllocation::Dedicated,
                                _ => {
                                    eprintln!(
                                        "nxa-server: NXA_CONTAINER_ALLOCATION must be shared or dedicated"
                                    );
                                    std::process::exit(1);
                                }
                            };
                            eprintln!(
                                "nxa-server: {allocation:?} container; sessions share writable state and processes"
                            );
                            server.set_container_allocation(allocation);
                        }
                        // Catalog mounts attach to the startup workspace's slot.
                        None if mounts.is_some() => {
                            eprintln!(
                                "nxa-server: Shared container; mount access comes from NXA_CONTAINER_MOUNTS"
                            );
                            server.set_container_allocation(
                                nxa_container::ContainerAllocation::Shared,
                            );
                        }
                        None if fixed_grants.is_none() => server.set_container_allocation(
                            nxa_container::ContainerAllocation::Dedicated,
                        ),
                        None => {}
                    }
                    #[cfg(unix)]
                    if let Some(value) = mounts {
                        server
                            .set_catalog_mounts(&canonical_root, value.to_str().unwrap_or_default())
                            .unwrap_or_else(|message| {
                                eprintln!("nxa-server: {message}");
                                std::process::exit(1);
                            });
                    } else if let Some(value) = fixed_grants {
                        server
                            .set_container_projects(
                                &canonical_root,
                                value.to_str().unwrap_or_default(),
                            )
                            .unwrap_or_else(|message| {
                                eprintln!("nxa-server: {message}");
                                std::process::exit(1);
                            });
                        eprintln!(
                            "nxa-server: all sessions and shell commands can access the configured project mounts"
                        );
                    }
                    ToolsMode::Container {
                        root: canonical_root,
                        gateway_image: gateway_image
                            .expect("container mode requires gateway image"),
                        workload_image: workload_image
                            .expect("container mode requires workload image"),
                    }
                }
                #[cfg(not(feature = "container"))]
                unreachable!("container mode rejected for local-only build")
            }
        };
        if let Err(error) = server.set_tools_mode(mode) {
            eprintln!(
                "nxa-server: real tool root is unusable ({error}): {}",
                root.display()
            );
            std::process::exit(1);
        }
        #[cfg(all(
            target_os = "windows",
            target_arch = "x86_64",
            target_env = "msvc",
            feature = "windows-beta"
        ))]
        if windows_beta {
            eprintln!(
                "nxa-server: Windows Beta commands use path-based isolation; NTFS hard links are not isolated by object."
            );
            if let Err(error) = server.enable_windows_beta() {
                eprintln!("nxa-server: Windows Beta command setup failed ({error})");
                std::process::exit(1);
            }
        }
        #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
        if managed_history {
            let store = nxa_bootstrap::open_windows_managed_history(
                std::path::Path::new(&root),
                nxa_bootstrap::WindowsHistoryMode::Normal,
            )
            .unwrap_or_else(|error| bootstrap_failure(error));
            let desktop_selection = windows_desktop_handoff && (windows_beta || history_default);
            if let Err(error) = server.set_windows_managed_session_store(store, desktop_selection) {
                eprintln!(
                    "nxa-server: Windows managed history could not be bound ({})",
                    error.message()
                );
                std::process::exit(1);
            }
        }
        #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
        if wants_webview_profile {
            webview_profile = Some(
                nxa_windows::app_data::AppData::open_for_project(&root)
                    .and_then(|app| app.open_webview_profile())
                    .unwrap_or_else(|_| {
                        eprintln!("nxa-server: cannot open the private WebView2 profile");
                        std::process::exit(1);
                    }),
            );
        }
        #[cfg(unix)]
        if execution == ExecutionMode::Container {
            eprintln!(
                "SECURITY WARNING: container isolation is not validated on native Linux; workspace is live-mounted and public egress/host-LAN-metadata denial are unverified."
            );
            eprintln!(
                "nxa-server loopback API on 127.0.0.1:{port} (container tools at {}, permission_mode=null, {providers}, authenticated; never expose)",
                root.display()
            );
        } else {
            eprintln!(
                "nxa-server loopback API on 127.0.0.1:{port} (real tools at {}, strict={strict_tools}, permission_mode={}, {providers}, authenticated; never expose)",
                root.display(),
                effective_permission_mode.map_or("null", nxa_config::PermissionMode::as_str)
            );
        }
        #[cfg(not(unix))]
        {
            let tool_mode = if windows_beta {
                if windows_desktop_handoff {
                    "Windows Beta MXC commands (automatic in the selected project)"
                } else {
                    "Windows Beta MXC commands (approval required)"
                }
            } else {
                "Windows project read/list only"
            };
            eprintln!(
                "nxa-server loopback API on 127.0.0.1:{port} ({tool_mode}, permission_mode={}, {providers}, authenticated; never expose)",
                effective_permission_mode.map_or("null", nxa_config::PermissionMode::as_str)
            );
        }
    } else {
        eprintln!(
            "nxa-server loopback API on 127.0.0.1:{port} (workspace tools disabled, permission_mode=null, {providers}, {}; never expose)",
            if token.is_some() {
                "authenticated"
            } else {
                "unauthenticated; inference disabled"
            }
        );
    }
    #[cfg(feature = "web")]
    eprintln!("nxa-server: embedded web client at http://127.0.0.1:{port}/");
    #[cfg(not(feature = "web"))]
    eprintln!("nxa-server: API at http://127.0.0.1:{port}/ (web client unavailable in this build)");
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    if windows_desktop_handoff {
        use std::io::Write;

        // The desktop owner captures this pipe from its own child. There
        // are no credentials or project data in this status record.
        let mut stdout = std::io::stdout().lock();
        let record = match &webview_profile {
            Some((_bound, path)) => match path.to_str() {
                Some(path) if path.len() <= 4096 && !path.chars().any(char::is_control) => {
                    format!("NXA_DESKTOP_READY_V2 {port}\n{path}\n")
                }
                _ => {
                    eprintln!("nxa-server: cannot represent the bound WebView2 profile");
                    std::process::exit(1);
                }
            },
            None => format!("NXA_DESKTOP_READY_V1 {port}\n"),
        };
        if port == 0
            || stdout
                .write_all(record.as_bytes())
                .and_then(|()| stdout.flush())
                .is_err()
        {
            eprintln!("nxa-server: cannot acknowledge Windows desktop startup");
            std::process::exit(1);
        }
    }
    #[cfg(unix)]
    let peers = peer_spec.map(|spec| {
        crate::server::peer::install(&mut server, spec).unwrap_or_else(|message| {
            eprintln!("nxa-server: peer startup refused ({message})");
            std::process::exit(1);
        })
    });
    let server = Arc::new(server);
    #[cfg(unix)]
    if let Some(peers) = peers {
        peers.start(&server).unwrap_or_else(|message| {
            eprintln!("nxa-server: peer startup failed ({message})");
            std::process::exit(1);
        });
    }
    #[cfg(all(
        feature = "session-tasks-internal",
        any(target_os = "macos", target_os = "linux")
    ))]
    if let Some(mut signals) = shutdown_signals {
        let owner = server.clone();
        thread::Builder::new()
            .name("nxa-shutdown".into())
            .spawn(move || {
                if signals.forever().next().is_some() {
                    owner.shutdown_commands();
                    std::process::exit(0);
                }
            })
            .unwrap_or_else(|error| {
                eprintln!("nxa-server: cannot start shutdown worker ({error})");
                std::process::exit(1);
            });
    }
    let cleanup_server = Arc::downgrade(&server);
    let cleanup_interval =
        std::time::Duration::from_secs(settings.server().session_cleanup_interval_seconds);
    let max_connections = settings.server().max_connections;
    thread::spawn(move || {
        loop {
            thread::sleep(cleanup_interval);
            let Some(server) = cleanup_server.upgrade() else {
                break;
            };
            server.cleanup_idle_sessions();
        }
    });
    let connections = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                if !try_acquire_connection(&connections, max_connections) {
                    drop(stream);
                    continue;
                }
                let server = Arc::clone(&server);
                let connections = Arc::clone(&connections);
                let worker_connections = Arc::clone(&connections);
                if let Err(error) = thread::Builder::new()
                    .name("nxa-http-connection".to_owned())
                    .spawn(move || {
                        let _connection = ConnectionGuard(worker_connections);
                        server.handle_connection(stream);
                    })
                {
                    connections.fetch_sub(1, Ordering::AcqRel);
                    eprintln!("nxa-server: connection worker could not start ({error})");
                }
            }
            Err(error) => eprintln!("nxa-server: accept failed ({error})"),
        }
    }
}

fn try_acquire_connection(connections: &AtomicUsize, max_connections: usize) -> bool {
    let mut current = connections.load(Ordering::Acquire);
    loop {
        if current >= max_connections.min(MAX_CONNECTIONS) {
            return false;
        }
        match connections.compare_exchange_weak(
            current,
            current + 1,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return true,
            Err(observed) => current = observed,
        }
    }
}

struct ConnectionGuard(Arc<AtomicUsize>);

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod cov_main_args;
